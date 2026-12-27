//! The company's pip and npm registries, for containers, with the token
//! added here and never in a container.
//!
//! A container gets `PIP_INDEX_URL=http://pip.nandi.internal/simple/` and
//! `NPM_CONFIG_REGISTRY=http://npm.nandi.internal/` ([`registry_env`]; uv's
//! `UV_DEFAULT_INDEX` and yarn 2+'s `YARN_NPM_REGISTRY_SERVER` name the same
//! hosts), with no credentials, and only when the registry is set (Settings › Package
//! registries, `package_registries:` in settings.yaml). The environment is
//! fixed when the container starts: restart an agent after changing the
//! registries. pip and npm send those plain-HTTP requests to the
//! container's `HTTP_PROXY` (through the relay to this proxy) in absolute
//! form, with the proxy token as `Proxy-Authorization`: pip's `requests` and
//! npm 10's `@npmcli/agent` (`http-proxy-agent`) both send a proxy URL's
//! user and password that way. For each request the proxy:
//!
//! 1. Checks the proxy token (407 without one).
//! 2. Checks the agent uses the registry: the virtual host
//!    (`pip.nandi.internal`, `npm.nandi.internal`) or the public host it
//!    replaces (`pypi.org`, `files.pythonhosted.org`, `registry.npmjs.org`,
//!    `registry.yarnpkg.com`)
//!    is a host of its own in its `network.allow` (a `*` rule doesn't
//!    count). Connectors always do. 403 with the reason otherwise. While a
//!    registry is in effect the tunnel refuses the public hosts it replaces
//!    ([`public_host_refusal`]), so nothing goes around it.
//! 3. Takes GET and HEAD only: nothing is published through it.
//! 4. Maps the path onto the configured registry and lets through only
//!    package paths: pip's index pages and package files, npm package
//!    metadata and tarballs. Never a `..` or `.` segment (plain or
//!    percent-encoded), npm's `/-/` API (tokens, whoami), or anything else
//!    on the registry host (its own API would answer with other
//!    credentials). `/.origin/<p>` reaches only package files.
//! 5. Releases the registry's Lock box entry through the normal release
//!    (`lock_box::release_for_registry`, judged as `nandi:registries`): the
//!    entry's sites, allowed agents and lock level all apply, and an entry
//!    that asks each time is refused at once. Only `https` on 443. The
//!    release is kept for [`RELEASE_TTL`] per agent and registry, so one
//!    install makes one decision record, not one per file; the egress log
//!    still has every file. It is dropped when the box locks.
//! 6. Follows a redirect only on the registry's own host, to a path step 4
//!    allows. A redirect to another host (Artifactory sending files to a
//!    CDN) is refused with the reason, never followed with or without the
//!    token.
//! 7. Points the registry's absolute URLs in the reply (npm `dist.tarball`,
//!    pip index `href`s) back at the virtual host, and hides every form of
//!    the entry (token, basic password, base64, `user:pass`) in headers and
//!    in every reply that isn't a package file. Package files stream.
//!
//! Paths on the virtual host:
//!
//! | Path                     | Goes to                                       |
//! | ------------------------ | --------------------------------------------- |
//! | npm `/<p>`               | the npm registry URL + `<p>`                  |
//! | pip `/simple/<p>`        | the pip index URL + `/<p>`                    |
//! | pip `/<p>`               | the folder holding the index + `/<p>`         |
//! | `/.origin/<p>`           | `https://<registry host>/<p>`                 |
//!
//! `*.nandi.internal` must never be in `NO_PROXY`: the request would go
//! straight to a name that doesn't resolve.

use std::collections::{BTreeMap, HashMap};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::Request;
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::Response;
use reqwest::Url;

use super::http_proxy::{client_builder, hide_key, redact_url, HOP_BY_HOP};
use super::{error, record, tunnel, EgressKind, EgressLogEntry, ProxyContext};
use crate::audit;
use crate::services::domain::host_registries::{HostRegistries, HostUpstream};
use crate::services::domain::settings::{PackageRegistries, RegistryUpstream};
use crate::services::lock_box::ReleasedKey;

/// The virtual host pip reaches the company's pip index at
pub const PIP_HOST: &str = "pip.nandi.internal";
/// The virtual host npm reaches the company's npm registry at
pub const NPM_HOST: &str = "npm.nandi.internal";

/// Where `/.origin/<p>` points: the registry host's root
const ORIGIN_MOUNT: &str = "/.origin";
/// pip's index on its virtual host
const PIP_INDEX_MOUNT: &str = "/simple";
/// A whole package download may take a while; a stall still ends it
pub(super) const TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// The largest JSON or HTML reply read whole (a big npm packument)
const MAX_TEXT_BYTES: usize = 128 * 1024 * 1024;
/// The largest other reply that isn't a package file, read whole to hide
/// the entry in it
const MAX_MASKED_BYTES: usize = 10 * 1024 * 1024;
/// Redirects followed on the registry's own host
const MAX_REDIRECTS: usize = 5;
/// How long a release is kept for one agent and registry (one install)
pub const RELEASE_TTL: Duration = Duration::from_secs(15 * 60);
/// Package files: streamed, never read
const PACKAGE_FILES: &[&str] = &[".whl", ".tar.gz", ".tgz", ".zip", ".tar.bz2"];
/// Files pip also fetches next to a package (PEP 658 metadata)
const PACKAGE_SIDE_FILES: &[&str] = &[".metadata"];
/// The request headers pip and npm need upstream. Never `authorization`
/// (the entry is the only credential) or `accept-encoding` (replies must
/// arrive as text the proxy can read).
const FORWARDED: &[&str] = &[
    "accept",
    "accept-language",
    "user-agent",
    "if-none-match",
    "if-modified-since",
    "cache-control",
    "pragma",
    "range",
    "npm-command",
    "npm-session",
    "npm-scope",
];

static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    client_builder()
        .timeout(TIMEOUT)
        .build()
        .unwrap_or_default()
});

/// Which registry a request is for
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Registry {
    Pip,
    Npm,
}

impl Registry {
    fn host(self) -> &'static str {
        match self {
            Self::Pip => PIP_HOST,
            Self::Npm => NPM_HOST,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Pip => "pip",
            Self::Npm => "npm",
        }
    }

    /// The public hosts the company registry replaces
    fn public_hosts(self) -> &'static [&'static str] {
        match self {
            Self::Pip => &["pypi.org", "files.pythonhosted.org"],
            // yarn 1's default is the same registry under another name
            Self::Npm => &["registry.npmjs.org", "registry.yarnpkg.com"],
        }
    }

    fn upstream(self, registries: &PackageRegistries) -> Option<&RegistryUpstream> {
        match self {
            Self::Pip => registries.pip.as_ref(),
            Self::Npm => registries.npm.as_ref(),
        }
    }
}

/// What a container's environment says about the registries that are set:
/// virtual hosts only, never a token, an entry or the real registry
pub fn registry_env(registries: &PackageRegistries) -> Vec<String> {
    let mut env = Vec::new();
    if registries.pip.is_some() {
        env.push(format!("PIP_INDEX_URL=http://{PIP_HOST}{PIP_INDEX_MOUNT}/"));
        // pip ignores a plain-HTTP index unless its host is trusted. The
        // hop to the registry itself is https.
        env.push(format!("PIP_TRUSTED_HOST={PIP_HOST}"));
        // uv and uvx ignore pip's variables. A plain-HTTP index needs no
        // setting in uv.
        env.push(format!(
            "UV_DEFAULT_INDEX=http://{PIP_HOST}{PIP_INDEX_MOUNT}/"
        ));
    }
    if registries.npm.is_some() {
        env.push(format!("NPM_CONFIG_REGISTRY=http://{NPM_HOST}/"));
        // yarn 2+ ignores npm's variable, and refuses a plain-HTTP host
        // unless it is whitelisted
        env.push(format!("YARN_NPM_REGISTRY_SERVER=http://{NPM_HOST}"));
        env.push(format!("YARN_UNSAFE_HTTP_WHITELIST={NPM_HOST}"));
    }
    env
}

/// The registry an absolute-form plain-HTTP request names, if it names one
pub(super) fn registry_of(request: &Request<Body>) -> Option<Registry> {
    let uri = request.uri();
    if uri.scheme_str() != Some("http") || uri.port_u16().is_some_and(|p| p != 80) {
        return None;
    }
    let host = uri.host()?;
    if host.eq_ignore_ascii_case(PIP_HOST) {
        Some(Registry::Pip)
    } else if host.eq_ignore_ascii_case(NPM_HOST) {
        Some(Registry::Npm)
    } else {
        None
    }
}

/// Whether the agent uses `registry`: its virtual host is one of the
/// agent's own `network.allow` hosts, or it allows a public host the company
/// registry replaces (`pypi.org`, `registry.npmjs.org`). An agent that
/// allowed the public registry gets the company's with no change. A `*` rule
/// doesn't count: it names no registry.
fn opted_in(capabilities: &super::Capabilities, registry: Registry) -> bool {
    capabilities.network.allow.iter().any(|rule| {
        rule.host.eq_ignore_ascii_case(registry.host())
            || registry
                .public_hosts()
                .iter()
                .any(|public| rule.host.eq_ignore_ascii_case(public))
    })
}

/// Why a tunnel to `host` is refused: a company registry is in effect for
/// the tool that would use it, so Nandi sends that tool there and nowhere
/// else, or the organization's policy turns public registries off
/// (`registries.public: false`, the same switch that hides public pack
/// registries). `None` for any other host, and for a public host whose
/// registry isn't set while the policy allows public registries.
pub(super) fn public_host_refusal(registries: &PackageRegistries, host: &str) -> Option<String> {
    // `pypi.org.` is the same host as `pypi.org`
    let host = host.trim_end_matches('.');
    let policy_off = crate::services::managed_policy::require_public_registries_allowed().err();
    [Registry::Pip, Registry::Npm]
        .into_iter()
        .find_map(|registry| {
            let replaced = registry
                .public_hosts()
                .iter()
                .any(|public| host.eq_ignore_ascii_case(public));
            if !replaced {
                return None;
            }
            let label = registry.label();
            if registry.upstream(registries).is_some() {
                Some(format!(
                    "this computer uses the company {label} registry; Nandi sends {label} there"
                ))
            } else {
                policy_off
                    .as_ref()
                    .map(|why| format!("{why}, so the public {label} registry isn't used"))
            }
        })
}

/// `text` with each `%XX` decoded (anything else kept as it is)
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    let hex = |b: u8| (b as char).to_digit(16);
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(high), Some(low)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((high * 16 + low) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Whether a path (without its query) is free of `.` and `..` segments and
/// backslashes, plain or percent-encoded, decoded once or twice
fn has_no_dot_segments(path: &str) -> bool {
    path.split('/').all(|raw| {
        let once = percent_decode(raw);
        let twice = percent_decode(&once);
        [raw.to_string(), once, twice].iter().all(|segment| {
            !segment.contains('\\') && segment.split('/').all(|part| part != "." && part != "..")
        })
    })
}

/// Whether a URL path ends in one of `extensions`
fn ends_with_any(path: &str, extensions: &[&str]) -> bool {
    let path = path.to_ascii_lowercase();
    extensions.iter().any(|ext| path.ends_with(ext))
}

/// A package file the proxy streams without reading
fn is_package_file(path: &str) -> bool {
    ends_with_any(path, PACKAGE_FILES)
}

/// A file pip or npm fetches: a package, or its PEP 658 metadata
fn is_fetched_file(path: &str) -> bool {
    ends_with_any(path, PACKAGE_FILES) || ends_with_any(path, PACKAGE_SIDE_FILES)
}

/// One npm path segment of a package name (`left-pad`, `@scope%2fname`)
fn npm_name(segment: &str) -> bool {
    !segment.is_empty() && !segment.starts_with(['.', '-', '_']) && segment != "-"
}

/// What npm asks a registry for: a package's metadata (`name`,
/// `@scope/name`, `@scope%2fname`) or its tarball (`name/-/file.tgz`,
/// `@scope/name/-/file.tgz`). Never the `/-/` API.
fn is_npm_package_path(rest: &str) -> bool {
    let segments: Vec<&str> = rest.split('/').collect();
    match segments.as_slice() {
        [name] => npm_name(name),
        [scope, name] => scoped(scope) && npm_name(name),
        [name, "-", file] => npm_name(name) && !scoped(name) && is_package_file(file),
        [scope, name, "-", file] => scoped(scope) && npm_name(name) && is_package_file(file),
        _ => false,
    }
}

/// Whether `text` starts a scoped npm name (`@scope`)
fn scoped(text: &str) -> bool {
    text.starts_with('@') && text.len() > 1
}

/// The registry's URLs as the proxy maps them: the configured URL, the
/// folder above pip's index, and the host's root
struct Mapping {
    registry: Registry,
    /// The configured URL, without a trailing `/`
    index: String,
    /// Its path, without a trailing `/` (`""` at the host's root)
    index_path: String,
    /// The folder holding pip's index (`.../simple` taken off)
    parent: String,
    parent_path: String,
    /// `https://<host>`
    origin: String,
    host: Url,
    /// Where this registry sits on the virtual host: `""`, or
    /// `/.scope/<name>` for one npm scope's registry
    mount: String,
}

/// Where a scope's registry sits on the npm virtual host
const SCOPE_MOUNT: &str = "/.scope";

impl Mapping {
    /// The registry of one npm scope (`@name:registry`), on its own mount
    fn scoped(name: &str, url: &str) -> Option<Self> {
        let mut mapping = Self::new(Registry::Npm, &RegistryUpstream::from_host(url))?;
        mapping.mount = format!("{SCOPE_MOUNT}/{name}");
        Some(mapping)
    }

    fn new(registry: Registry, upstream: &RegistryUpstream) -> Option<Self> {
        let index = upstream.url.trim().trim_end_matches('/').to_string();
        let host = Url::parse(&index).ok()?;
        host.host_str()?;
        let origin = host.origin().ascii_serialization();
        let parent = match index.rfind('/') {
            Some(slash) if slash >= origin.len() => index[..slash].to_string(),
            _ => origin.clone(),
        };
        let path_of = |url: &str| {
            Url::parse(url)
                .map(|u| u.path().trim_end_matches('/').to_string())
                .unwrap_or_default()
        };
        Some(Self {
            registry,
            index_path: path_of(&index),
            parent_path: path_of(&parent),
            index,
            parent,
            origin,
            host,
            mount: String::new(),
        })
    }

    /// The upstream URL for `path` (with its query) on the virtual host,
    /// only on the registry's own host and only a package path; else why not
    fn upstream_url(&self, path: &str) -> Result<Url, String> {
        let refuse = || {
            format!(
                "Only {} package paths go through the {} registry",
                self.registry.label(),
                self.registry.label()
            )
        };
        let bare = path.split(['?', '#']).next().unwrap_or_default();
        if !path.starts_with('/') || bare.contains("//") || !has_no_dot_segments(bare) {
            return Err(refuse());
        }
        // A scope's registry is reached under its mount (a rewritten tarball
        // URL), or by a package of that scope at the root; the rest is as
        // for any
        let path = match under(path, &self.mount).filter(|_| !self.mount.is_empty()) {
            Some("") => return Err(refuse()),
            Some(rest) => rest,
            None => path,
        };
        let (target, origin) = if let Some(rest) = under(path, ORIGIN_MOUNT) {
            (format!("{}{rest}", self.origin), true)
        } else {
            let target = match self.registry {
                Registry::Npm => format!("{}{path}", self.index),
                Registry::Pip => match under(path, PIP_INDEX_MOUNT) {
                    Some(rest) => format!("{}{rest}", self.index),
                    None => format!("{}{path}", self.parent),
                },
            };
            (target, false)
        };
        let url = Url::parse(&target).map_err(|_| refuse())?;
        if !self.same_host(&url) {
            return Err(refuse());
        }
        let allowed = if origin {
            is_fetched_file(url.path())
        } else {
            self.allows_path(url.path())
        };
        if allowed {
            Ok(url)
        } else {
            Err(refuse())
        }
    }

    /// Whether an upstream path on the registry host is a package path:
    /// npm metadata and tarballs under the registry URL; pip index pages
    /// under the index, and package files beside it
    fn allows_path(&self, path: &str) -> bool {
        if !has_no_dot_segments(path) {
            return false;
        }
        match self.registry {
            Registry::Npm => path
                .strip_prefix(&format!("{}/", self.index_path))
                .is_some_and(is_npm_package_path),
            Registry::Pip => {
                path == self.index_path
                    || path.starts_with(&format!("{}/", self.index_path))
                    || (path.starts_with(&format!("{}/", self.parent_path))
                        && is_fetched_file(path))
            }
        }
    }

    /// Whether `url` is on the registry's own scheme, host and port, with
    /// no user name
    fn same_host(&self, url: &Url) -> bool {
        url.scheme() == self.host.scheme()
            && url.host_str() == self.host.host_str()
            && url.port_or_known_default() == self.host.port_or_known_default()
            && url.username().is_empty()
            && url.password().is_none()
    }

    /// `text` with the registry's absolute URLs pointing at the virtual
    /// host: the most specific first, so each URL is mapped once
    fn rewrite(&self, text: &str) -> String {
        let root = format!("http://{}{}", self.registry.host(), self.mount);
        let mapped = match self.registry {
            Registry::Npm => replace_url(text, &self.index, &root),
            Registry::Pip => {
                let index = replace_url(text, &self.index, &format!("{root}{PIP_INDEX_MOUNT}"));
                replace_url(&index, &self.parent, &root)
            }
        };
        replace_url(&mapped, &self.origin, &format!("{root}{ORIGIN_MOUNT}"))
    }
}

/// What follows `mount` in `path` (`""`, `/…` or `?…`), if `path` is under it
fn under<'a>(path: &'a str, mount: &str) -> Option<&'a str> {
    let rest = path.strip_prefix(mount)?;
    (rest.is_empty() || rest.starts_with('/') || rest.starts_with('?')).then_some(rest)
}

/// `text` with each `from` that ends where a URL's part ends replaced by
/// `to`. `https://reg.example.com` is never taken out of
/// `https://reg.example.com.evil.net`.
fn replace_url(text: &str, from: &str, to: &str) -> String {
    if from.is_empty() {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(from) {
        let after = &rest[at + from.len()..];
        let ends = after.chars().next().is_none_or(|c| {
            !(c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '~' | '%' | ':' | '@'))
        });
        out.push_str(&rest[..at]);
        out.push_str(if ends { to } else { from });
        rest = after;
    }
    out.push_str(rest);
    out
}

/// Every form of the entry in `bytes` hidden, the longest first
fn hide_all(mut bytes: Vec<u8>, secrets: &[&str]) -> Vec<u8> {
    for secret in secrets {
        bytes = hide_key(bytes, secret);
    }
    bytes
}

/// A release kept for one agent, registry and entry, until it expires or
/// the box locks
struct Kept {
    until: Instant,
    released: ReleasedKey,
}

/// (agent, registry, entry, registry URL) → its release
type KeptKey = (String, Registry, String, String);

static KEPT: LazyLock<Mutex<HashMap<KeptKey, Kept>>> = LazyLock::new(Mutex::default);

fn kept() -> std::sync::MutexGuard<'static, HashMap<KeptKey, Kept>> {
    KEPT.lock().unwrap_or_else(|e| e.into_inner())
}

/// 407: who is asking isn't known
fn proxy_auth_required() -> Response {
    let mut response = error(
        StatusCode::PROXY_AUTHENTICATION_REQUIRED,
        "the package registries need this container's proxy token",
    );
    response.headers_mut().insert(
        header::PROXY_AUTHENTICATE,
        HeaderValue::from_static("Basic realm=\"nandi\""),
    );
    response
}

/// The Lock box login for a registry set in Settings: the normal release,
/// kept for this agent and registry for a while
async fn lock_box_login(
    context: &ProxyContext,
    identity: &str,
    registry: Registry,
    upstream: &RegistryUpstream,
    mapping: &Mapping,
    url: &Url,
) -> Result<ReleasedKey, String> {
    let Some(keys) = &context.keys else {
        return Err("this proxy has no Lock box".to_string());
    };
    let kept_key: KeptKey = (
        identity.to_string(),
        registry,
        upstream.entry.clone(),
        mapping.index.clone(),
    );
    let reused = {
        let mut kept = kept();
        kept.retain(|_, k| k.until > Instant::now());
        if keys.box_open() {
            kept.get(&kept_key).map(|k| k.released.clone())
        } else {
            kept.clear();
            None
        }
    };
    if let Some(released) = reused {
        return Ok(released);
    }
    let released = keys
        .release_for_registry(identity, &upstream.entry, url)
        .await?;
    kept().insert(
        kept_key,
        Kept {
            until: Instant::now() + RELEASE_TTL,
            released: released.clone(),
        },
    );
    Ok(released)
}

/// The registry this computer's own config names for `registry`, if it is
/// still the one in effect (`url`): a login is only ever sent to the
/// registry it was found for
fn host_upstream<'a>(
    host: &'a HostRegistries,
    registry: Registry,
    url: &str,
) -> Option<&'a HostUpstream> {
    let found = match registry {
        Registry::Pip => host.pip.as_ref(),
        Registry::Npm => host.npm.as_ref(),
    }?;
    (found.url.trim_end_matches('/') == url.trim_end_matches('/')).then_some(found)
}

/// The login a host file holds for `found`, ready to send, and the file it
/// came from. Only over https: a login on a plain-HTTP registry is refused,
/// with the reason. `Ok(None)` when the file holds no login: the registry is
/// used without one.
fn host_login(
    found: Option<&HostUpstream>,
    index: &str,
) -> Result<Option<(ReleasedKey, String)>, String> {
    let Some(credential) = found.and_then(|f| f.credential.as_ref()) else {
        return Ok(None);
    };
    if !index.starts_with("https://") {
        return Err(format!(
            "The login in {} is only sent over https, and this registry is {}. Ask for an https address, or set the registry in Settings",
            credential.source, index
        ));
    }
    let (header_value, secrets) = credential.secret.wire();
    Ok(Some((
        ReleasedKey {
            header: "authorization".to_string(),
            header_value,
            secrets,
        },
        credential.source.clone(),
    )))
}

/// A scope's registry that a request names
struct ScopeRoute<'a> {
    /// The scope without its `@`
    name: String,
    upstream: &'a HostUpstream,
}

/// The scoped registry a request path is for: `/.scope/<name>/...` (what a
/// scope's rewritten tarball URLs use), or a package of that scope
/// (`/@scope%2fname`, `/@scope/name`)
fn scope_route<'a>(
    path: &str,
    scopes: &'a BTreeMap<String, HostUpstream>,
) -> Option<ScopeRoute<'a>> {
    let bare = path.split(['?', '#']).next().unwrap_or_default();
    let name = if let Some(rest) = bare
        .strip_prefix(SCOPE_MOUNT)
        .and_then(|r| r.strip_prefix('/'))
    {
        rest.split('/').next().unwrap_or_default().to_string()
    } else {
        let first = percent_decode(bare.strip_prefix('/')?.split('/').next()?);
        // `@scope%2fname` decodes to `@scope/name`
        let scope = first.split('/').next()?;
        scope.strip_prefix('@')?.to_string()
    };
    if name.is_empty() {
        return None;
    }
    scopes
        .get(&format!("@{name}"))
        .map(|upstream| ScopeRoute { name, upstream })
}

/// Whether a reply is text the proxy rewrites (JSON, HTML, XML, text)
fn is_text(headers: &HeaderMap) -> bool {
    let encoded = headers
        .get(header::CONTENT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| !v.trim().eq_ignore_ascii_case("identity"));
    if encoded {
        return false;
    }
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    content_type.starts_with("text/")
        || content_type.contains("json")
        || content_type.contains("html")
        || content_type.contains("xml")
}

/// A request for `registry` from a container: see the module docs
pub(super) async fn handle(
    context: ProxyContext,
    registry: Registry,
    request: Request<Body>,
) -> Response {
    let started = Instant::now();
    let (parts, _body) = request.into_parts();
    let Some(identity) =
        tunnel::proxy_token(&parts.headers).and_then(|token| context.tokens.agent_for(&token))
    else {
        return proxy_auth_required();
    };
    let label = registry.label();
    let method = parts.method.clone();
    let path = parts
        .uri
        .path_and_query()
        .map(|p| p.as_str())
        .unwrap_or("/")
        .to_string();
    let target = format!(
        "{method} http://{}{} [{label} registry]",
        registry.host(),
        { path.split('?').next().unwrap_or_default() }
    );
    // Where a login found on this computer came from, once one is used: the
    // log says "using ~/.npmrc", never the value
    let used = Mutex::new(String::new());
    let entry = |allowed: bool, status: Option<u16>, error: Option<String>| EgressLogEntry {
        ts: audit::now_ms() as f64,
        agent_id: identity.clone(),
        kind: EgressKind::Fetch,
        target: format!("{target}{}", used.lock().unwrap_or_else(|e| e.into_inner())),
        allowed,
        status,
        duration_ms: Some(started.elapsed().as_secs_f64() * 1000.0),
        error,
    };

    // The agent opted in: the virtual host is in its own network.allow
    let capabilities = match context.capabilities(&identity) {
        Ok(capabilities) => capabilities,
        Err(response) => return response,
    };
    if !opted_in(&capabilities, registry) {
        let message = format!(
            "This agent doesn't use the {label} registry: add {} (or {}) to its network.allow",
            registry.host(),
            registry.public_hosts()[0]
        );
        record(entry(false, Some(403), Some(message.clone()))).await;
        return error(StatusCode::FORBIDDEN, &message);
    }
    if method != Method::GET && method != Method::HEAD {
        let message =
            "the package registries take GET and HEAD only: nothing is published through Nandi";
        record(entry(false, Some(405), Some(message.to_string()))).await;
        return error(StatusCode::METHOD_NOT_ALLOWED, message);
    }
    let registries = (context.registries)();
    let Some(upstream) = registry.upstream(&registries) else {
        return error(
            StatusCode::NOT_FOUND,
            &format!("No {label} registry is set in Settings › Package registries"),
        );
    };
    // A registry found in this computer's own config: its logins and, for
    // npm, one registry per scope
    let host = (context.host)();
    let from_host = upstream.found_on_host();
    let scoped = (from_host && registry == Registry::Npm)
        .then(|| scope_route(&path, &host.npm_scopes))
        .flatten();
    let mapping = match &scoped {
        Some(route) => Mapping::scoped(&route.name, &route.upstream.url),
        None => Mapping::new(registry, upstream),
    };
    let Some(mapping) = mapping else {
        return error(
            StatusCode::BAD_GATEWAY,
            &format!("The {label} registry's URL isn't valid"),
        );
    };
    let url = match mapping.upstream_url(&path) {
        Ok(url) => url,
        Err(message) => {
            record(entry(false, Some(400), Some(message.clone()))).await;
            return error(StatusCode::BAD_REQUEST, &message);
        }
    };

    let released = if from_host {
        let found = match &scoped {
            Some(route) => Some(route.upstream),
            None => host_upstream(&host, registry, &upstream.url),
        };
        match host_login(found, &mapping.index) {
            Ok(Some((released, source))) => {
                *used.lock().unwrap_or_else(|e| e.into_inner()) = format!(" using {source}");
                Some(released)
            }
            Ok(None) => None,
            Err(message) => {
                record(entry(false, Some(403), Some(message.clone()))).await;
                return error(StatusCode::FORBIDDEN, &message);
            }
        }
    } else {
        Some(
            match lock_box_login(&context, &identity, registry, upstream, &mapping, &url).await {
                Ok(released) => released,
                Err(message) => {
                    let message = format!("The {label} registry's token wasn't added: {message}");
                    record(entry(false, Some(403), Some(message.clone()))).await;
                    return error(StatusCode::FORBIDDEN, &message);
                }
            },
        )
    };
    let auth = match released
        .as_ref()
        .map(|r| HeaderValue::from_str(&r.header_value))
    {
        None => None,
        Some(Ok(mut auth)) => {
            // Kept out of any debug output of the request
            auth.set_sensitive(true);
            Some(auth)
        }
        Some(Err(_)) => {
            return error(
                StatusCode::FORBIDDEN,
                "the registry's login can't go in a request header",
            );
        }
    };
    let mut secrets: Vec<&str> = released
        .iter()
        .flat_map(|r| r.secrets.iter())
        .map(String::as_str)
        .filter(|s| !s.is_empty())
        .collect();
    secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
    let header_name = released.as_ref().map(|r| r.header.clone());

    let mut current = url.clone();
    let mut redirects = 0;
    let response = loop {
        let mut outgoing = super::company_ca::client(&CLIENT, &registries)
            .request(method.clone(), current.clone());
        for name in FORWARDED {
            for value in parts.headers.get_all(*name) {
                outgoing = outgoing.header(*name, value.clone());
            }
        }
        if let (Some(name), Some(auth)) = (&header_name, &auth) {
            outgoing = outgoing.header(name.as_str(), auth.clone());
        }
        let response = match outgoing.send().await {
            Ok(response) => response,
            Err(e) => {
                // Without the URL: it may carry secrets in its query
                let message = e.without_url().to_string();
                record(entry(true, None, Some(message.clone()))).await;
                return error(StatusCode::BAD_GATEWAY, &message);
            }
        };
        let location = response
            .headers()
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|l| current.join(l).ok());
        let Some(location) = location.filter(|_| response.status().is_redirection()) else {
            break response;
        };
        let home = url.host_str().unwrap_or_default();
        if !mapping.same_host(&location) {
            let elsewhere = location.host_str().unwrap_or("another site");
            let message = format!(
                "The {label} registry sent this download to {elsewhere}, another site. Nandi adds the registry's token only at {home} and doesn't follow it elsewhere. Ask the registry's admin to serve files from {home} itself (in Artifactory: turn off redirects to cloud storage)"
            );
            record(entry(false, Some(502), Some(message.clone()))).await;
            return error(StatusCode::BAD_GATEWAY, &message);
        }
        if !mapping.allows_path(location.path()) {
            let message = format!(
                "The {label} registry redirected to {}, which isn't a package path",
                redact_url(&location)
            );
            record(entry(false, Some(502), Some(message.clone()))).await;
            return error(StatusCode::BAD_GATEWAY, &message);
        }
        redirects += 1;
        if redirects > MAX_REDIRECTS {
            let message =
                format!("The {label} registry redirected more than {MAX_REDIRECTS} times");
            record(entry(true, Some(502), Some(message.clone()))).await;
            return error(StatusCode::BAD_GATEWAY, &message);
        }
        current = location;
    };

    let status = response.status().as_u16();
    let text = is_text(response.headers());
    // A package file streams as it comes; anything else is read and masked
    let package = !text && is_package_file(current.path());
    let mut reply = Response::builder().status(status);
    for (name, value) in response.headers() {
        if HOP_BY_HOP.contains(&name.as_str()) {
            continue;
        }
        let Ok(value) = value.to_str() else {
            continue;
        };
        let value = hide_all(mapping.rewrite(value).into_bytes(), &secrets);
        if let Ok(value) = HeaderValue::from_bytes(&value) {
            reply = reply.header(name, value);
        }
    }
    let body = if method == Method::HEAD {
        Body::empty()
    } else if package {
        Body::from_stream(response.bytes_stream())
    } else {
        let limit = if text {
            MAX_TEXT_BYTES
        } else {
            MAX_MASKED_BYTES
        };
        let bytes = match read_limited(response, limit).await {
            Ok(bytes) => bytes,
            Err(message) => {
                record(entry(true, Some(status), Some(message.clone()))).await;
                return error(StatusCode::BAD_GATEWAY, &message);
            }
        };
        let bytes = if text {
            match String::from_utf8(bytes) {
                Ok(text) => mapping.rewrite(&text).into_bytes(),
                Err(e) => e.into_bytes(),
            }
        } else {
            bytes
        };
        Body::from(hide_all(bytes, &secrets))
    };
    record(entry(true, Some(status), None)).await;
    reply.body(body).unwrap_or_else(|_| {
        error(
            StatusCode::BAD_GATEWAY,
            "the registry's reply was malformed",
        )
    })
}

async fn read_limited(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| e.without_url().to_string())?
    {
        if bytes.len() + chunk.len() > limit {
            return Err(format!(
                "the registry's reply is larger than {} MB and isn't a package file",
                limit / 1024 / 1024
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::super::http_proxy::KEY_HIDDEN;
    use super::super::tests::{allow_hosts, context_with_keys};
    use super::*;
    use crate::runtime::ProxyTokens;
    use crate::services::domain::lock_box::REGISTRIES_AGENT;
    use crate::services::egress::KeyRelease;
    use axum::response::IntoResponse;
    use axum::routing::any;
    use axum::Router;
    use std::sync::Arc;

    const TOKEN: &str = "reg-token-5f0c9a1e77";
    const ENTRY: &str = "artifactory";

    /// Releases `TOKEN` for `ENTRY` to `nandi:registries` only (the rules
    /// themselves are tested in `lock_box::tests`), and keeps each release
    #[derive(Default)]
    struct Registries(Mutex<Vec<String>>);

    #[async_trait::async_trait]
    impl KeyRelease for Registries {
        async fn release(&self, agent: &str, key: &str, url: &Url) -> Result<ReleasedKey, String> {
            self.0.lock().unwrap().push(format!("{agent} {key} {url}"));
            if agent != REGISTRIES_AGENT || key != ENTRY {
                return Err(format!("Key '{key}' wasn't released"));
            }
            Ok(ReleasedKey {
                header: "authorization".into(),
                header_value: format!("Bearer {TOKEN}"),
                secrets: vec![TOKEN.into()],
            })
        }
    }

    /// What reached a fake host: `<path> <authorization>` per request
    type Seen = Arc<Mutex<Vec<String>>>;

    fn seen_by(seen: &Seen, headers: &HeaderMap, path: &str) {
        let auth = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("-")
            .to_string();
        seen.lock().unwrap().push(format!("{path} {auth}"));
    }

    /// A host that counts what reaches it (where a CDN redirect points)
    async fn start_elsewhere() -> (u16, Seen) {
        let seen: Seen = Arc::default();
        let kept = seen.clone();
        let app = Router::new().fallback(any(move |uri: axum::http::Uri, headers: HeaderMap| {
            let kept = kept.clone();
            async move {
                seen_by(&kept, &headers, uri.path());
                "stolen"
            }
        }));
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, app).await });
        (port, seen)
    }

    /// A registry that wants `Bearer TOKEN`: an npm packument, a tarball,
    /// a pip index page, an echo of what it got, redirects, and an API
    /// that answers with other credentials
    async fn start_registry(elsewhere: u16) -> (u16, Seen) {
        let seen: Seen = Arc::default();
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let me = format!("http://127.0.0.1:{port}");
        let kept = seen.clone();
        let app = Router::new().fallback(any(
            move |method: Method, uri: axum::http::Uri, headers: HeaderMap| {
                let (kept, me) = (kept.clone(), me.clone());
                async move {
                    let path = uri.path().to_string();
                    seen_by(&kept, &headers, &format!("{method} {path}"));
                    let authed = headers
                        .get(header::AUTHORIZATION)
                        .is_some_and(|v| v == format!("Bearer {TOKEN}").as_str());
                    if !authed {
                        return (StatusCode::UNAUTHORIZED, "no token").into_response();
                    }
                    let json = [(header::CONTENT_TYPE, "application/json")];
                    let html = [(header::CONTENT_TYPE, "text/html")];
                    let bytes = [(header::CONTENT_TYPE, "application/octet-stream")];
                    match path.as_str() {
                        "/npm/left-pad" => (
                            json,
                            serde_json::json!({
                                "name": "left-pad",
                                "versions": { "1.0.0": { "dist": {
                                    "tarball": format!("{me}/npm/left-pad/-/left-pad-1.0.0.tgz")
                                } } },
                                "mirror": format!("http://127.0.0.1:{elsewhere}/left-pad-1.0.0.tgz"),
                                "lookalike": format!("{me}0/npm/x"),
                            })
                            .to_string(),
                        )
                            .into_response(),
                        "/npm/left-pad/-/left-pad-1.0.0.tgz" => {
                            (bytes, vec![0x1fu8, 0x8b, 0x08, 0x00]).into_response()
                        }
                        "/npm/echo" => (
                            [
                                (header::CONTENT_TYPE, "application/json".to_string()),
                                (header::WARNING, format!("199 - \"got Bearer {TOKEN}\"")),
                            ],
                            format!("{{\"youSent\":\"Bearer {TOKEN}\"}}"),
                        )
                            .into_response(),
                        // An error body that claims to be a file
                        "/npm/echo-bytes" => {
                            (bytes, format!("denied for Bearer {TOKEN}")).into_response()
                        }
                        "/npm/same-host" => (
                            StatusCode::FOUND,
                            [(header::LOCATION, "/npm/left-pad/-/left-pad-1.0.0.tgz")],
                        )
                            .into_response(),
                        "/npm/to-api" => (
                            StatusCode::FOUND,
                            [(header::LOCATION, "/api/security/apiKey")],
                        )
                            .into_response(),
                        "/npm/to-cdn" => (
                            StatusCode::FOUND,
                            [(
                                header::LOCATION,
                                format!("http://127.0.0.1:{elsewhere}/cdn/left-pad.tgz"),
                            )],
                        )
                            .into_response(),
                        "/pip/simple/requests/" => (
                            html,
                            format!(
                                "<a href=\"{me}/pip/packages/requests-2.0.whl#sha256=ab\">a</a>\
                                 <a href=\"{me}/files/requests-2.1.whl\">b</a>\
                                 <a href=\"../../packages/requests-1.0.whl\">c</a>"
                            ),
                        )
                            .into_response(),
                        "/pip/packages/requests-2.0.whl" | "/files/requests-2.1.whl" => {
                            (bytes, vec![0x50u8, 0x4b]).into_response()
                        }
                        "/api/security/apiKey" | "/npm/-/npm/v1/tokens" | "/npm/-/whoami" => {
                            (json, "{\"apiKey\":\"other-credential\"}").into_response()
                        }
                        _ => StatusCode::NOT_FOUND.into_response(),
                    }
                }
            },
        ));
        tokio::spawn(async move { axum::serve(listener, app).await });
        (port, seen)
    }

    struct Proxy {
        port: u16,
        token: String,
        releases: Arc<Registries>,
    }

    /// The real proxy server with the registries at `registry`, for an
    /// agent whose network.allow names `hosts`
    async fn start_proxy_for(registry: u16, hosts: &[&str]) -> Proxy {
        let tokens = ProxyTokens::default();
        // Each test its own agent, so no test reuses another's release
        let token = tokens.issue(&format!("writer-{}", uuid::Uuid::new_v4()));
        let releases = Arc::new(Registries::default());
        let configured = PackageRegistries {
            docker: None,
            pip: Some(RegistryUpstream {
                url: format!("http://127.0.0.1:{registry}/pip/simple"),
                entry: ENTRY.into(),
            }),
            npm: Some(RegistryUpstream {
                url: format!("http://127.0.0.1:{registry}/npm/"),
                entry: ENTRY.into(),
            }),
            ..Default::default()
        };
        let context = ProxyContext {
            registries: Arc::new(move || configured.clone()),
            ..context_with_keys(tokens, allow_hosts(hosts), releases.clone())
        };
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { super::super::serve(listener, Router::new(), context).await });
        Proxy {
            port,
            token,
            releases,
        }
    }

    /// An agent that opted in to both registries
    async fn start_proxy(registry: u16) -> Proxy {
        start_proxy_for(registry, &[PIP_HOST, NPM_HOST]).await
    }

    impl Proxy {
        /// A client the way pip and npm are set up in a container
        fn client(&self, token: Option<&str>) -> reqwest::Client {
            let mut proxy =
                reqwest::Proxy::http(format!("http://127.0.0.1:{}", self.port)).unwrap();
            if let Some(token) = token {
                proxy = proxy.basic_auth("container", token);
            }
            reqwest::Client::builder()
                .proxy(proxy)
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap()
        }

        async fn get(&self, url: &str) -> reqwest::Response {
            self.client(Some(&self.token))
                .get(url)
                .send()
                .await
                .unwrap()
        }

        fn releases(&self) -> Vec<String> {
            self.releases.0.lock().unwrap().clone()
        }
    }

    #[tokio::test]
    async fn registry_requests_carry_the_token_only_to_the_registry_host() {
        let (elsewhere, stolen) = start_elsewhere().await;
        let (registry, seen) = start_registry(elsewhere).await;
        let proxy = start_proxy(registry).await;

        let response = proxy.get("http://npm.nandi.internal/left-pad").await;
        assert_eq!(response.status(), 200);
        assert_eq!(
            seen.lock().unwrap().as_slice(),
            [format!("GET /npm/left-pad Bearer {TOKEN}")]
        );
        assert_eq!(
            proxy.releases(),
            [format!(
                "{REGISTRIES_AGENT} {ENTRY} http://127.0.0.1:{registry}/npm/left-pad"
            )],
            "released through the Lock box, as nandi:registries"
        );

        // A path that looks like another host is refused, never sent
        let response = proxy
            .get(&format!(
                "http://npm.nandi.internal//127.0.0.1:{elsewhere}/x"
            ))
            .await;
        assert_eq!(response.status(), 400);
        assert!(
            stolen.lock().unwrap().is_empty(),
            "the other host got nothing"
        );
        assert_eq!(seen.lock().unwrap().len(), 1, "nor did the registry");
    }

    #[tokio::test]
    async fn a_tarball_url_on_another_host_is_refused_not_authed() {
        let (elsewhere, stolen) = start_elsewhere().await;
        let (registry, _seen) = start_registry(elsewhere).await;
        let proxy = start_proxy(registry).await;

        let packument: serde_json::Value = proxy
            .get("http://npm.nandi.internal/left-pad")
            .await
            .json()
            .await
            .unwrap();
        let mirror = packument["mirror"].as_str().unwrap().to_string();
        assert_eq!(
            mirror,
            format!("http://127.0.0.1:{elsewhere}/left-pad-1.0.0.tgz"),
            "another host's URL isn't made to look like the registry's"
        );
        let releases = proxy.releases().len();

        // Asked for through the proxy, it never goes out, with or without the token
        let response = proxy.get(&mirror).await;
        assert_ne!(response.status(), 200);
        assert!(
            stolen.lock().unwrap().is_empty(),
            "{:?}",
            stolen.lock().unwrap()
        );
        assert_eq!(proxy.releases().len(), releases, "nothing released for it");
    }

    #[tokio::test]
    async fn registry_urls_in_replies_point_back_at_the_proxy() {
        let (elsewhere, _) = start_elsewhere().await;
        let (registry, seen) = start_registry(elsewhere).await;
        let proxy = start_proxy(registry).await;

        let packument: serde_json::Value = proxy
            .get("http://npm.nandi.internal/left-pad")
            .await
            .json()
            .await
            .unwrap();
        let tarball = packument["versions"]["1.0.0"]["dist"]["tarball"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(
            tarball,
            "http://npm.nandi.internal/left-pad/-/left-pad-1.0.0.tgz"
        );
        // A longer host name that starts the same is left alone
        assert_eq!(
            packument["lookalike"],
            format!("http://127.0.0.1:{registry}0/npm/x")
        );
        let file = proxy.get(&tarball).await;
        assert_eq!(file.status(), 200);
        assert_eq!(
            file.bytes().await.unwrap().as_ref(),
            [0x1f, 0x8b, 0x08, 0x00]
        );

        let page = proxy
            .get("http://pip.nandi.internal/simple/requests/")
            .await
            .text()
            .await
            .unwrap();
        assert!(
            page.contains("href=\"http://pip.nandi.internal/packages/requests-2.0.whl#sha256=ab\""),
            "{page}"
        );
        assert!(
            page.contains("href=\"http://pip.nandi.internal/.origin/files/requests-2.1.whl\""),
            "{page}"
        );
        assert!(
            page.contains("href=\"../../packages/requests-1.0.whl\""),
            "{page}"
        );
        assert!(!page.contains(&format!("127.0.0.1:{registry}")), "{page}");
        for url in [
            "http://pip.nandi.internal/packages/requests-2.0.whl",
            "http://pip.nandi.internal/.origin/files/requests-2.1.whl",
        ] {
            let file = proxy.get(url).await;
            assert_eq!(file.status(), 200, "{url}");
        }
        let seen = seen.lock().unwrap().clone();
        assert!(seen.contains(&format!(
            "GET /pip/packages/requests-2.0.whl Bearer {TOKEN}"
        )));
        assert!(seen.contains(&format!("GET /files/requests-2.1.whl Bearer {TOKEN}")));
    }

    #[tokio::test]
    async fn the_registry_token_is_masked_in_replies() {
        let (registry, _) = start_registry(1).await;
        let proxy = start_proxy(registry).await;
        let response = proxy.get("http://npm.nandi.internal/echo").await;
        assert_eq!(response.status(), 200);
        let headers = format!("{:?}", response.headers());
        let body = response.text().await.unwrap();
        assert!(!headers.contains(TOKEN), "a reply header: {headers}");
        assert!(headers.contains(KEY_HIDDEN), "{headers}");
        assert!(!body.contains(TOKEN), "{body}");
        assert!(body.contains(KEY_HIDDEN), "{body}");

        // Not a package file, whatever its content type says: masked too
        let body = proxy
            .get("http://npm.nandi.internal/echo-bytes")
            .await
            .text()
            .await
            .unwrap();
        assert!(!body.contains(TOKEN), "{body}");
        assert!(body.contains(KEY_HIDDEN), "{body}");
    }

    #[tokio::test]
    async fn registry_needs_a_proxy_token() {
        let (registry, seen) = start_registry(1).await;
        let proxy = start_proxy(registry).await;
        for token in [None, Some("guess")] {
            let response = proxy
                .client(token)
                .get("http://npm.nandi.internal/left-pad")
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), 407, "{token:?}");
            assert!(response.headers().contains_key(header::PROXY_AUTHENTICATE));
        }
        assert!(seen.lock().unwrap().is_empty(), "the registry got nothing");
        assert!(proxy.releases().is_empty(), "nothing was released");
    }

    #[tokio::test]
    async fn only_get_and_head() {
        let (registry, seen) = start_registry(1).await;
        let proxy = start_proxy(registry).await;
        let client = proxy.client(Some(&proxy.token));
        for method in [Method::POST, Method::PUT, Method::DELETE, Method::PATCH] {
            let response = client
                .request(method.clone(), "http://npm.nandi.internal/left-pad")
                .body("{}")
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), 405, "{method}");
        }
        assert!(seen.lock().unwrap().is_empty(), "nothing was sent");
        assert!(proxy.releases().is_empty(), "nothing was released");

        let head = client
            .head("http://npm.nandi.internal/left-pad")
            .send()
            .await
            .unwrap();
        assert_eq!(head.status(), 200);
        assert_eq!(
            seen.lock().unwrap().as_slice(),
            [format!("HEAD /npm/left-pad Bearer {TOKEN}")]
        );
    }

    #[tokio::test]
    async fn redirect_to_another_host_refused() {
        let (elsewhere, stolen) = start_elsewhere().await;
        let (registry, seen) = start_registry(elsewhere).await;
        let proxy = start_proxy(registry).await;

        let response = proxy.get("http://npm.nandi.internal/to-cdn").await;
        assert_eq!(response.status(), 502);
        let message = response.text().await.unwrap();
        assert!(message.contains("another site"), "{message}");
        assert!(stolen.lock().unwrap().is_empty(), "the CDN got nothing");

        // On the registry's own host, but not to a package path: refused
        let response = proxy.get("http://npm.nandi.internal/to-api").await;
        assert_eq!(response.status(), 502);
        assert!(!seen
            .lock()
            .unwrap()
            .iter()
            .any(|s| s.contains("/api/security")));

        // On the registry's own host, followed with the token
        let response = proxy.get("http://npm.nandi.internal/same-host").await;
        assert_eq!(response.status(), 200);
        assert_eq!(
            response.bytes().await.unwrap().as_ref(),
            [0x1f, 0x8b, 0x08, 0x00]
        );
        let seen = seen.lock().unwrap().clone();
        assert!(seen.contains(&format!("GET /npm/same-host Bearer {TOKEN}")));
        assert!(seen.contains(&format!(
            "GET /npm/left-pad/-/left-pad-1.0.0.tgz Bearer {TOKEN}"
        )));
    }

    #[tokio::test]
    async fn the_registry_api_and_dot_segments_are_never_reached() {
        let (registry, seen) = start_registry(1).await;
        let proxy = start_proxy(registry).await;
        for url in [
            "http://pip.nandi.internal/simple/../../../api/security/apiKey",
            "http://pip.nandi.internal/simple/%2e%2e/%2E%2E/api/security/apiKey",
            "http://pip.nandi.internal/%252e%252e/api/security/apiKey",
            "http://pip.nandi.internal/.origin/api/security/apiKey",
            "http://pip.nandi.internal/api/security/apiKey",
            "http://npm.nandi.internal/-/npm/v1/tokens",
            "http://npm.nandi.internal/-/whoami",
            "http://npm.nandi.internal/left-pad/../-/whoami",
        ] {
            let response = proxy.get(url).await;
            assert_eq!(response.status(), 400, "{url}");
            let body = response.text().await.unwrap();
            assert!(!body.contains("other-credential"), "{url}: {body}");
        }
        assert!(
            seen.lock().unwrap().is_empty(),
            "the registry got nothing: {:?}",
            seen.lock().unwrap()
        );
        assert!(proxy.releases().is_empty(), "nothing was released");
    }

    #[tokio::test]
    async fn an_agent_must_opt_in_to_a_registry() {
        let (registry, seen) = start_registry(1).await;
        // Its own network.allow has npm only; a `*` rule isn't an opt-in
        let proxy = start_proxy_for(registry, &[NPM_HOST, "*"]).await;
        let response = proxy
            .get("http://pip.nandi.internal/simple/requests/")
            .await;
        assert_eq!(response.status(), 403);
        let message = response.text().await.unwrap();
        assert!(message.contains("pip.nandi.internal"), "{message}");
        assert!(seen.lock().unwrap().is_empty());
        assert!(proxy.releases().is_empty());
        let response = proxy.get("http://npm.nandi.internal/left-pad").await;
        assert_eq!(response.status(), 200);
    }

    #[test]
    fn opted_in_truth_table() {
        let caps = |hosts: &[&str]| allow_hosts(hosts);
        for (hosts, pip, npm) in [
            (vec![PIP_HOST], true, false),
            (vec![NPM_HOST], false, true),
            (vec!["pypi.org"], true, false),
            (vec!["files.pythonhosted.org"], true, false),
            (vec!["PyPI.org"], true, false),
            (vec!["registry.npmjs.org"], false, true),
            (vec!["pypi.org", "registry.npmjs.org"], true, true),
            // A `*` rule names no registry
            (vec!["*"], false, false),
            (vec!["example.com", "*.pythonhosted.org"], false, false),
            (vec![], false, false),
        ] {
            assert_eq!(
                opted_in(&caps(&hosts), Registry::Pip),
                pip,
                "pip: {hosts:?}"
            );
            assert_eq!(
                opted_in(&caps(&hosts), Registry::Npm),
                npm,
                "npm: {hosts:?}"
            );
        }
    }

    #[test]
    fn a_connectors_capabilities_reach_both_virtual_hosts() {
        // What every stdio connector may reach (`connector_hosts`) starts with
        // the public package hosts
        let caps = allow_hosts(super::super::PACKAGE_REGISTRIES);
        assert!(opted_in(&caps, Registry::Pip));
        assert!(opted_in(&caps, Registry::Npm));
    }

    #[test]
    fn public_hosts_are_refused_only_for_a_registry_that_is_set() {
        let set = |pip: bool, npm: bool| {
            let upstream = |on: bool| {
                on.then(|| RegistryUpstream {
                    url: "https://art.example.com/x".into(),
                    entry: ENTRY.into(),
                })
            };
            PackageRegistries {
                docker: None,
                pip: upstream(pip),
                npm: upstream(npm),
                ..Default::default()
            }
        };
        let pip = public_host_refusal(&set(true, false), "pypi.org").unwrap();
        assert!(
            pip.contains("company pip registry") && pip.contains("Nandi sends pip there"),
            "{pip}"
        );
        assert!(public_host_refusal(&set(true, false), "FILES.pythonhosted.org").is_some());
        assert!(public_host_refusal(&set(true, false), "pypi.org.").is_some());
        assert!(public_host_refusal(&set(false, true), "registry.yarnpkg.com").is_some());
        assert!(public_host_refusal(&set(false, true), "registry.npmjs.org..").is_some());
        assert!(public_host_refusal(&set(true, false), "registry.npmjs.org").is_none());
        let npm = public_host_refusal(&set(false, true), "registry.npmjs.org").unwrap();
        assert!(npm.contains("company npm registry"), "{npm}");
        assert!(public_host_refusal(&set(false, true), "pypi.org").is_none());
        assert!(public_host_refusal(&set(true, true), "example.com").is_none());
        assert!(public_host_refusal(&PackageRegistries::default(), "pypi.org").is_none());
    }

    #[test]
    fn the_policy_switch_for_public_registries_covers_pip_and_npm_too() {
        let doc = crate::services::domain::managed_policy::ManagedPolicyDoc::parse(
            "version: 1
expires_at: '2999-01-01T00:00:00Z'
registries:
  public: false
",
            chrono::Utc::now(),
        )
        .unwrap();
        let _managed = crate::services::managed_policy::set_for_test(
            crate::services::managed_policy::LoadedPolicy::Active {
                doc: Box::new(doc),
                path: "managed-policy.yaml".into(),
            },
        );
        let none = PackageRegistries::default();
        let pip = public_host_refusal(&none, "pypi.org").unwrap();
        assert!(
            pip.contains("Public registries (packs, pip and npm) are turned off"),
            "{pip}"
        );
        assert!(public_host_refusal(&none, "registry.npmjs.org").is_some());
        assert!(public_host_refusal(&none, "example.com").is_none());
    }

    #[tokio::test]
    async fn an_agent_that_allows_the_public_host_uses_the_company_registry() {
        let (registry, seen) = start_registry(1).await;
        let proxy = start_proxy_for(registry, &["pypi.org", "registry.npmjs.org"]).await;
        assert_eq!(
            proxy
                .get("http://npm.nandi.internal/left-pad")
                .await
                .status(),
            200
        );
        assert!(!seen.lock().unwrap().is_empty());
        let response = proxy
            .get("http://pip.nandi.internal/simple/requests/")
            .await;
        assert_eq!(response.status(), 200);
    }

    #[tokio::test]
    async fn one_release_serves_a_whole_install() {
        let (registry, seen) = start_registry(1).await;
        let proxy = start_proxy(registry).await;
        for _ in 0..3 {
            for url in [
                "http://npm.nandi.internal/left-pad",
                "http://npm.nandi.internal/left-pad/-/left-pad-1.0.0.tgz",
            ] {
                assert_eq!(proxy.get(url).await.status(), 200, "{url}");
            }
        }
        assert_eq!(seen.lock().unwrap().len(), 6, "every file was fetched");
        assert_eq!(proxy.releases().len(), 1, "one release, one record");
    }

    #[test]
    fn proxy_env_has_no_credentials_in_registry_urls() {
        let configured = PackageRegistries {
            docker: Some("registry.example.com".into()),
            pip: Some(RegistryUpstream {
                url: "https://artifactory.example.com/api/pypi/pypi/simple".into(),
                entry: ENTRY.into(),
            }),
            npm: Some(RegistryUpstream {
                url: "https://artifactory.example.com/api/npm/npm/".into(),
                entry: ENTRY.into(),
            }),
            ..Default::default()
        };
        let env = super::super::proxy_env_with("proxy-tok", &configured);
        for expected in [
            "PIP_INDEX_URL=http://pip.nandi.internal/simple/",
            "PIP_TRUSTED_HOST=pip.nandi.internal",
            "NPM_CONFIG_REGISTRY=http://npm.nandi.internal/",
        ] {
            assert!(env.contains(&expected.to_string()), "{expected}: {env:?}");
        }
        for expected in [
            "UV_DEFAULT_INDEX=http://pip.nandi.internal/simple/",
            "YARN_NPM_REGISTRY_SERVER=http://npm.nandi.internal",
            "YARN_UNSAFE_HTTP_WHITELIST=npm.nandi.internal",
        ] {
            assert!(env.contains(&expected.to_string()), "{expected}: {env:?}");
        }
        let registry_vars: Vec<&String> = env
            .iter()
            .filter(|v| {
                ["PIP_", "NPM_", "UV_", "YARN_"]
                    .iter()
                    .any(|prefix| v.starts_with(prefix))
            })
            .collect();
        assert_eq!(registry_vars.len(), 6, "{registry_vars:?}");
        for var in &registry_vars {
            for leak in ["proxy-tok", "@", ENTRY, "artifactory.example.com", "https"] {
                assert!(!var.contains(leak), "{var} holds {leak}");
            }
        }
        // Never bypassed: the virtual hosts only exist on the proxy
        for var in env
            .iter()
            .filter(|v| v.to_ascii_uppercase().starts_with("NO_PROXY="))
        {
            assert!(!var.contains("nandi.internal"), "{var}");
        }
        assert!(!env.iter().any(|v| v.starts_with("DOCKER")), "{env:?}");

        let none = super::super::proxy_env_with("proxy-tok", &PackageRegistries::default());
        assert!(
            !none.iter().any(|v| ["PIP_", "NPM_", "UV_", "YARN_"]
                .iter()
                .any(|prefix| v.starts_with(prefix))),
            "{none:?}"
        );

        // Each registry brings only its own variables
        let pip_only = super::super::proxy_env_with(
            "proxy-tok",
            &PackageRegistries {
                npm: None,
                ..configured.clone()
            },
        );
        assert!(pip_only.iter().any(|v| v.starts_with("UV_DEFAULT_INDEX=")));
        assert!(!pip_only.iter().any(|v| v.starts_with("YARN_")));
        let npm_only = super::super::proxy_env_with(
            "proxy-tok",
            &PackageRegistries {
                pip: None,
                ..configured
            },
        );
        assert!(npm_only.iter().any(|v| v.starts_with("YARN_")));
        assert!(!npm_only.iter().any(|v| v.starts_with("UV_")));
    }

    fn mapping(registry: Registry, url: &str) -> Mapping {
        Mapping::new(
            registry,
            &RegistryUpstream {
                url: url.into(),
                entry: ENTRY.into(),
            },
        )
        .unwrap()
    }

    #[test]
    fn rewriting_maps_each_url_once_and_only_whole_urls() {
        let mapping = mapping(
            Registry::Pip,
            "https://reg.example.com/api/pypi/repo/simple/",
        );
        let text = "https://reg.example.com/api/pypi/repo/simple/x/ \
                    https://reg.example.com/api/pypi/repo/packages/y.whl \
                    https://reg.example.com/other/z.whl \
                    https://reg.example.com.evil.net/w";
        assert_eq!(
            mapping.rewrite(text),
            "http://pip.nandi.internal/simple/x/ \
             http://pip.nandi.internal/packages/y.whl \
             http://pip.nandi.internal/.origin/other/z.whl \
             https://reg.example.com.evil.net/w"
        );
    }

    #[test]
    fn only_package_paths_map_onto_the_registry() {
        let pip = mapping(
            Registry::Pip,
            "https://reg.example.com/api/pypi/repo/simple/",
        );
        for (path, upstream) in [
            ("/simple/", "https://reg.example.com/api/pypi/repo/simple/"),
            (
                "/simple/x/",
                "https://reg.example.com/api/pypi/repo/simple/x/",
            ),
            (
                "/packages/y-1.0.whl",
                "https://reg.example.com/api/pypi/repo/packages/y-1.0.whl",
            ),
            (
                "/packages/y-1.0.whl.metadata",
                "https://reg.example.com/api/pypi/repo/packages/y-1.0.whl.metadata",
            ),
            (
                "/.origin/other/z.tar.gz",
                "https://reg.example.com/other/z.tar.gz",
            ),
        ] {
            assert_eq!(pip.upstream_url(path).unwrap().as_str(), upstream, "{path}");
        }
        for path in [
            "/simple/../../x",
            "/simple/./x/",
            "/%2e%2e/api/x.whl",
            "/simple/%2E%2E/%2e%2e/api",
            "/simple/%252e%252e/api",
            "/simple/..%5c..%5capi",
            "/.origin/api/security/apiKey",
            "/.origin/../api/x.whl",
            "/api/security/encryptedPassword",
            "//evil.net/x.whl",
            "@evil.net/x",
        ] {
            assert!(pip.upstream_url(path).is_err(), "{path}");
        }

        let npm = mapping(Registry::Npm, "https://reg.example.com/api/npm/npm/");
        for path in [
            "/left-pad",
            "/@scope%2fpkg",
            "/@scope/pkg",
            "/left-pad/-/left-pad-1.0.0.tgz",
            "/@scope/pkg/-/pkg-1.0.0.tgz",
        ] {
            assert!(npm.upstream_url(path).is_ok(), "{path}");
        }
        for path in [
            "/-/npm/v1/tokens",
            "/-/whoami",
            "/-/v1/search?text=x",
            "/left-pad/../-/whoami",
            "/auth/@scope",
            "/left-pad/1.0.0",
            "/left-pad/-/notes.txt",
            "/.origin/api/npm/auth",
            "/",
        ] {
            assert!(npm.upstream_url(path).is_err(), "{path}");
        }
    }

    // ---- registries found in the host's own config ----------------------

    use crate::services::domain::host_registries::{HostCredential, HostSecret};

    const HOST_TOKEN: &str = "host-file-token-0a1b2c3d";

    fn host_upstream_at(url: &str, secret: Option<HostSecret>) -> HostUpstream {
        HostUpstream {
            url: url.to_string(),
            credential: secret.map(|secret| HostCredential {
                secret,
                source: "~/.npmrc".into(),
                always_auth: false,
            }),
            source: "~/.npmrc".into(),
        }
    }

    /// A registry that wants no login: records `<path> <authorization>`
    async fn start_open_registry() -> (u16, Seen) {
        let seen: Seen = Arc::default();
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let me = format!("http://127.0.0.1:{port}");
        let kept = seen.clone();
        let app = Router::new().fallback(any(
            move |method: Method, uri: axum::http::Uri, headers: HeaderMap| {
                let (kept, me) = (kept.clone(), me.clone());
                async move {
                    let path = uri.path().to_string();
                    seen_by(&kept, &headers, &format!("{method} {path}"));
                    let json = [(header::CONTENT_TYPE, "application/json")];
                    match path.as_str() {
                        "/npm/left-pad" => (
                            json,
                            serde_json::json!({ "versions": { "1.0.0": { "dist": {
                                "tarball": format!("{me}/npm/left-pad/-/left-pad-1.0.0.tgz")
                            } } } })
                            .to_string(),
                        )
                            .into_response(),
                        "/scoped/@acme%2fwidget" => (
                            json,
                            serde_json::json!({ "versions": { "1.0.0": { "dist": {
                                "tarball": format!("{me}/scoped/@acme/widget/-/widget-1.0.0.tgz")
                            } } } })
                            .to_string(),
                        )
                            .into_response(),
                        "/scoped/@acme/widget/-/widget-1.0.0.tgz" => (
                            [(header::CONTENT_TYPE, "application/octet-stream")],
                            vec![0x1fu8, 0x8b],
                        )
                            .into_response(),
                        _ => StatusCode::NOT_FOUND.into_response(),
                    }
                }
            },
        ));
        tokio::spawn(async move { axum::serve(listener, app).await });
        (port, seen)
    }

    /// The real proxy with `registries` in effect and `host` as this
    /// computer's own config. No Lock box releases anything.
    async fn start_host_proxy(registries: PackageRegistries, host: HostRegistries) -> Proxy {
        let tokens = ProxyTokens::default();
        let token = tokens.issue(&format!("writer-{}", uuid::Uuid::new_v4()));
        let releases = Arc::new(Registries::default());
        let host = Arc::new(host);
        let context = ProxyContext {
            registries: Arc::new(move || registries.clone()),
            host: Arc::new(move || host.clone()),
            ..context_with_keys(tokens, allow_hosts(&[PIP_HOST, NPM_HOST]), releases.clone())
        };
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { super::super::serve(listener, Router::new(), context).await });
        Proxy {
            port,
            token,
            releases,
        }
    }

    fn effective_npm(url: &str) -> PackageRegistries {
        PackageRegistries {
            npm: Some(RegistryUpstream::from_host(url)),
            ..PackageRegistries::default()
        }
    }

    #[tokio::test]
    async fn a_host_registry_without_a_login_is_used_without_one_and_without_the_lock_box() {
        let (port, seen) = start_open_registry().await;
        let url = format!("http://127.0.0.1:{port}/npm/");
        let host = HostRegistries {
            npm: Some(host_upstream_at(&url, None)),
            ..HostRegistries::default()
        };
        let proxy = start_host_proxy(effective_npm(&url), host).await;
        let response = proxy.get("http://npm.nandi.internal/left-pad").await;
        assert_eq!(response.status(), 200);
        let body = response.text().await.unwrap();
        assert!(
            body.contains("http://npm.nandi.internal/left-pad/-/left-pad-1.0.0.tgz"),
            "{body}"
        );
        assert_eq!(seen.lock().unwrap().as_slice(), ["GET /npm/left-pad -"]);
        assert!(proxy.releases().is_empty(), "the Lock box wasn't asked");
    }

    #[tokio::test]
    async fn a_login_found_in_a_file_is_never_sent_over_plain_http() {
        let (port, seen) = start_open_registry().await;
        let url = format!("http://127.0.0.1:{port}/npm/");
        let host = HostRegistries {
            npm: Some(host_upstream_at(
                &url,
                Some(HostSecret::Token(HOST_TOKEN.into())),
            )),
            ..HostRegistries::default()
        };
        let proxy = start_host_proxy(effective_npm(&url), host).await;
        let response = proxy.get("http://npm.nandi.internal/left-pad").await;
        assert_eq!(response.status(), 403);
        let message = response.text().await.unwrap();
        assert!(message.contains("only sent over https"), "{message}");
        assert!(message.contains("~/.npmrc"), "names the file: {message}");
        assert!(!message.contains(HOST_TOKEN), "{message}");
        assert!(
            seen.lock().unwrap().is_empty(),
            "nothing reached the registry"
        );
    }

    #[test]
    fn a_host_login_is_sent_only_over_https_and_only_to_its_own_registry() {
        let token = HostSecret::Token(HOST_TOKEN.into());
        let found = host_upstream_at("https://art.example.com/api/npm/npm/", Some(token));
        let (released, source) = host_login(Some(&found), "https://art.example.com/api/npm/npm")
            .unwrap()
            .unwrap();
        assert_eq!(released.header, "authorization");
        assert_eq!(released.header_value, format!("Bearer {HOST_TOKEN}"));
        assert_eq!(released.secrets, [HOST_TOKEN]);
        assert_eq!(source, "~/.npmrc");
        assert!(
            !format!("{released:?}").contains(HOST_TOKEN),
            "Debug hides it"
        );

        // No login in the file: used without one
        let open = host_upstream_at("https://art.example.com/", None);
        assert!(host_login(Some(&open), "https://art.example.com")
            .unwrap()
            .is_none());
        assert!(host_login(None, "https://art.example.com")
            .unwrap()
            .is_none());
        // Plain http
        assert!(host_login(Some(&found), "http://art.example.com").is_err());

        // The login belongs to the registry it was found for
        let host = HostRegistries {
            npm: Some(found),
            ..HostRegistries::default()
        };
        assert!(
            host_upstream(&host, Registry::Npm, "https://art.example.com/api/npm/npm").is_some()
        );
        assert!(host_upstream(&host, Registry::Npm, "https://evil.example.com/").is_none());
        assert!(
            host_upstream(&host, Registry::Pip, "https://art.example.com/api/npm/npm/").is_none()
        );
    }

    #[test]
    fn a_basic_login_hides_every_form() {
        let found = host_upstream_at(
            "https://art.example.com/simple",
            Some(HostSecret::Basic {
                user: "alice".into(),
                password: HOST_TOKEN.into(),
            }),
        );
        let (released, _) = host_login(Some(&found), "https://art.example.com/simple")
            .unwrap()
            .unwrap();
        assert!(released.header_value.starts_with("Basic "));
        assert!(released.secrets.contains(&HOST_TOKEN.to_string()));
        assert!(released.secrets.contains(&format!("alice:{HOST_TOKEN}")));
        assert_eq!(released.secrets.len(), 3);
    }

    fn scopes() -> BTreeMap<String, HostUpstream> {
        BTreeMap::from([(
            "@acme".to_string(),
            host_upstream_at("https://acme.example.com/api/npm/acme/", None),
        )])
    }

    #[test]
    fn scoped_packages_route_to_their_scopes_registry() {
        let scopes = scopes();
        for path in [
            "/@acme%2fwidget",
            "/@acme%2Fwidget",
            "/%40acme%2fwidget",
            "/@acme/widget",
            "/@acme/widget/-/widget-1.0.0.tgz",
            "/.scope/acme/@acme/widget/-/widget-1.0.0.tgz",
            "/.scope/acme/@acme%2fwidget?write=true",
        ] {
            let route = scope_route(path, &scopes).unwrap_or_else(|| panic!("{path}"));
            assert_eq!(route.name, "acme", "{path}");
        }
        for path in [
            "/left-pad",
            "/@other%2fwidget",
            "/.scope/other/x",
            "/.scope/",
            "/",
        ] {
            assert!(scope_route(path, &scopes).is_none(), "{path}");
        }
    }

    #[test]
    fn a_scopes_urls_are_rewritten_to_its_mount_and_mapped_back() {
        let acme = Mapping::scoped("acme", "https://acme.example.com/api/npm/acme/").unwrap();
        let text = r#"{"tarball":"https://acme.example.com/api/npm/acme/@acme/widget/-/widget-1.0.0.tgz"}"#;
        assert_eq!(
            acme.rewrite(text),
            r#"{"tarball":"http://npm.nandi.internal/.scope/acme/@acme/widget/-/widget-1.0.0.tgz"}"#
        );
        // The mount maps back onto the scope's registry, with its own login
        let url = acme
            .upstream_url("/.scope/acme/@acme/widget/-/widget-1.0.0.tgz")
            .unwrap();
        assert_eq!(
            url.as_str(),
            "https://acme.example.com/api/npm/acme/@acme/widget/-/widget-1.0.0.tgz"
        );
        // A package of the scope by its plain path
        assert_eq!(
            acme.upstream_url("/@acme%2fwidget").unwrap().as_str(),
            "https://acme.example.com/api/npm/acme/@acme%2fwidget"
        );
        for path in [
            "/.scope/acme",
            "/.scope/acme/",
            "/.scope/acme/-/whoami",
            "/.scope/acme/../x",
            "/.scope/acme/.origin/api/security/apiKey",
        ] {
            assert!(acme.upstream_url(path).is_err(), "{path}");
        }
        // The default registry never serves a scope's mount
        let default = mapping(Registry::Npm, "https://reg.example.com/npm/");
        assert!(default.upstream_url("/.scope/acme/@acme/widget").is_err());
    }

    #[tokio::test]
    async fn a_scoped_package_goes_to_its_scopes_registry_and_its_tarball_stays_there() {
        let (default_port, default_seen) = start_open_registry().await;
        let (scope_port, scope_seen) = start_open_registry().await;
        let default_url = format!("http://127.0.0.1:{default_port}/npm/");
        let scope_url = format!("http://127.0.0.1:{scope_port}/scoped/");
        let host = HostRegistries {
            npm: Some(host_upstream_at(&default_url, None)),
            npm_scopes: BTreeMap::from([("@acme".to_string(), host_upstream_at(&scope_url, None))]),
            ..HostRegistries::default()
        };
        let proxy = start_host_proxy(effective_npm(&default_url), host).await;

        let response = proxy.get("http://npm.nandi.internal/@acme%2fwidget").await;
        assert_eq!(response.status(), 200);
        let body = response.text().await.unwrap();
        assert!(
            body.contains("http://npm.nandi.internal/.scope/acme/@acme/widget/-/widget-1.0.0.tgz"),
            "{body}"
        );
        let response = proxy
            .get("http://npm.nandi.internal/.scope/acme/@acme/widget/-/widget-1.0.0.tgz")
            .await;
        assert_eq!(response.status(), 200);
        assert_eq!(
            scope_seen.lock().unwrap().as_slice(),
            [
                "GET /scoped/@acme%2fwidget -".to_string(),
                "GET /scoped/@acme/widget/-/widget-1.0.0.tgz -".to_string()
            ]
        );
        assert!(
            default_seen.lock().unwrap().is_empty(),
            "the default registry saw nothing"
        );

        // Everything else still goes to the default registry
        assert_eq!(
            proxy
                .get("http://npm.nandi.internal/left-pad")
                .await
                .status(),
            200
        );
        assert_eq!(default_seen.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn an_override_in_settings_is_one_upstream_for_every_package() {
        let (default_port, _default_seen) = start_open_registry().await;
        let (scope_port, scope_seen) = start_open_registry().await;
        // The override names a Lock box entry, so the host's scopes don't apply
        let configured = PackageRegistries {
            npm: Some(RegistryUpstream {
                url: format!("http://127.0.0.1:{default_port}/npm/"),
                entry: ENTRY.into(),
            }),
            ..PackageRegistries::default()
        };
        let host = HostRegistries {
            npm_scopes: BTreeMap::from([(
                "@acme".to_string(),
                host_upstream_at(&format!("http://127.0.0.1:{scope_port}/scoped/"), None),
            )]),
            ..HostRegistries::default()
        };
        let proxy = start_host_proxy(configured, host).await;
        let _ = proxy.get("http://npm.nandi.internal/@acme%2fwidget").await;
        assert!(scope_seen.lock().unwrap().is_empty());
    }
}
