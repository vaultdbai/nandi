//! What this computer's own npm, pip and uv config says about package
//! registries. Pure: file text and an environment map in, values out. The
//! files are found and read in `egress::host_registries`.
//!
//! A token found here is used by Nandi's egress proxy on the host and
//! nowhere else: a container only ever sees the virtual hosts. So every
//! secret is a [`HostSecret`], which never prints and is wiped when dropped.

use std::collections::{BTreeMap, HashMap};

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use zeroize::Zeroize;

use super::settings::{PackageRegistries, RegistryUpstream};

/// The public registries a company registry replaces. A host config that
/// names one of these has no company registry.
pub(crate) const PUBLIC_HOSTS: &[&str] = &[
    "registry.npmjs.org",
    "registry.yarnpkg.com",
    "pypi.org",
    "files.pythonhosted.org",
];

/// Nandi's own virtual hosts end with this. A config pointing there is
/// Nandi's own container environment, never a company's registry.
const VIRTUAL_SUFFIX: &str = ".nandi.internal";

/// A secret read from a host file. Never in `Debug`, an error or a log line;
/// zeroed when dropped.
#[derive(Clone, PartialEq, Eq)]
pub enum HostSecret {
    /// An API key or token, sent as `Bearer <token>`
    Token(String),
    /// A login, sent as HTTP Basic
    Basic { user: String, password: String },
}

impl std::fmt::Debug for HostSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HostSecret([hidden])")
    }
}

impl Drop for HostSecret {
    fn drop(&mut self) {
        match self {
            Self::Token(token) => token.zeroize(),
            Self::Basic { user, password } => {
                user.zeroize();
                password.zeroize();
            }
        }
    }
}

impl HostSecret {
    /// The `Authorization` header value, and every form of the secret on the
    /// wire (so the proxy can take each out of what comes back)
    pub fn wire(&self) -> (String, Vec<String>) {
        match self {
            Self::Token(token) => (format!("Bearer {token}"), vec![token.clone()]),
            Self::Basic { user, password } => {
                let pair = format!("{user}:{password}");
                let encoded = STANDARD.encode(&pair);
                (
                    format!("Basic {encoded}"),
                    vec![password.clone(), encoded, pair],
                )
            }
        }
    }

    /// Whether the secret is a real value
    fn is_blank(&self) -> bool {
        match self {
            Self::Token(token) => token.trim().is_empty(),
            Self::Basic { password, .. } => password.is_empty(),
        }
    }
}

/// A credential for one registry, and the file it came from
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostCredential {
    pub secret: HostSecret,
    /// Where it was read, like `~/.npmrc`: for the egress log, never the value
    pub source: String,
    /// npm's `always-auth`. The proxy sends the credential on every request
    /// to the registry, so this only records what the file said.
    pub always_auth: bool,
}

/// A value and the file it was read from
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sourced {
    pub value: String,
    pub source: String,
}

impl Sourced {
    fn new(value: impl Into<String>, source: &str) -> Self {
        Self {
            value: value.into(),
            source: source.to_string(),
        }
    }
}

/// One registry found on this computer
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostUpstream {
    /// The registry URL, without any user info
    pub url: String,
    pub credential: Option<HostCredential>,
    /// Where the URL was read
    pub source: String,
}

/// Everything the host's npm and pip/uv config says. Built by the finder.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostRegistries {
    pub npm: Option<HostUpstream>,
    /// `@scope` to its registry (npm `@scope:registry`)
    pub npm_scopes: BTreeMap<String, HostUpstream>,
    pub pip: Option<HostUpstream>,
    /// The CA file npm (`cafile`), pip (`cert`) or uv (`SSL_CERT_FILE`)
    /// names, `~` expanded. Checked and used only with a registry
    /// ([`super::company_ca`]).
    pub ca_file: Option<Sourced>,
    /// Things found that Nandi doesn't use, in words for Settings. Never a
    /// secret.
    pub notes: Vec<String>,
}

impl HostRegistries {
    /// The registries in effect: Settings' override where set, else what
    /// this computer's own config says. A host upstream has an empty Lock
    /// box entry ([`RegistryUpstream::from_host`]).
    pub fn effective(&self, over: &PackageRegistries) -> PackageRegistries {
        let pick = |set: &Option<RegistryUpstream>, host: &Option<HostUpstream>| {
            set.clone().or_else(|| {
                host.as_ref()
                    .map(|found| RegistryUpstream::from_host(&found.url))
            })
        };
        PackageRegistries {
            docker: over.docker.clone(),
            pip: pick(&over.pip, &self.pip),
            npm: pick(&over.npm, &self.npm),
            ca_file: over
                .ca_file
                .clone()
                .or_else(|| self.ca_file.as_ref().map(|ca| ca.value.clone())),
        }
    }
}

/// A registry URL that is a company's: not empty, not a public default, not
/// Nandi's own virtual host
fn company_url(url: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return false;
    };
    let Some(host) = parsed.host_str().map(str::to_ascii_lowercase) else {
        return false;
    };
    matches!(parsed.scheme(), "http" | "https")
        && !PUBLIC_HOSTS.contains(&host.as_str())
        && !host.ends_with(VIRTUAL_SUFFIX)
}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

/// `${NAME}` in `value` replaced from `env` (an exact name, else any case).
/// `Err(name)` when one isn't set: the setting is then dropped, never
/// guessed.
pub fn expand_env(value: &str, env: &HashMap<String, String>) -> Result<String, String> {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find('}') else {
            out.push_str(&rest[start..]);
            return Ok(out);
        };
        let name = &after[..end];
        let found = env.get(name).or_else(|| {
            env.iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value)
        });
        match found {
            Some(found) => out.push_str(found),
            None => return Err(name.to_string()),
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// `text` with each `%XX` decoded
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

/// A URL with its user info taken out: the clean URL, and the login if it
/// had one (`https://user:pass@host/` or a token as the user name)
pub fn split_userinfo(url: &str) -> Option<(String, Option<HostSecret>)> {
    let mut parsed = reqwest::Url::parse(url.trim()).ok()?;
    let user = percent_decode(parsed.username());
    let password = parsed.password().map(percent_decode);
    let secret = match (user.is_empty(), password) {
        (true, None) => None,
        (false, Some(password)) => Some(HostSecret::Basic { user, password }),
        // `https://TOKEN@host/`: a token as the user name
        (false, None) => Some(HostSecret::Token(user)),
        (true, Some(_)) => None,
    };
    let _ = parsed.set_username("");
    let _ = parsed.set_password(None);
    parsed.set_query(None);
    parsed.set_fragment(None);
    Some((parsed.to_string(), secret.filter(|s| !s.is_blank())))
}

/// Strips matching quotes around `value`
fn unquote(value: &str) -> &str {
    let value = value.trim();
    for quote in ['"', '\''] {
        if let Some(inner) = value
            .strip_prefix(quote)
            .and_then(|rest| rest.strip_suffix(quote))
        {
            return inner;
        }
    }
    value
}

/// An unquoted value without a trailing ` # comment` or ` ; comment`
fn without_comment(value: &str) -> &str {
    let value = value.trim();
    if value.starts_with(['"', '\'']) {
        return value;
    }
    let cut = [" #", " ;", "\t#", "\t;"]
        .iter()
        .filter_map(|marker| value.find(marker))
        .min();
    match cut {
        Some(at) => value[..at].trim_end(),
        None => value,
    }
}

// ---------------------------------------------------------------------------
// npm
// ---------------------------------------------------------------------------

/// What an `.npmrc` (or the environment) says about registries
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NpmHostConfig {
    pub registry: Option<Sourced>,
    /// `@scope` to its registry
    pub scopes: BTreeMap<String, Sourced>,
    /// `//host/path/` (npm's "nerf dart") to its credential
    pub credentials: BTreeMap<String, HostCredential>,
    pub cafile: Option<Sourced>,
    pub warnings: Vec<String>,
}

/// The parts of one nerf dart's credential, put together at the end
#[derive(Default)]
struct Partial {
    token: Option<String>,
    auth: Option<String>,
    username: Option<String>,
    password: Option<String>,
    always_auth: bool,
}

/// Parses an `.npmrc` read from `source` (a label like `~/.npmrc`).
/// `${VAR}` expands from `env` only; a value that names an unset variable
/// is dropped, with a warning that names the variable.
pub fn parse_npmrc(text: &str, source: &str, env: &HashMap<String, String>) -> NpmHostConfig {
    let mut config = NpmHostConfig::default();
    let mut partials: BTreeMap<String, Partial> = BTreeMap::new();
    let mut url_logins: Vec<(String, HostCredential)> = Vec::new();
    let mut global_always_auth = false;

    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with([';', '#', '[']) {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        // npm expands `${VAR}` in keys too (`//${HOST}/npm/:_authToken`)
        let key = match expand_env(key.trim(), env) {
            Ok(key) => key,
            Err(name) => {
                config.warnings.push(format!(
                    "{source}: a setting uses ${{{name}}}, which isn't set for Nandi"
                ));
                continue;
            }
        };
        let key = key.as_str();
        let value = unquote(without_comment(value));
        let value = match expand_env(value, env) {
            Ok(value) => value,
            Err(name) => {
                config.warnings.push(format!(
                    "{source}: '{key}' uses ${{{name}}}, which isn't set for Nandi"
                ));
                continue;
            }
        };
        if let Some(dart_end) = key.starts_with("//").then(|| key.rfind(':')).flatten() {
            let (dart, field) = (&key[..dart_end], &key[dart_end + 1..]);
            let partial = partials.entry(nerf(dart)).or_default();
            match field {
                "_authToken" => partial.token = Some(value),
                "_auth" => partial.auth = Some(value),
                "username" => partial.username = Some(value),
                "_password" => partial.password = Some(value),
                "always-auth" => partial.always_auth = value.eq_ignore_ascii_case("true"),
                _ => {}
            }
            continue;
        }
        if let Some(scope) = key.strip_suffix(":registry").filter(|s| s.starts_with('@')) {
            if let Some(url) = npm_registry_url(&value, source, &mut url_logins) {
                config
                    .scopes
                    .insert(scope.to_string(), Sourced::new(url, source));
            }
            continue;
        }
        match key {
            "registry" => {
                if let Some(url) = npm_registry_url(&value, source, &mut url_logins) {
                    config.registry = Some(Sourced::new(url, source));
                }
            }
            "cafile" => config.cafile = Some(Sourced::new(value, source)),
            "always-auth" => global_always_auth = value.eq_ignore_ascii_case("true"),
            "strict-ssl" if value.eq_ignore_ascii_case("false") => config.warnings.push(format!(
                "{source}: strict-ssl=false is ignored: Nandi always checks the registry's certificate"
            )),
            "_authToken" | "_auth" | "_password" => config.warnings.push(format!(
                "{source}: '{key}' without a registry isn't used: npm needs it as //host/path/:{key}"
            )),
            _ => {}
        }
    }

    for (dart, partial) in partials {
        let secret = if let Some(token) = partial.token {
            Some(HostSecret::Token(token))
        } else if let Some(auth) = partial.auth {
            decode_basic(&auth).map(|(user, password)| HostSecret::Basic { user, password })
        } else if let (Some(user), Some(password)) = (partial.username, partial.password) {
            // npm keeps `_password` base64-encoded
            STANDARD
                .decode(password.trim())
                .ok()
                .and_then(|bytes| String::from_utf8(bytes).ok())
                .map(|password| HostSecret::Basic { user, password })
        } else {
            None
        };
        if let Some(secret) = secret.filter(|s| !s.is_blank()) {
            config.credentials.insert(
                dart,
                HostCredential {
                    secret,
                    source: source.to_string(),
                    always_auth: partial.always_auth || global_always_auth,
                },
            );
        }
    }
    // A login in the URL itself, where no `//host/:_authToken` names one
    for (dart, credential) in url_logins {
        config.credentials.entry(dart).or_insert(credential);
    }
    config
}

/// A company registry URL from an npm setting, with any user info taken
/// out: a `https://user:pass@host/` login goes to `logins` (by nerf dart),
/// never into the URL Settings shows or the proxy logs
fn npm_registry_url(
    value: &str,
    source: &str,
    logins: &mut Vec<(String, HostCredential)>,
) -> Option<String> {
    let (clean, secret) = split_userinfo(value)?;
    if !company_url(&clean) {
        return None;
    }
    if let (Some(secret), Some(dart)) = (secret, nerf_of_url(&clean)) {
        logins.push((
            dart,
            HostCredential {
                secret,
                source: source.to_string(),
                always_auth: false,
            },
        ));
    }
    Some(clean)
}

/// `user:pass` out of a base64 `_auth`
fn decode_basic(encoded: &str) -> Option<(String, String)> {
    let bytes = STANDARD.decode(encoded.trim()).ok()?;
    let text = String::from_utf8(bytes).ok()?;
    let (user, password) = text.split_once(':')?;
    Some((user.to_string(), password.to_string()))
}

/// A nerf dart as keys are kept: `//host[:port]/path/`
fn nerf(dart: &str) -> String {
    let dart = dart.trim();
    if dart.ends_with('/') {
        dart.to_string()
    } else {
        format!("{dart}/")
    }
}

/// `//host[:port]/path/` for a registry URL
fn nerf_of_url(url: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(url).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    let port = parsed.port().map(|p| format!(":{p}")).unwrap_or_default();
    Some(nerf(&format!("//{host}{port}{}", parsed.path())))
}

impl NpmHostConfig {
    /// The registry from the process environment (`NPM_CONFIG_REGISTRY`, any
    /// case), which wins over any file. A cafile too.
    pub fn from_env(env: &HashMap<String, String>) -> Self {
        let find = |name: &str| {
            env.iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.trim().to_string())
                .filter(|value| !value.is_empty())
        };
        let source = "the NPM_CONFIG_REGISTRY variable";
        let mut logins = Vec::new();
        let mut config = Self {
            registry: find("NPM_CONFIG_REGISTRY")
                .and_then(|url| npm_registry_url(&url, source, &mut logins))
                .map(|url| Sourced::new(url, source)),
            cafile: find("NPM_CONFIG_CAFILE").map(|file| Sourced::new(file, source)),
            ..Self::default()
        };
        config.credentials.extend(logins);
        config
    }

    /// This config over `lower`: what `self` sets wins, the rest falls
    /// through (scopes and credentials are united, `self` first)
    pub fn over(mut self, lower: Self) -> Self {
        self.registry = self.registry.or(lower.registry);
        self.cafile = self.cafile.or(lower.cafile);
        for (scope, found) in lower.scopes {
            self.scopes.entry(scope).or_insert(found);
        }
        for (dart, credential) in lower.credentials {
            self.credentials.entry(dart).or_insert(credential);
        }
        self.warnings.extend(lower.warnings);
        self
    }

    /// The credential for a registry URL: its nerf dart, else each folder
    /// above it, down to the host (what npm does)
    pub fn credential_for(&self, url: &str) -> Option<&HostCredential> {
        let mut dart = nerf_of_url(url)?;
        loop {
            if let Some(found) = self.credentials.get(&dart) {
                return Some(found);
            }
            let trimmed = dart.trim_end_matches('/');
            let slash = trimmed.rfind('/')?;
            // Stop at `//host`
            if slash < 2 {
                return None;
            }
            dart = format!("{}/", &trimmed[..slash]);
        }
    }

    fn upstream(&self, found: &Sourced) -> HostUpstream {
        HostUpstream {
            url: found.value.clone(),
            credential: self.credential_for(&found.value).cloned(),
            source: found.source.clone(),
        }
    }

    /// The default registry and each scope's, with their credentials
    pub fn upstreams(&self) -> (Option<HostUpstream>, BTreeMap<String, HostUpstream>) {
        (
            self.registry.as_ref().map(|found| self.upstream(found)),
            self.scopes
                .iter()
                .map(|(scope, found)| (scope.clone(), self.upstream(found)))
                .collect(),
        )
    }
}

// ---------------------------------------------------------------------------
// pip
// ---------------------------------------------------------------------------

/// What a `pip.conf` / `pip.ini` (or the environment) says
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PipHostConfig {
    pub index_url: Option<HostUpstream>,
    /// `extra-index-url`: found, not used yet (Settings says so)
    pub extra_index_urls: Vec<String>,
    pub cert: Option<Sourced>,
    pub warnings: Vec<String>,
}

/// Parses a pip config read from `source`: `[global]`, then `[install]` over
/// it. A login in the URL (`https://user:pass@host/simple`) becomes the
/// credential and is taken out of the URL.
pub fn parse_pip_conf(text: &str, source: &str) -> PipHostConfig {
    let mut global: BTreeMap<String, String> = BTreeMap::new();
    let mut install: BTreeMap<String, String> = BTreeMap::new();
    let mut section = String::new();
    let mut last: Option<String> = None;

    for raw in text.trim_start_matches('\u{feff}').lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with(['#', ';']) {
            continue;
        }
        if let Some(name) = trimmed.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
            section = name.trim().to_ascii_lowercase();
            last = None;
            continue;
        }
        let target = match section.as_str() {
            "global" => &mut global,
            "install" => &mut install,
            _ => continue,
        };
        // An indented line continues the previous value
        if raw.starts_with([' ', '\t']) {
            if let Some(key) = &last {
                if let Some(value) = target.get_mut(key) {
                    value.push('\n');
                    value.push_str(trimmed);
                }
            }
            continue;
        }
        let Some(split) = trimmed.find(['=', ':']) else {
            continue;
        };
        let key = trimmed[..split]
            .trim()
            .to_ascii_lowercase()
            .replace('_', "-");
        let value = unquote(trimmed[split + 1..].trim()).to_string();
        target.insert(key.clone(), value);
        last = Some(key);
    }

    let get = |key: &str| install.get(key).or_else(|| global.get(key)).cloned();
    let mut config = PipHostConfig::default();
    if let Some(url) = get("index-url").filter(|u| !u.trim().is_empty()) {
        config.index_url = pip_upstream(&url, source, &mut config.warnings);
    }
    config.extra_index_urls = get("extra-index-url")
        .map(|v| v.split_whitespace().map(str::to_string).collect())
        .unwrap_or_default();
    config.cert = get("cert")
        .filter(|c| !c.is_empty())
        .map(|cert| Sourced::new(cert, source));
    if get("trusted-host").is_some() {
        config.warnings.push(format!(
            "{source}: trusted-host is ignored: Nandi always checks the registry's certificate"
        ));
    }
    config
}

/// A pip index URL as an upstream, with its login split out
fn pip_upstream(url: &str, source: &str, warnings: &mut Vec<String>) -> Option<HostUpstream> {
    let (clean, secret) = split_userinfo(url)?;
    if !company_url(&clean) {
        return None;
    }
    if secret.is_some() {
        warnings.push(format!(
            "{source}: the index URL holds a login: Nandi's proxy uses it, containers never see it"
        ));
    }
    Some(HostUpstream {
        url: clean,
        credential: secret.map(|secret| HostCredential {
            secret,
            source: source.to_string(),
            always_auth: false,
        }),
        source: source.to_string(),
    })
}

impl PipHostConfig {
    /// The environment (`PIP_INDEX_URL`, `PIP_EXTRA_INDEX_URL`, `PIP_CERT`),
    /// which wins over any file
    pub fn from_env(env: &HashMap<String, String>) -> Self {
        let find = |name: &str| {
            env.iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.trim().to_string())
                .filter(|value| !value.is_empty())
        };
        let mut config = Self::default();
        let source = "the PIP_INDEX_URL variable";
        if let Some(url) = find("PIP_INDEX_URL") {
            config.index_url = pip_upstream(&url, source, &mut config.warnings);
        }
        config.extra_index_urls = find("PIP_EXTRA_INDEX_URL")
            .map(|v| v.split_whitespace().map(str::to_string).collect())
            .unwrap_or_default();
        config.cert = find("PIP_CERT").map(|cert| Sourced::new(cert, source));
        config
    }

    /// This config over `lower`
    pub fn over(mut self, lower: Self) -> Self {
        self.index_url = self.index_url.or(lower.index_url);
        if self.extra_index_urls.is_empty() {
            self.extra_index_urls = lower.extra_index_urls;
        }
        self.cert = self.cert.or(lower.cert);
        self.warnings.extend(lower.warnings);
        self
    }
}

// ---------------------------------------------------------------------------
// uv
// ---------------------------------------------------------------------------

/// The default index in a `uv.toml`: `[[index]]` with `default = true`, else
/// `index-url`, else `[pip] index-url`
pub fn parse_uv_toml(text: &str, source: &str) -> Option<HostUpstream> {
    let value: toml::Value = toml::from_str(text).ok()?;
    let from_array = value.get("index").and_then(|v| v.as_array()).and_then(|a| {
        a.iter()
            .find(|i| i.get("default").and_then(|d| d.as_bool()) == Some(true))
            .and_then(|i| i.get("url"))
            .and_then(|u| u.as_str())
    });
    let url = from_array
        .or_else(|| value.get("index-url").and_then(|u| u.as_str()))
        .or_else(|| {
            value
                .get("pip")
                .and_then(|p| p.get("index-url"))
                .and_then(|u| u.as_str())
        })?;
    pip_upstream(url, source, &mut Vec::new())
}

// ---------------------------------------------------------------------------
// netrc
// ---------------------------------------------------------------------------

/// A user name and password
type Login = (String, String);

/// A login for `host` from a `.netrc`: the `machine` entry for it, else
/// `default`
pub fn netrc_login(text: &str, host: &str, source: &str) -> Option<HostCredential> {
    let mut tokens = text.split_whitespace();
    let (mut exact, mut default): (Option<Login>, Option<Login>) = (None, None);
    // `None`: before any machine; `Some(None)`: a default; `Some(Some(m))`
    let mut current: Option<Option<String>> = None;
    let (mut login, mut password) = (None::<String>, None::<String>);
    let mut finish = |current: &Option<Option<String>>,
                      login: &mut Option<String>,
                      password: &mut Option<String>| {
        if let (Some(entry), Some(user), Some(pass)) = (current, login.take(), password.take()) {
            match entry {
                Some(machine) if machine.eq_ignore_ascii_case(host) && exact.is_none() => {
                    exact = Some((user, pass))
                }
                None if default.is_none() => default = Some((user, pass)),
                _ => {}
            }
        }
        *login = None;
        *password = None;
    };
    while let Some(token) = tokens.next() {
        match token {
            "machine" => {
                finish(&current, &mut login, &mut password);
                current = Some(tokens.next().map(str::to_string));
            }
            "default" => {
                finish(&current, &mut login, &mut password);
                current = Some(None);
            }
            "login" => login = tokens.next().map(str::to_string),
            "password" => password = tokens.next().map(str::to_string),
            _ => {}
        }
    }
    finish(&current, &mut login, &mut password);
    let (user, password) = exact.or(default)?;
    Some(HostCredential {
        secret: HostSecret::Basic { user, password },
        source: source.to_string(),
        always_auth: false,
    })
}

#[cfg(test)]
#[path = "host_registries_tests.rs"]
mod tests;
