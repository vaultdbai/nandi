//! A key in the Lock box, as its rules say it may be used. Pure: no I/O.
//!
//! The rule: **an agent can use a key, but never sees it, and a key works
//! only at the place it belongs to.** The value lives in the OS keychain
//! (`services::lock_box`); this module holds what decides a release:
//!
//! | Rule        | What it allows                                                        |
//! | ----------- | --------------------------------------------------------------------- |
//! | Bound sites | `https` to a host it names, or `*.example.com` (it and its subdomains) |
//! | Agents      | Only the agents the person picked                                     |
//! | Lock level  | Open, Ask each time (the default) or Locked (an OS unlock for a time) |
//! | Header      | The one request header the proxy puts it in (`authorization`, ...)    |
//!
//! A key with no bound site is never released. A destination is compared
//! as the URL parser leaves it (lowercase, punycode for an international
//! name), so a lookalike never matches by accident: no suffix, prefix or
//! "contains" match (a `*.` rule covers whole labels only), no trailing dot,
//! no IP, no credentials in the URL. Any port is fine; bound sites carry none.

use serde::{Deserialize, Serialize};
use specta::Type;

use super::site_pattern;

/// Longest key name, in characters
pub const MAX_NAME_CHARS: usize = 64;
/// Most sites one key may be bound to
pub const MAX_HOSTS: usize = 20;
/// The unlock time a Locked key gets unless the person picks another
pub const DEFAULT_UNLOCK_MINUTES: u32 = 15;
/// Longest unlock: a working day
pub const MAX_UNLOCK_MINUTES: u32 = 8 * 60;
/// The built-in allowed-agent value for the egress proxy's package
/// registries (`egress::registry_proxy`): an entry that lists it may be
/// added to pip and npm requests to its own sites. No agent has this ID.
pub const REGISTRIES_AGENT: &str = "nandi:registries";
/// Longest text before the key in its header (`Bearer `)
const MAX_PREFIX_CHARS: usize = 32;

/// Headers the proxy owns, or that would change where or how a request
/// goes: a key never goes in one of them
const RESERVED_HEADERS: &[&str] = &[
    "connection",
    "content-length",
    "content-type",
    "host",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "forwarded",
    "x-forwarded-for",
    "x-forwarded-host",
];

/// The shortest password a login may have to be used for HTTP basic: a
/// shorter one would mangle every reply the proxy hides it in
pub const MIN_BASIC_PASSWORD_CHARS: usize = 8;

/// Why a basic login's password is refused
pub fn basic_password_problem() -> String {
    format!("A password used for HTTP basic is at least {MIN_BASIC_PASSWORD_CHARS} characters")
}

/// What an entry is, for the person reading the list
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum EntryKind {
    Login,
    ApiKey,
    Token,
    SshKey,
    Note,
}

impl EntryKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Login => "login",
            Self::ApiKey => "apiKey",
            Self::Token => "token",
            Self::SshKey => "sshKey",
            Self::Note => "note",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "login" => Some(Self::Login),
            "apiKey" => Some(Self::ApiKey),
            "token" => Some(Self::Token),
            "sshKey" => Some(Self::SshKey),
            "note" => Some(Self::Note),
            _ => None,
        }
    }
}

/// How the egress proxy puts an entry on a request
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum KeyAuth {
    /// The value goes in the rule's header (the default)
    #[default]
    Header,
    /// A Login's username and password as HTTP basic, in `Authorization`
    Basic,
}

impl KeyAuth {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Header => "header",
            Self::Basic => "basic",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "header" => Some(Self::Header),
            "basic" => Some(Self::Basic),
            _ => None,
        }
    }
}

/// How a key is released on its sites
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum LockLevel {
    /// Released on its sites to its agents, without asking
    Open,
    /// An approval card for each release (the default)
    #[default]
    Ask,
    /// Released only after the OS's own unlock, for a chosen time
    Locked,
}

impl LockLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Ask => "ask",
            Self::Locked => "locked",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "open" => Some(Self::Open),
            "ask" => Some(Self::Ask),
            "locked" => Some(Self::Locked),
            _ => None,
        }
    }

    /// For the record and the logs
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Ask => "ask each time",
            Self::Locked => "locked",
        }
    }
}

/// The request header a key goes in: `name: <prefix><key>`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct KeyHeader {
    /// Lowercase, e.g. `authorization` or `x-api-key`
    pub name: String,
    /// Text before the key, e.g. `Bearer ` (may be empty)
    #[serde(default)]
    pub prefix: String,
}

impl KeyHeader {
    /// Checks and normalizes the header a person chose
    pub fn validated(self) -> Result<Self, String> {
        let name = self.name.trim().to_ascii_lowercase();
        if name.is_empty()
            || name.len() > 64
            || !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(format!(
                "'{name}' isn't a header name: use letters, digits and dashes"
            ));
        }
        if RESERVED_HEADERS.contains(&name.as_str()) {
            return Err(format!("A key can't go in the {name} header"));
        }
        let prefix = self.prefix;
        if prefix.chars().count() > MAX_PREFIX_CHARS
            || !prefix.chars().all(|c| c == ' ' || c.is_ascii_graphic())
        {
            return Err(format!(
                "The text before the key is up to {MAX_PREFIX_CHARS} plain characters, on one line"
            ));
        }
        Ok(Self { name, prefix })
    }
}

/// What a person set for one key. Never its value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct KeyRules {
    pub kind: EntryKind,
    /// The sites it may go to: `api.github.com`, `*.example.com`
    pub hosts: Vec<String>,
    /// The agents that may use it, by ID
    pub agents: Vec<String>,
    #[serde(default)]
    pub lock: LockLevel,
    /// How long an OS unlock lasts, for a Locked key
    #[serde(default = "default_unlock_minutes")]
    pub unlock_minutes: u32,
    /// Where the egress proxy puts it; `None`: the proxy never adds it
    #[serde(default)]
    pub header: Option<KeyHeader>,
    /// How it goes on a request: in its header, or (a Login only) as HTTP basic
    #[serde(default)]
    pub auth: KeyAuth,
}

fn default_unlock_minutes() -> u32 {
    DEFAULT_UNLOCK_MINUTES
}

impl KeyRules {
    /// The rules of an entry no agent uses (a login, an SSH key, a note):
    /// no sites, agents or header, and an approval for any use
    pub fn plain(kind: EntryKind) -> Self {
        Self {
            kind,
            hosts: Vec::new(),
            agents: Vec::new(),
            lock: LockLevel::Ask,
            unlock_minutes: DEFAULT_UNLOCK_MINUTES,
            header: None,
            auth: KeyAuth::Header,
        }
    }

    /// The rules as kept: hosts normalized and deduplicated, agents
    /// trimmed, the unlock time in range, the header checked
    pub fn validated(self) -> Result<Self, String> {
        let mut hosts: Vec<String> = Vec::new();
        for host in &self.hosts {
            let host = normalize_bound_host(host)?;
            if !hosts.contains(&host) {
                hosts.push(host);
            }
        }
        if hosts.len() > MAX_HOSTS {
            return Err(format!("A key may be bound to at most {MAX_HOSTS} sites"));
        }
        let mut agents: Vec<String> = Vec::new();
        for agent in &self.agents {
            let agent = agent.trim().to_string();
            if agent.is_empty() || agent.len() > 128 {
                return Err("An agent's ID can't be empty".to_string());
            }
            if !agents.contains(&agent) {
                agents.push(agent);
            }
        }
        if !(1..=MAX_UNLOCK_MINUTES).contains(&self.unlock_minutes) {
            return Err(format!(
                "An unlock lasts from 1 to {MAX_UNLOCK_MINUTES} minutes"
            ));
        }
        let header = match self.auth {
            KeyAuth::Header => self.header.map(KeyHeader::validated).transpose()?,
            // HTTP basic is a login's own username and password, always in
            // `Authorization`, bound to the one https site the login is for
            KeyAuth::Basic => {
                if self.kind != EntryKind::Login {
                    return Err("HTTP basic is only for a login".to_string());
                }
                if hosts.len() != 1 {
                    return Err(
                        "HTTP basic needs the one https site of the login: type its address"
                            .to_string(),
                    );
                }
                None
            }
        };
        Ok(Self {
            hosts,
            agents,
            header,
            ..self
        })
    }

    pub fn allows_agent(&self, agent: &str) -> bool {
        self.agents.iter().any(|a| a == agent)
    }

    /// The bound host that covers `host`, if one does
    pub fn bound_host_for(&self, host: &str) -> Option<&str> {
        self.hosts
            .iter()
            .find(|bound| host_matches(bound, host))
            .map(String::as_str)
    }
}

/// An entry's name: lowercase letters, digits, `.`, `_` and `-`, starting
/// with a letter or digit. It is the handle an agent passes as
/// `key:"<name>"`. It never names a keychain entry (an entry's ID does), so
/// no name can clash with another entry's value.
pub fn validate_name(name: &str) -> Result<String, String> {
    let name = name.trim().to_ascii_lowercase();
    let mut chars = name.chars();
    let starts_well = chars.next().is_some_and(|c| c.is_ascii_alphanumeric());
    if !starts_well
        || name.chars().count() > MAX_NAME_CHARS
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err(format!(
            "A key's name is 1 to {MAX_NAME_CHARS} lowercase letters, digits, dots, dashes or underscores"
        ));
    }
    Ok(name)
}

/// One DNS label: letters, digits and inner dashes, up to 63 characters
fn is_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 63
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// A public name of two or more labels whose last label isn't all digits
fn is_domain(host: &str) -> bool {
    let labels: Vec<&str> = host.split('.').collect();
    labels.len() >= 2
        && labels.iter().all(|l| is_label(l))
        && !labels
            .last()
            .is_some_and(|tld| tld.chars().all(|c| c.is_ascii_digit()))
}

/// Whether `name` (lowercase ASCII) is itself a public suffix in the
/// Public Suffix List, ICANN or private section (`co.uk`, `github.io`):
/// names under it belong to unrelated owners
pub fn is_public_suffix(name: &str) -> bool {
    psl::suffix(name.as_bytes()).is_some_and(|suffix| suffix.as_bytes() == name.as_bytes())
}

/// A site a key may be bound to, as kept: lowercase ASCII (an
/// international name in punycode, as a URL carries it), no scheme, port,
/// path or trailing dot. A pasted address is reduced to its host.
/// `*.example.com` covers `example.com` itself and every name under it
/// (`site_pattern`); nothing broader is accepted.
pub fn normalize_bound_host(raw: &str) -> Result<String, String> {
    let text = site_pattern::without_port(site_pattern::host_and_port(raw));
    let refuse = || {
        format!(
            "'{text}' isn't a site a key can be bound to: write a name like api.github.com, or *.example.com for the name and every name under it"
        )
    };
    if text.is_empty()
        || text.ends_with('.')
        || text.contains(|c: char| c.is_whitespace() || matches!(c, ':' | '/' | '@' | '?' | '#'))
    {
        return Err(refuse());
    }
    let (wildcard, name) = match text.strip_prefix("*.") {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    if name.contains('*') {
        return Err(refuse());
    }
    let ascii = idna::domain_to_ascii(name).map_err(|_| refuse())?;
    if !is_domain(&ascii) {
        return Err(refuse());
    }
    // Two labels at least, so `*.com` (a whole top-level domain) is refused;
    // and never every site under a public suffix (`*.co.uk`, `*.github.io`)
    if wildcard && is_public_suffix(&ascii) {
        return Err(format!(
            "'{text}' would cover every site under {ascii}, which anyone can register under: bind the key to one site's name instead"
        ));
    }
    Ok(if wildcard {
        format!("*.{ascii}")
    } else {
        ascii
    })
}

/// Whether the bound host `bound` (as [`normalize_bound_host`] keeps it)
/// covers the destination `host` (as the URL parser leaves it): the shared
/// site pattern ([`site_pattern::covers`]), and only ever a name, never an IP
/// address.
pub fn host_matches(bound: &str, host: &str) -> bool {
    is_domain(host) && site_pattern::covers(bound, host)
}

/// Why a key isn't released to a destination
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Destination {
    /// The host the key goes to, and the bound host that covers it
    Bound { host: String, bound: String },
    /// Not `https`, carries a user name, or isn't a name
    NotHttps,
    /// No bound host covers it (a key with none covers nothing)
    NotBound(String),
}

/// Where a request to `url` stands against `rules`: only `https`, on any
/// port, without credentials in the URL, to a name one bound host covers
pub fn destination(rules: &KeyRules, url: &reqwest::Url) -> Destination {
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return Destination::NotHttps;
    }
    // `None` for an IP address
    let Some(host) = url.domain() else {
        return Destination::NotHttps;
    };
    match rules.bound_host_for(host) {
        Some(bound) => Destination::Bound {
            host: host.to_string(),
            bound: bound.to_string(),
        },
        None => Destination::NotBound(host.to_string()),
    }
}

/// Whether a page at `url` is the saved password's `site` (a host or a
/// `*.` pattern, as [`normalize_bound_host`] keeps it): `https` on any
/// port, no user info, and a name the site covers. The rule a key's release
/// follows: a password fills only on its own site.
pub fn page_is_site(site: &str, url: &reqwest::Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.domain().is_some_and(|host| host_matches(site, host))
}

/// Which of `logins` (name, the bound host that covers the site) a request
/// uses: the most specific bound host, the exact name over any `*.`, a
/// longer `*.` over a shorter one. `None` without any; an error names the
/// ones that tie, so the person keeps one.
pub fn most_specific_login(
    host: &str,
    logins: &[(String, String)],
) -> Result<Option<String>, String> {
    // (exact, length): the higher, the more specific
    let rank = |bound: &str| (!bound.starts_with("*."), bound.len());
    let Some(best) = logins.iter().map(|(_, bound)| rank(bound)).max() else {
        return Ok(None);
    };
    let tied: Vec<&str> = logins
        .iter()
        .filter(|(_, bound)| rank(bound) == best)
        .map(|(name, _)| name.as_str())
        .collect();
    match tied.as_slice() {
        [one] => Ok(Some(one.to_string())),
        _ => Err(format!(
            "Several saved logins in the Lock box cover {host}: {}. Keep one for this site, or bind one to the exact name",
            tied.join(", ")
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_most_specific_saved_login_wins() {
        let login = |name: &str, bound: &str| (name.to_string(), bound.to_string());
        let host = "wiki.corp.example";
        assert_eq!(most_specific_login(host, &[]), Ok(None));
        let exact_and_wild = [
            login("corp", "*.corp.example"),
            login("wiki", "wiki.corp.example"),
        ];
        assert_eq!(
            most_specific_login(host, &exact_and_wild),
            Ok(Some("wiki".into()))
        );
        let nested = [login("all", "*.example"), login("corp", "*.corp.example")];
        assert_eq!(most_specific_login(host, &nested), Ok(Some("corp".into())));
        let tie = [login("a", "*.corp.example"), login("b", "*.corp.example")];
        let error = most_specific_login(host, &tie).unwrap_err();
        assert!(error.contains("a, b"), "{error}");
    }

    fn rules(hosts: &[&str]) -> KeyRules {
        KeyRules {
            kind: EntryKind::ApiKey,
            hosts: hosts.iter().map(|h| h.to_string()).collect(),
            agents: vec!["writer".into()],
            lock: LockLevel::Open,
            unlock_minutes: DEFAULT_UNLOCK_MINUTES,
            header: Some(KeyHeader {
                name: "Authorization".into(),
                prefix: "Bearer ".into(),
            }),
            auth: KeyAuth::Header,
        }
        .validated()
        .unwrap()
    }

    #[test]
    fn rules_default_to_header_auth_and_basic_is_for_a_login_on_one_site() {
        let json = r#"{"kind":"token","hosts":[],"agents":[]}"#;
        let parsed: KeyRules = serde_json::from_str(json).unwrap();
        assert_eq!(parsed.auth, KeyAuth::Header);
        // A key goes in a header: basic is refused for it
        let basic_key = KeyRules {
            auth: KeyAuth::Basic,
            ..rules(&["api.github.com"])
        };
        assert!(basic_key.validated().is_err());
        let basic_login = |hosts: &[&str]| KeyRules {
            kind: EntryKind::Login,
            auth: KeyAuth::Basic,
            header: None,
            ..rules(hosts)
        };
        let kept = basic_login(&["API.github.com"]).validated().unwrap();
        assert_eq!(kept.hosts, ["api.github.com"]);
        assert!(kept.header.is_none());
        let refused: [&[&str]; 2] = [&[], &["a.example.com", "b.example.com"]];
        for bad in refused {
            assert!(basic_login(bad).validated().is_err(), "{bad:?}");
        }
        // A `*.` site is the one site of the login too
        let wildcard = basic_login(&["*.example.com"]).validated().unwrap();
        assert_eq!(wildcard.hosts, ["*.example.com"]);
    }

    /// A URL the parser refuses never reaches a key
    fn to(rules: &KeyRules, url: &str) -> Destination {
        reqwest::Url::parse(url)
            .map(|url| destination(rules, &url))
            .unwrap_or(Destination::NotHttps)
    }

    #[test]
    fn a_password_fills_only_on_its_own_site() {
        let page = |url: &str| reqwest::Url::parse(url).unwrap();
        assert!(page_is_site(
            "github.com",
            &page("https://github.com/login")
        ));
        assert!(page_is_site(
            "github.com",
            &page("https://GitHub.com:443/login")
        ));
        assert!(page_is_site(
            "xn--bcher-kva.de",
            &page("https://bücher.de/")
        ));
        // Any port is the same site
        assert!(page_is_site(
            "github.com",
            &page("https://github.com:8443/login")
        ));
        for wrong in [
            "http://github.com/login",
            "https://user@github.com/",
            "https://github.com.evil.com/",
            "https://evilgithub.com/",
            "https://www.github.com/",
            "https://gіthub.com/",
            "https://140.82.112.4/",
        ] {
            assert!(!page_is_site("github.com", &page(wrong)), "{wrong}");
        }
        // A `*.` site covers the name, and every name under it
        for ok in [
            "https://github.com/",
            "https://a.github.com/",
            "https://a.b.github.com:8443/",
        ] {
            assert!(page_is_site("*.github.com", &page(ok)), "{ok}");
        }
        for wrong in [
            "http://a.github.com/",
            "https://evilgithub.com/",
            "https://a.github.com.evil.com/",
            "https://u@a.github.com/",
            "https://140.82.112.4/",
        ] {
            assert!(!page_is_site("*.github.com", &page(wrong)), "{wrong}");
        }
    }

    #[test]
    fn names_are_checked_before_an_agent_can_use_them() {
        assert_eq!(validate_name(" GitHub-Token ").unwrap(), "github-token");
        for bad in ["", "-x", "a b", "a/b", "ä", &"a".repeat(65), "nandi:x"] {
            assert!(validate_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn bound_hosts_are_kept_exact_and_lowercase() {
        assert_eq!(
            normalize_bound_host("API.GitHub.com").unwrap(),
            "api.github.com"
        );
        assert_eq!(
            normalize_bound_host("*.Example.com").unwrap(),
            "*.example.com"
        );
        // An international name is kept as a URL carries it
        assert_eq!(
            normalize_bound_host("bücher.de").unwrap(),
            "xn--bcher-kva.de"
        );
        for bad in [
            "",
            "*",
            "*.com",
            "com",
            "api.github.com.",
            "user@api.github.com",
            "https://u:pw@/path",
            "**.example.com",
            "*.*.example.com",
            "api.github.com:",
            "a.*.example.com",
            "*example.com",
            "127.0.0.1",
            "10.0.0.1",
            "[::1]",
            "-bad.example.com",
            "exa mple.com",
        ] {
            assert!(normalize_bound_host(bad).is_err(), "{bad}");
        }
    }

    /// A pasted address is reduced to its host; the Lock box drops the port
    #[test]
    fn a_pasted_address_is_reduced_to_the_site() {
        for (pasted, kept) in [
            ("https://api.github.com", "api.github.com"),
            ("https://Foo.Google.com:8443/path?q=1#x", "foo.google.com"),
            ("api.github.com:443", "api.github.com"),
            ("api.github.com/path", "api.github.com"),
            ("https://user:pw@api.github.com/", "api.github.com"),
            ("https://*.google.com/search", "*.google.com"),
            ("*.google.com:8443", "*.google.com"),
        ] {
            assert_eq!(normalize_bound_host(pasted).unwrap(), kept, "{pasted}");
        }
        // The guard on public suffixes holds for a pasted address too
        assert!(normalize_bound_host("https://*.co.uk/").is_err());
    }

    #[test]
    fn a_wildcard_over_a_public_suffix_is_refused() {
        for bad in [
            "*.co.uk",
            "*.com.au",
            "*.github.io",
            "*.s3.amazonaws.com",
            "*.herokuapp.com",
        ] {
            let error = normalize_bound_host(bad).unwrap_err();
            assert!(error.contains("anyone can register"), "{bad}: {error}");
        }
        for ok in ["*.example.co.uk", "*.myorg.github.io", "*.example.com"] {
            assert!(normalize_bound_host(ok).is_ok(), "{ok}");
        }
        // Exact hosts stay as they are, even a registrable-looking one
        assert_eq!(
            normalize_bound_host("myorg.github.io").unwrap(),
            "myorg.github.io"
        );
        assert!(is_public_suffix("co.uk"));
        assert!(!is_public_suffix("example.co.uk"));
    }

    #[test]
    fn an_exact_host_matches_only_itself() {
        let rules = rules(&["api.github.com"]);
        assert!(matches!(
            to(&rules, "https://api.github.com/user"),
            Destination::Bound { .. }
        ));
        // Case is normalized by the URL parser before matching
        assert!(matches!(
            to(&rules, "https://API.GitHub.COM/user"),
            Destination::Bound { .. }
        ));
        // The default port written out is the same address
        assert!(matches!(
            to(&rules, "https://api.github.com:443/user"),
            Destination::Bound { .. }
        ));
        for lookalike in [
            "https://api.github.com.evil.com/",
            "https://api-github.com/",
            "https://evilapi.github.com/",
            "https://github.com/",
            "https://x.api.github.com/",
            "https://api.github.co/",
            "https://api.github.com./",
            "https://api.github.com%2eevil.com/",
            // Cyrillic "а" in "аpi": punycode, not api.github.com
            "https://аpi.github.com/",
            "https://xn--pi-7ld.github.com/",
        ] {
            assert!(
                !matches!(to(&rules, lookalike), Destination::Bound { .. }),
                "{lookalike}"
            );
        }
    }

    #[test]
    fn only_https_without_credentials_on_any_port() {
        let rules = rules(&["api.github.com"]);
        for ok in ["https://api.github.com:8443/", "https://api.github.com:80/"] {
            assert!(matches!(to(&rules, ok), Destination::Bound { .. }), "{ok}");
        }
        for url in [
            "http://api.github.com/",
            "http://api.github.com:8443/",
            "https://user:pw@api.github.com/",
            "https://user@api.github.com/",
            "https://140.82.112.6/",
            "https://[::1]/",
            "ftp://api.github.com/",
        ] {
            assert_eq!(to(&rules, url), Destination::NotHttps, "{url}");
        }
    }

    /// The package registries are https on 443 only in production: the Lock
    /// box's release (`release_with` asks `destination`) refuses an `http://`
    /// registry URL even for `nandi:registries` and its own bound host. The
    /// sandbox suite's fake registry is http because its `MarkKeys` stands in
    /// for this check.
    #[test]
    fn a_registry_entry_is_refused_an_http_registry() {
        let mut rules = rules(&["registry.example.com"]);
        rules.agents = vec![REGISTRIES_AGENT.into()];
        assert!(rules.allows_agent(REGISTRIES_AGENT));
        for url in [
            "http://registry.example.com/npm/",
            "http://registry.example.com:80/npm/",
            "http://registry.example.com:8443/npm/",
            "http://127.0.0.1:4873/npm/",
        ] {
            assert_eq!(to(&rules, url), Destination::NotHttps, "{url}");
        }
        assert!(matches!(
            to(&rules, "https://registry.example.com/npm/"),
            Destination::Bound { .. }
        ));
    }

    #[test]
    fn a_subdomain_rule_covers_whole_labels_only() {
        let rules = rules(&["*.example.com"]);
        for ok in [
            "https://example.com/",
            "https://a.example.com/",
            "https://a.b.c.example.com/",
            "https://a.example.com:8443/",
        ] {
            assert!(matches!(to(&rules, ok), Destination::Bound { .. }), "{ok}");
        }
        for bad in [
            "http://a.example.com/",
            "https://evilexample.com/",
            "https://140.82.112.4/",
            "https://a.example.com.evil.com/",
            "https://example.com.evil.com/",
            "https://a-example.com/",
        ] {
            assert!(
                !matches!(to(&rules, bad), Destination::Bound { .. }),
                "{bad}"
            );
        }
    }

    #[test]
    fn a_key_with_no_bound_host_goes_nowhere() {
        let rules = rules(&[]);
        assert_eq!(
            to(&rules, "https://api.github.com/"),
            Destination::NotBound("api.github.com".into())
        );
    }

    #[test]
    fn an_international_bound_name_matches_its_punycode_url() {
        let rules = rules(&["bücher.de"]);
        assert!(matches!(
            to(&rules, "https://bücher.de/"),
            Destination::Bound { .. }
        ));
        assert!(!matches!(
            to(&rules, "https://bucher.de/"),
            Destination::Bound { .. }
        ));
    }

    #[test]
    fn headers_that_steer_the_request_are_refused() {
        let header = |name: &str, prefix: &str| {
            KeyHeader {
                name: name.into(),
                prefix: prefix.into(),
            }
            .validated()
        };
        assert_eq!(header("X-Api-Key", "").unwrap().name, "x-api-key");
        assert_eq!(
            header("authorization", "Bearer ").unwrap().prefix,
            "Bearer "
        );
        for bad in [
            "host",
            "Proxy-Authorization",
            "content-length",
            "",
            "a b",
            "a:b",
        ] {
            assert!(header(bad, "").is_err(), "{bad}");
        }
        assert!(header("authorization", "Bearer\r\nX: y").is_err());
    }

    #[test]
    fn rules_are_normalized_and_bounded() {
        let mut raw = rules(&["API.github.com", "api.github.com"]);
        raw.agents = vec![" writer ".into(), "writer".into()];
        let kept = raw.validated().unwrap();
        assert_eq!(kept.hosts, ["api.github.com"]);
        assert_eq!(kept.agents, ["writer"]);
        for minutes in [0, MAX_UNLOCK_MINUTES + 1] {
            let mut bad = kept.clone();
            bad.unlock_minutes = minutes;
            assert!(bad.validated().is_err(), "{minutes}");
        }
        assert!(kept.allows_agent("writer"));
        assert!(!kept.allows_agent("Writer"));
    }
}
