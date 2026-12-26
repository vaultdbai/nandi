//! The company's pip and npm registries, for containers, with the token
//! added here and never in a container.
//!
//! A container gets `PIP_INDEX_URL=http://pip.nandi.internal/simple/` and
//! `NPM_CONFIG_REGISTRY=http://npm.nandi.internal/` ([`registry_env`]), with
//! no credentials, and only when the registry is set (Settings › Package
//! registries, `package_registries:` in settings.yaml). pip and npm send
//! those plain-HTTP requests to the container's `HTTP_PROXY` (through the
//! relay to this proxy) in absolute form, with the proxy token as
//! `Proxy-Authorization`: pip's `requests` and npm 10's `@npmcli/agent`
//! (`http-proxy-agent`) both send a proxy URL's user and password that way.
//! For each request the proxy:
//!
//! 1. Checks the proxy token (407 without one).
//! 2. Takes GET and HEAD only: nothing is published through it.
//! 3. Maps the path onto the configured registry, on its own host only.
//! 4. Releases the registry's Lock box entry through the normal release
//!    ([`super::KeyRelease`], as `nandi:registries`): the entry's sites,
//!    allowed agents and lock level all apply. Only `https` on 443.
//! 5. Follows a redirect only on the registry's own host. A redirect to
//!    another host (Artifactory sending files to a CDN) is refused with the
//!    reason, never followed with or without the token.
//! 6. Points the registry's absolute URLs in the reply (npm `dist.tarball`,
//!    pip index `href`s) back at the virtual host, so the next request
//!    comes here too, and hides the token wherever the reply echoes it.
//!    Text replies (JSON, HTML) are read whole to do this; files stream.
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

use std::sync::LazyLock;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::Request;
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::Response;
use reqwest::Url;

use super::http_proxy::{client_builder, hide_key, redact_url, HOP_BY_HOP, KEY_HIDDEN};
use super::{error, record, tunnel, EgressKind, EgressLogEntry, ProxyContext};
use crate::audit;
use crate::services::domain::lock_box::REGISTRIES_AGENT;
use crate::services::domain::settings::{PackageRegistries, RegistryUpstream};

/// The virtual host pip reaches the company's pip index at
pub const PIP_HOST: &str = "pip.nandi.internal";
/// The virtual host npm reaches the company's npm registry at
pub const NPM_HOST: &str = "npm.nandi.internal";

/// Where `/.origin/<p>` points: the registry host's root
const ORIGIN_MOUNT: &str = "/.origin";
/// pip's index on its virtual host
const PIP_INDEX_MOUNT: &str = "/simple";
/// A whole package download may take a while; a stall still ends it
const TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// The largest JSON or HTML reply read whole (a big npm packument)
const MAX_TEXT_BYTES: usize = 128 * 1024 * 1024;
/// Redirects followed on the registry's own host
const MAX_REDIRECTS: usize = 5;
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    }
    if registries.npm.is_some() {
        env.push(format!("NPM_CONFIG_REGISTRY=http://{NPM_HOST}/"));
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

/// The registry's URLs as the proxy maps them: the configured URL, the
/// folder above pip's index, and the host's root
struct Mapping {
    registry: Registry,
    /// The configured URL, without a trailing `/`
    index: String,
    /// The folder holding pip's index (`.../simple` taken off)
    parent: String,
    /// `https://<host>`
    origin: String,
    host: Url,
}

impl Mapping {
    fn new(registry: Registry, upstream: &RegistryUpstream) -> Option<Self> {
        let index = upstream.url.trim().trim_end_matches('/').to_string();
        let host = Url::parse(&index).ok()?;
        host.host_str()?;
        let origin = host.origin().ascii_serialization();
        let parent = match index.rfind('/') {
            Some(slash) if slash >= origin.len() => index[..slash].to_string(),
            _ => origin.clone(),
        };
        Some(Self {
            registry,
            index,
            parent,
            origin,
            host,
        })
    }

    /// The upstream URL for `path` (with its query) on the virtual host,
    /// only ever on the registry's own scheme, host and port
    fn upstream_url(&self, path: &str) -> Option<Url> {
        if !path.starts_with('/') {
            return None;
        }
        let target = if let Some(rest) = under(path, ORIGIN_MOUNT) {
            format!("{}{rest}", self.origin)
        } else {
            match self.registry {
                Registry::Npm => format!("{}{path}", self.index),
                Registry::Pip => match under(path, PIP_INDEX_MOUNT) {
                    Some(rest) => format!("{}{rest}", self.index),
                    None => format!("{}{path}", self.parent),
                },
            }
        };
        let url = Url::parse(&target).ok()?;
        self.same_host(&url).then_some(url)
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
        let root = format!("http://{}", self.registry.host());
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

/// Whether a reply is text the proxy reads whole, to rewrite and mask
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
    let method = parts.method.clone();
    if method != Method::GET && method != Method::HEAD {
        return error(
            StatusCode::METHOD_NOT_ALLOWED,
            "the package registries take GET and HEAD only: nothing is published through Nandi",
        );
    }
    let registries = (context.registries)();
    let label = registry.label();
    let Some(upstream) = registry.upstream(&registries) else {
        return error(
            StatusCode::NOT_FOUND,
            &format!("No {label} registry is set in Settings › Package registries"),
        );
    };
    let Some(mapping) = Mapping::new(registry, upstream) else {
        return error(
            StatusCode::BAD_GATEWAY,
            &format!("The {label} registry's URL in Settings isn't valid"),
        );
    };
    let path = parts
        .uri
        .path_and_query()
        .map(|p| p.as_str())
        .unwrap_or("/");
    let Some(url) = mapping.upstream_url(path) else {
        return error(
            StatusCode::BAD_REQUEST,
            &format!("That path isn't on the {label} registry"),
        );
    };

    let target = format!(
        "{method} {} [{label} registry, entry {}]",
        redact_url(&url),
        upstream.entry
    );
    let entry = |allowed: bool, status: Option<u16>, error: Option<String>| EgressLogEntry {
        ts: audit::now_ms() as f64,
        agent_id: identity.clone(),
        kind: EgressKind::Fetch,
        target: target.clone(),
        allowed,
        status,
        duration_ms: Some(started.elapsed().as_secs_f64() * 1000.0),
        error,
    };

    // The normal release: the entry's sites, agents and lock level
    let Some(keys) = &context.keys else {
        let message = "this proxy has no Lock box".to_string();
        record(entry(false, Some(403), Some(message.clone()))).await;
        return error(StatusCode::FORBIDDEN, &message);
    };
    let released = match keys.release(REGISTRIES_AGENT, &upstream.entry, &url).await {
        Ok(released) => released,
        Err(message) => {
            let message = format!("The {label} registry's token wasn't added: {message}");
            record(entry(false, Some(403), Some(message.clone()))).await;
            return error(StatusCode::FORBIDDEN, &message);
        }
    };
    let Ok(mut auth) = HeaderValue::from_str(&released.header_value) else {
        return error(
            StatusCode::FORBIDDEN,
            "the registry's entry can't go in a request header",
        );
    };
    // Kept out of any debug output of the request
    auth.set_sensitive(true);

    let mut current = url.clone();
    let mut redirects = 0;
    let response = loop {
        let mut outgoing = CLIENT.request(method.clone(), current.clone());
        for name in FORWARDED {
            for value in parts.headers.get_all(*name) {
                outgoing = outgoing.header(*name, value.clone());
            }
        }
        outgoing = outgoing.header(released.header.as_str(), auth.clone());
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
        if !mapping.same_host(&location) {
            let elsewhere = location.host_str().unwrap_or("another site");
            let home = url.host_str().unwrap_or_default();
            let message = format!(
                "The {label} registry sent this download to {elsewhere}, another site. Nandi adds the registry's token only at {home} and doesn't follow it elsewhere. Ask the registry's admin to serve files from {home} itself (in Artifactory: turn off redirects to cloud storage)"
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
    let secret = released.secret.as_str();
    let text = method != Method::HEAD && is_text(response.headers());
    let mut reply = Response::builder().status(status);
    for (name, value) in response.headers() {
        if HOP_BY_HOP.contains(&name.as_str()) {
            continue;
        }
        let Ok(value) = value.to_str() else {
            continue;
        };
        let mut value = mapping.rewrite(value);
        if !secret.is_empty() {
            value = value.replace(secret, KEY_HIDDEN);
        }
        if let Ok(value) = HeaderValue::from_str(&value) {
            reply = reply.header(name, value);
        }
    }
    let body = if method == Method::HEAD {
        Body::empty()
    } else if text {
        let bytes = match read_limited(response).await {
            Ok(bytes) => bytes,
            Err(message) => {
                record(entry(true, Some(status), Some(message.clone()))).await;
                return error(StatusCode::BAD_GATEWAY, &message);
            }
        };
        let bytes = match String::from_utf8(bytes) {
            Ok(text) => mapping.rewrite(&text).into_bytes(),
            Err(e) => e.into_bytes(),
        };
        Body::from(hide_key(bytes, secret))
    } else {
        // A package file: streamed as it comes
        Body::from_stream(response.bytes_stream())
    };
    record(entry(true, Some(status), None)).await;
    reply.body(body).unwrap_or_else(|_| {
        error(
            StatusCode::BAD_GATEWAY,
            "the registry's reply was malformed",
        )
    })
}

async fn read_limited(mut response: reqwest::Response) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| e.without_url().to_string())?
    {
        if bytes.len() + chunk.len() > MAX_TEXT_BYTES {
            return Err(format!(
                "the registry's reply is larger than {} MB",
                MAX_TEXT_BYTES / 1024 / 1024
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{allow_hosts, context_with_keys};
    use super::*;
    use crate::runtime::ProxyTokens;
    use crate::services::egress::KeyRelease;
    use crate::services::lock_box::ReleasedKey;
    use axum::response::IntoResponse;
    use axum::routing::any;
    use axum::Router;
    use std::sync::{Arc, Mutex};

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
                secret: TOKEN.into(),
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
    /// a pip index page, an echo of what it got, and redirects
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
                        "/npm/same-host" => (
                            StatusCode::FOUND,
                            [(header::LOCATION, "/npm/left-pad/-/left-pad-1.0.0.tgz")],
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

    /// The real proxy server with the registries at `registry`
    async fn start_proxy(registry: u16) -> Proxy {
        let tokens = ProxyTokens::default();
        let token = tokens.issue("writer");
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
        };
        let context = ProxyContext {
            registries: Arc::new(move || configured.clone()),
            // The agent may reach nothing itself: the registry is the proxy's
            ..context_with_keys(tokens, allow_hosts(&[]), releases.clone())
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

    impl Proxy {
        /// A client the way pip and npm are set up in a container
        fn client(&self, token: Option<&str>) -> reqwest::Client {
            let mut proxy =
                reqwest::Proxy::http(format!("http://127.0.0.1:{}", self.port)).unwrap();
            if let Some(token) = token {
                proxy = proxy.basic_auth("nandi", token);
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

        // A path that looks like another host stays on the registry's
        let response = proxy
            .get(&format!(
                "http://npm.nandi.internal//127.0.0.1:{elsewhere}/x"
            ))
            .await;
        assert_eq!(response.status(), 404);
        assert!(
            stolen.lock().unwrap().is_empty(),
            "the other host got nothing"
        );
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
        assert!(!headers.contains(TOKEN), "{headers}");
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
        };
        let env = super::super::proxy_env_with("proxy-tok", &configured);
        for expected in [
            "PIP_INDEX_URL=http://pip.nandi.internal/simple/",
            "PIP_TRUSTED_HOST=pip.nandi.internal",
            "NPM_CONFIG_REGISTRY=http://npm.nandi.internal/",
        ] {
            assert!(env.contains(&expected.to_string()), "{expected}: {env:?}");
        }
        let registry_vars: Vec<&String> = env
            .iter()
            .filter(|v| v.starts_with("PIP_") || v.starts_with("NPM_"))
            .collect();
        assert_eq!(registry_vars.len(), 3, "{registry_vars:?}");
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
            !none
                .iter()
                .any(|v| v.starts_with("PIP_") || v.starts_with("NPM_")),
            "{none:?}"
        );
    }

    #[test]
    fn rewriting_maps_each_url_once_and_only_whole_urls() {
        let mapping = Mapping::new(
            Registry::Pip,
            &RegistryUpstream {
                url: "https://reg.example.com/api/pypi/repo/simple/".into(),
                entry: ENTRY.into(),
            },
        )
        .unwrap();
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
        assert_eq!(
            mapping.upstream_url("/simple/x/").unwrap().as_str(),
            "https://reg.example.com/api/pypi/repo/simple/x/"
        );
        assert_eq!(
            mapping.upstream_url("/packages/y.whl").unwrap().as_str(),
            "https://reg.example.com/api/pypi/repo/packages/y.whl"
        );
        assert_eq!(
            mapping
                .upstream_url("/.origin/other/z.whl")
                .unwrap()
                .as_str(),
            "https://reg.example.com/other/z.whl"
        );
        assert!(mapping.upstream_url("@evil.net/x").is_none());
        assert_eq!(
            mapping.upstream_url("//evil.net/x").unwrap().host_str(),
            Some("reg.example.com")
        );
    }
}
