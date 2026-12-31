//! The `web_search` connector: search the web and read pages, without an
//! API key, only on the sites the calling agent may reach (its agent.md
//! `network.allow`, narrowed by its policies).
//!
//! - `search` asks the search engine's own results page (Bing's RSS
//!   results by default, or DuckDuckGo's HTML page), limited to the
//!   agent's sites with `site:`, and drops any result outside them
//! - `read_page` fetches a page on one of those sites as plain text, by
//!   the egress proxy's rules: the name is resolved once, judged
//!   (`egress::address`: an exact site name reaches the private network
//!   address it resolves to, a wildcard doesn't, this computer only by its
//!   IP) and the request goes to those addresses only. Every redirect is
//!   judged the same way, hop by hop
//! - on https, a site with a saved HTTP basic login in the Lock box that
//!   the agent may use is read signed in ([`Login`]): released by the Lock
//!   box's own rules, sent on the first request only (never across a
//!   redirect), and hidden in what comes back as `/fetch` hides it
//!
//! The agent's sites arrive as its connector options' `allowed_sites`,
//! which Nandi sets on every call ([`ALLOWED_SITES`]); an agent's own
//! agent.md can't widen them.

use std::net::SocketAddr;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use futures_util::future::BoxFuture;
use regex::Regex;
use serde_json::{json, Value};

use super::{Connector, ToolCaller, ToolDef};
use crate::services::egress::address;
use crate::services::egress::capabilities::{Capabilities, HostRule, NetworkCapabilities};
use crate::services::lock_box::ReleasedKey;

/// The options key Nandi fills with the agent's allowed sites
pub const ALLOWED_SITES: &str = "allowed_sites";
const DEFAULT_COUNT: usize = 5;
const MAX_COUNT: usize = 20;
/// `site:` terms in one query; more sites search only the first ones
const MAX_SITE_TERMS: usize = 10;
/// Characters of a page `read_page` returns
const MAX_PAGE_CHARS: usize = 20_000;
const MAX_PAGE_BYTES: usize = 5 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;
const TIMEOUT: Duration = Duration::from_secs(20);
const USER_AGENT: &str = concat!(
    "Mozilla/5.0 (compatible; Nandi/",
    env!("CARGO_PKG_VERSION"),
    ")"
);

/// Which results page `search` reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    /// `https://www.bing.com/search?format=rss`
    Bing,
    /// `https://html.duckduckgo.com/html/`
    DuckDuckGo,
}

impl Engine {
    /// `config.engine`: `bing` (default) or `duckduckgo`
    pub fn parse(name: Option<&str>) -> Result<Self, String> {
        match name.map(|n| n.trim().to_ascii_lowercase()).as_deref() {
            None | Some("") | Some("bing") => Ok(Self::Bing),
            Some("duckduckgo") | Some("ddg") => Ok(Self::DuckDuckGo),
            Some(other) => Err(format!(
                "Unknown search engine '{other}': use bing or duckduckgo"
            )),
        }
    }

    fn endpoint(self) -> &'static str {
        match self {
            Self::Bing => "https://www.bing.com/search",
            Self::DuckDuckGo => "https://html.duckduckgo.com/html/",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Bing => "Bing",
            Self::DuckDuckGo => "DuckDuckGo",
        }
    }
}

pub struct WebSearchConnector {
    engine: Engine,
    endpoint: String,
    net: Network,
}

/// How `read_page` finds a host and reaches it. Tests answer names
/// themselves and send every checked request to their own https server.
#[derive(Clone, Default)]
struct Network {
    /// Names and the addresses they resolve to, instead of DNS
    #[cfg(test)]
    names: std::collections::HashMap<String, Vec<std::net::IpAddr>>,
    /// Where a request goes once its addresses passed the checks
    #[cfg(test)]
    dial: Option<SocketAddr>,
    /// The test server's certificate, trusted
    #[cfg(test)]
    root: Option<reqwest::Certificate>,
}

impl Network {
    async fn resolve(&self, host: &str, port: u16) -> Result<Vec<SocketAddr>, String> {
        #[cfg(test)]
        if let Some(ips) = self.names.get(host) {
            return Ok(ips.iter().map(|ip| SocketAddr::new(*ip, port)).collect());
        }
        address::resolve(host, port).await
    }

    /// A client for one request to `url`, pinned to `addrs` (checked) so
    /// the name is never resolved again; redirects come back unfollowed
    fn client_for(
        &self,
        url: &reqwest::Url,
        addrs: &[SocketAddr],
    ) -> Result<reqwest::Client, String> {
        #[cfg(test)]
        let dialed: Vec<SocketAddr> = self.dial.into_iter().collect();
        #[cfg(test)]
        let addrs: &[SocketAddr] = if dialed.is_empty() { addrs } else { &dialed };
        let mut builder = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .timeout(TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            // A proxy would resolve the name again, past the checks
            .no_proxy();
        if let Some(name) = url.domain() {
            builder = builder.resolve_to_addrs(name, addrs);
        }
        #[cfg(test)]
        if let Some(root) = &self.root {
            builder = builder.tls_certs_only([root.clone()]);
        }
        builder
            .build()
            .map_err(|e| format!("Could not set up the request: {e}"))
    }
}

/// What a page read does about the site's saved login
enum Login {
    /// No login for this site, or not over https
    None,
    /// Released by the Lock box for this request
    Use(ReleasedKey),
    /// One exists but wasn't used: why, for the agent
    NotUsed(String),
}

/// One search result.
#[derive(Debug, Clone, PartialEq)]
struct Hit {
    title: String,
    url: String,
    description: String,
}

fn search_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .timeout(TIMEOUT)
            .build()
            .expect("failed to build HTTP client")
    })
}

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid regex")
}

impl WebSearchConnector {
    /// `endpoint` overrides the engine's URL (tests).
    pub fn new(engine: Engine, endpoint: Option<String>) -> Self {
        Self {
            engine,
            endpoint: endpoint.unwrap_or_else(|| engine.endpoint().to_string()),
            net: Network::default(),
        }
    }

    pub fn tool_defs() -> Vec<ToolDef> {
        vec![
            ToolDef {
                name: "search".into(),
                description: "Search the web, on the sites this agent may reach. Returns titles, URLs, and snippets.".into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "query": {"type": "string"},
                        "count": {"type": "integer", "minimum": 1, "maximum": MAX_COUNT},
                    },
                    "required": ["query"],
                }),
                sensitive: false,
            },
            ToolDef {
                name: "read_page".into(),
                description: "Read a web page on a site this agent may reach, as plain text.".into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {"url": {"type": "string"}},
                    "required": ["url"],
                }),
                sensitive: false,
            },
        ]
    }

    async fn search(&self, args: &Value, sites: &Sites) -> Result<Value, String> {
        let query = string_arg(args, "query")?;
        let count = args
            .get("count")
            .and_then(Value::as_u64)
            .map_or(DEFAULT_COUNT, |c| c as usize)
            .clamp(1, MAX_COUNT);
        let query = sites.scoped_query(query)?;
        let name = self.engine.label();
        let url = match self.engine {
            Engine::Bing => reqwest::Url::parse_with_params(
                &self.endpoint,
                &[
                    ("q", query.as_str()),
                    ("format", "rss"),
                    ("count", &MAX_COUNT.to_string()),
                ],
            ),
            Engine::DuckDuckGo => {
                reqwest::Url::parse_with_params(&self.endpoint, &[("q", query.as_str())])
            }
        }
        .map_err(|e| format!("Invalid {name} address: {e}"))?;
        let response = search_client()
            .get(url)
            .send()
            .await
            .map_err(|e| format!("Could not reach {name}: {}", e.without_url()))?;
        let status = response.status();
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Err(format!("{name} is limiting searches; try again later"));
        }
        if !status.is_success() {
            return Err(format!("{name} search failed ({status})"));
        }
        let body = response
            .text()
            .await
            .map_err(|e| format!("Could not read {name}'s results: {e}"))?;
        let hits = match self.engine {
            Engine::Bing => parse_bing_rss(&body),
            Engine::DuckDuckGo => parse_duckduckgo(&body),
        };
        let results: Vec<Value> = hits
            .into_iter()
            .filter(|hit| sites.allows_url(&hit.url))
            .take(count)
            .map(|hit| json!({"title": hit.title, "url": hit.url, "description": hit.description}))
            .collect();
        Ok(json!({ "results": results }))
    }

    async fn read_page(
        &self,
        args: &Value,
        sites: &Sites,
        caller: Option<&ToolCaller>,
    ) -> Result<Value, String> {
        let asked = reqwest::Url::parse(string_arg(args, "url")?)
            .map_err(|_| "'url' must be a full web address (https://…)".to_string())?;
        let mut url = asked.clone();
        let mut login = Login::None;
        let mut hops = 0;
        let response = loop {
            let addrs = self
                .reachable(sites, &url)
                .await
                .map_err(|why| match hops {
                    0 => why,
                    _ => format!("{asked} redirected to {url}: {why}"),
                })?;
            let mut request = self.net.client_for(&url, &addrs)?.get(url.clone());
            if hops == 0 {
                // Only once the site and its addresses passed
                login = Self::login(caller, &url).await?;
                if let Login::Use(key) = &login {
                    let mut value = reqwest::header::HeaderValue::from_str(&key.header_value)
                        .map_err(|_| "The saved login can't go in a request header".to_string())?;
                    value.set_sensitive(true);
                    request = request.header(key.header.as_str(), value);
                }
            }
            let response = request
                .send()
                .await
                .map_err(|e| format!("Could not read {url}: {}", why(e)))?;
            if !response.status().is_redirection() {
                break response;
            }
            // Followed by hand: each hop is judged and pinned like the
            // first, and the login never goes along
            hops += 1;
            if hops > MAX_REDIRECTS {
                return Err(format!("{asked} redirected too many times"));
            }
            let next = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .and_then(|location| url.join(location).ok())
                .ok_or_else(|| format!("{url} redirected without a valid address"))?;
            url = next;
        };
        let status = response.status();
        if !status.is_success() {
            return Err(format!("{url} answered {status}"));
        }
        let is_html = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_none_or(|v| v.contains("html"));
        let bytes = response
            .bytes()
            .await
            .map_err(|e| format!("Could not read {url}: {}", e.without_url()))?;
        let raw = String::from_utf8_lossy(&bytes[..bytes.len().min(MAX_PAGE_BYTES)]);
        let (title, text) = if is_html {
            (page_title(&raw), html_text(&raw))
        } else {
            (String::new(), raw.trim().to_string())
        };
        // The login out of what the site sent back, before any cut
        let secrets = match &login {
            Login::Use(key) => crate::services::egress::wire_secrets(Some(key)),
            _ => Vec::new(),
        };
        let hide = |text: String| crate::services::egress::hide_in_text(text, &secrets);
        let (title, text) = (hide(title), hide(text));
        let truncated = text.chars().count() > MAX_PAGE_CHARS;
        let text: String = text.chars().take(MAX_PAGE_CHARS).collect();
        let mut page = json!({
            "url": hide(url.to_string()),
            "title": title,
            "text": text,
            "truncated": truncated,
        });
        if let Login::NotUsed(note) = login {
            page["note"] = Value::String(note);
        }
        Ok(page)
    }

    /// The addresses `url` may be read at: on the agent's sites, its name
    /// resolved once and judged as the egress proxy judges it
    /// (`address::pick`)
    async fn reachable(
        &self,
        sites: &Sites,
        url: &reqwest::Url,
    ) -> Result<Vec<SocketAddr>, String> {
        sites.check_url(url)?;
        let host = url.host_str().unwrap_or_default();
        let port = url.port_or_known_default().unwrap_or(443);
        let resolved = self.net.resolve(host, port).await?;
        let named = address::Named {
            exactly: sites
                .rules
                .names_host_exactly(host, url.port(), Some("GET")),
            ip: |ip| sites.rules.names_address(ip, url.port()),
        };
        address::pick(host, &resolved, named)
    }

    /// The saved HTTP basic login `caller` reads `url` with: only over
    /// https on its default port, and only what the Lock box's own rules
    /// release (the agent, the site, the lock level, recorded there)
    async fn login(caller: Option<&ToolCaller>, url: &reqwest::Url) -> Result<Login, String> {
        let Some((agent, logins)) =
            caller.and_then(|c| c.logins.as_ref().map(|l| (c.agent_id.as_str(), l)))
        else {
            return Ok(Login::None);
        };
        if url.scheme() != "https" || url.port().is_some() {
            return Ok(Login::None);
        }
        let Some(name) = logins.site_login(agent, url).await? else {
            return Ok(Login::None);
        };
        let host = url.host_str().unwrap_or_default();
        if !logins.box_open() {
            return Ok(Login::NotUsed(format!(
                "A saved login for {host} ('{name}') is in the Lock box, but the Lock box is locked, so the page was read without it. Ask the person to unlock the Lock box in Settings to read it signed in"
            )));
        }
        Ok(match logins.release(agent, &name, url).await {
            Ok(key) => Login::Use(key),
            Err(why) => Login::NotUsed(format!("The page was read without its saved login: {why}")),
        })
    }
}

impl WebSearchConnector {
    fn call<'a>(
        &'a self,
        name: &'a str,
        args: &'a Value,
        options: Option<&'a serde_yaml::Value>,
        caller: Option<&'a ToolCaller>,
    ) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            let sites = Sites::from_options(options);
            match name {
                "search" => self.search(args, &sites).await,
                "read_page" => {
                    let page = self.read_page(args, &sites, caller).await;
                    // A page outside its sites: noted, so the run asks the
                    // person once and reads it again (`pilots::sites`)
                    if let (Err(_), Some(caller)) = (&page, caller) {
                        if let Some((host, port)) = sites.refused_host(args) {
                            crate::services::pilots::sites::note_web_refused(
                                &caller.agent_id,
                                &host,
                                port,
                            );
                        }
                    }
                    page
                }
                other => Err(format!("Unknown tool '{other}'")),
            }
        })
    }
}

impl Connector for WebSearchConnector {
    fn list_tools(&self) -> Vec<ToolDef> {
        Self::tool_defs()
    }

    /// Without an agent there are no allowed sites, so every call is refused
    fn call_tool<'a>(
        &'a self,
        name: &'a str,
        args: &'a Value,
    ) -> BoxFuture<'a, Result<Value, String>> {
        self.call_tool_for(name, args, None)
    }

    fn call_tool_for<'a>(
        &'a self,
        name: &'a str,
        args: &'a Value,
        options: Option<&'a serde_yaml::Value>,
    ) -> BoxFuture<'a, Result<Value, String>> {
        self.call(name, args, options, None)
    }

    fn call_tool_as<'a>(
        &'a self,
        name: &'a str,
        args: &'a Value,
        options: Option<&'a serde_yaml::Value>,
        caller: &'a ToolCaller,
    ) -> BoxFuture<'a, Result<Value, String>> {
        self.call(name, args, options, Some(caller))
    }

    /// Needs no key; doesn't search (that would cost the engine a query)
    fn health_check(&self) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
}

/// The sites an agent may search and read: its `network.allow` rules.
#[derive(Clone)]
struct Sites {
    rules: Arc<Capabilities>,
}

impl Sites {
    fn from_options(options: Option<&serde_yaml::Value>) -> Self {
        let allow: Vec<HostRule> = options
            .and_then(|o| o.get(ALLOWED_SITES))
            .and_then(|v| serde_yaml::from_value(v.clone()).ok())
            .unwrap_or_default();
        Self {
            rules: Arc::new(Capabilities {
                network: NetworkCapabilities {
                    allow,
                    ..Default::default()
                },
                ..Capabilities::default()
            }),
        }
    }

    fn rules(&self) -> &[HostRule] {
        &self.rules.network.allow
    }

    fn any_site(&self) -> bool {
        self.rules().iter().any(|rule| rule.host == "*")
    }

    /// `query` limited to the sites with `site:` terms (Bing and
    /// DuckDuckGo read `OR`); unchanged when every site is allowed
    fn scoped_query(&self, query: &str) -> Result<String, String> {
        if self.rules().is_empty() {
            return Err(no_sites());
        }
        if self.any_site() {
            return Ok(query.to_string());
        }
        let mut domains: Vec<&str> = self
            .rules()
            .iter()
            .map(|rule| {
                let host = rule.host.split(':').next().unwrap_or_default();
                host.strip_prefix("*.").unwrap_or(host)
            })
            .filter(|host| !host.is_empty())
            .collect();
        domains.dedup();
        let terms: Vec<String> = domains
            .into_iter()
            .take(MAX_SITE_TERMS)
            .map(|d| format!("site:{d}"))
            .collect();
        Ok(format!("{query} ({})", terms.join(" OR ")))
    }

    fn allows_url(&self, url: &str) -> bool {
        reqwest::Url::parse(url).is_ok_and(|url| self.check_url(&url).is_ok())
    }

    /// Whether `url` is on an allowed site, by the egress rules (host,
    /// `*.domain`, port). Where its name points is judged after it
    /// resolves (`WebSearchConnector::reachable`)
    /// The host (and port) of the page `args` asks to read when it isn't
    /// one of the sites: what a person may be asked to allow
    fn refused_host(&self, args: &Value) -> Option<(String, u16)> {
        let url = reqwest::Url::parse(string_arg(args, "url").ok()?).ok()?;
        if !matches!(url.scheme(), "http" | "https") {
            return None;
        }
        let host = url.host_str().filter(|h| !h.is_empty())?;
        (!self.rules.allows_request(host, url.port(), "GET"))
            .then(|| (host.to_string(), url.port_or_known_default().unwrap_or(443)))
    }

    fn check_url(&self, url: &reqwest::Url) -> Result<(), String> {
        if self.rules().is_empty() {
            return Err(no_sites());
        }
        if !matches!(url.scheme(), "http" | "https") {
            return Err("Only http and https pages can be read".to_string());
        }
        let Some(host) = url.host_str().filter(|h| !h.is_empty()) else {
            return Err(format!("{url} names no site"));
        };
        // `None` for the scheme's default port, as the rules expect
        if self.rules.allows_request(host, url.port(), "GET") {
            Ok(())
        } else {
            Err(format!(
                "{host} isn't one of this agent's allowed sites. Add it to the agent's Internet access to search and read it"
            ))
        }
    }
}

/// A failed request's reason with its causes (a TLS or connect error
/// hides under "error sending request"), without the URL
fn why(error: reqwest::Error) -> String {
    let error = error.without_url();
    let mut text = error.to_string();
    let mut cause = std::error::Error::source(&error);
    while let Some(inner) = cause {
        text.push_str(&format!(": {inner}"));
        cause = inner.source();
    }
    text
}

fn no_sites() -> String {
    "This agent has no allowed sites. Add the sites it may search to its Internet access settings"
        .to_string()
}

fn string_arg<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| format!("Missing string argument '{key}'"))
}

/// `&amp;` and friends, and numeric references
fn decode_entities(text: &str) -> String {
    static NUMERIC: OnceLock<Regex> = OnceLock::new();
    let numeric = NUMERIC.get_or_init(|| regex(r"&#(x[0-9a-fA-F]+|[0-9]+);"));
    let text = numeric.replace_all(text, |caps: &regex::Captures| {
        let code = &caps[1];
        let value = match code.strip_prefix('x') {
            Some(hex) => u32::from_str_radix(hex, 16).ok(),
            None => code.parse().ok(),
        };
        value
            .and_then(char::from_u32)
            .map_or_else(String::new, |c| c.to_string())
    });
    text.replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Tags out, entities decoded, whitespace collapsed
fn strip_tags(html: &str) -> String {
    static TAG: OnceLock<Regex> = OnceLock::new();
    static SPACE: OnceLock<Regex> = OnceLock::new();
    let text = TAG.get_or_init(|| regex(r"<[^>]*>")).replace_all(html, " ");
    let text = decode_entities(&text);
    SPACE
        .get_or_init(|| regex(r"\s+"))
        .replace_all(&text, " ")
        .trim()
        .to_string()
}

/// Bing's RSS results: `<item><title/><link/><description/></item>`
fn parse_bing_rss(xml: &str) -> Vec<Hit> {
    static ITEM: OnceLock<Regex> = OnceLock::new();
    let item = ITEM.get_or_init(|| regex(r"(?s)<item>(.*?)</item>"));
    let field = |body: &str, name: &str| {
        regex(&format!(r"(?s)<{name}>(.*?)</{name}>"))
            .captures(body)
            .map(|c| {
                let value = c[1].trim();
                let value = value
                    .strip_prefix("<![CDATA[")
                    .and_then(|v| v.strip_suffix("]]>"))
                    .unwrap_or(value);
                strip_tags(&decode_entities(value))
            })
            .unwrap_or_default()
    };
    item.captures_iter(xml)
        .map(|c| Hit {
            title: field(&c[1], "title"),
            url: field(&c[1], "link"),
            description: field(&c[1], "description"),
        })
        .filter(|hit| !hit.url.is_empty())
        .collect()
}

/// DuckDuckGo's HTML results: `result__a` links (through its `/l/?uddg=`
/// redirect) and `result__snippet`s
fn parse_duckduckgo(html: &str) -> Vec<Hit> {
    static LINK: OnceLock<Regex> = OnceLock::new();
    static SNIPPET: OnceLock<Regex> = OnceLock::new();
    let link = LINK.get_or_init(|| {
        regex(r#"(?s)<a[^>]*class="[^"]*result__a[^"]*"[^>]*href="([^"]+)"[^>]*>(.*?)</a>"#)
    });
    let snippet = SNIPPET.get_or_init(|| {
        regex(r#"(?s)class="[^"]*result__snippet[^"]*"[^>]*>(.*?)</(?:a|td|div)>"#)
    });
    let snippets: Vec<String> = snippet
        .captures_iter(html)
        .map(|c| strip_tags(&c[1]))
        .collect();
    link.captures_iter(html)
        .enumerate()
        .filter_map(|(i, c)| {
            let href = decode_entities(&c[1]);
            let absolute = if href.starts_with("//") {
                format!("https:{href}")
            } else {
                href
            };
            let parsed = reqwest::Url::parse(&absolute).ok()?;
            let url = parsed
                .query_pairs()
                .find(|(k, _)| k == "uddg")
                .map_or_else(|| absolute.clone(), |(_, v)| v.into_owned());
            Some(Hit {
                title: strip_tags(&c[2]),
                url,
                description: snippets.get(i).cloned().unwrap_or_default(),
            })
        })
        .collect()
}

fn page_title(html: &str) -> String {
    static TITLE: OnceLock<Regex> = OnceLock::new();
    TITLE
        .get_or_init(|| regex(r"(?is)<title[^>]*>(.*?)</title>"))
        .captures(html)
        .map(|c| strip_tags(&c[1]))
        .unwrap_or_default()
}

/// A page's readable text: no scripts, styles, or markup
fn html_text(html: &str) -> String {
    static HIDDEN: OnceLock<Regex> = OnceLock::new();
    static BREAK: OnceLock<Regex> = OnceLock::new();
    static TAG: OnceLock<Regex> = OnceLock::new();
    static BLANK: OnceLock<Regex> = OnceLock::new();
    let html = HIDDEN
        .get_or_init(|| {
            regex(r"(?is)<(script|style|noscript|svg|head|template)\b[^>]*>.*?</(script|style|noscript|svg|head|template)>|<!--.*?-->")
        })
        .replace_all(html, " ");
    // Block ends become line breaks, so paragraphs stay apart
    let html = BREAK
        .get_or_init(|| regex(r"(?i)<(br|/p|/div|/li|/h[1-6]|/tr|/section|/article)\b[^>]*>"))
        .replace_all(&html, "\n");
    let text = TAG
        .get_or_init(|| regex(r"<[^>]*>"))
        .replace_all(&html, " ");
    let text = decode_entities(&text);
    let lines: Vec<String> = text
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect();
    BLANK
        .get_or_init(|| regex(r"\n{3,}"))
        .replace_all(&lines.join("\n"), "\n\n")
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::Query;
    use axum::routing::get;
    use axum::Router;
    use std::collections::HashMap;

    fn sites(hosts: &[&str]) -> serde_yaml::Value {
        let rules: Vec<HostRule> = hosts
            .iter()
            .map(|host| HostRule {
                host: host.to_string(),
                methods: Vec::new(),
            })
            .collect();
        let mut options = serde_yaml::Mapping::new();
        options.insert(ALLOWED_SITES.into(), serde_yaml::to_value(rules).unwrap());
        serde_yaml::Value::Mapping(options)
    }

    async fn serve(router: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        format!("http://{addr}/search")
    }

    const RSS: &str = r#"<?xml version="1.0"?><rss><channel><title>Bing</title>
<item><title>Rust &amp; MCP</title><link>https://docs.rs/rmcp</link><description>The &lt;b&gt;MCP&lt;/b&gt; SDK</description></item>
<item><title>Elsewhere</title><link>https://evil.example/x</link><description>no</description></item>
<item><title>Blog</title><link>https://blog.rust-lang.org/post</link><description>News</description></item>
</channel></rss>"#;

    #[tokio::test]
    async fn searches_only_the_agent_s_sites() {
        let seen = Arc::new(std::sync::Mutex::new(String::new()));
        let query = seen.clone();
        let router = Router::new().route(
            "/search",
            get(move |Query(q): Query<HashMap<String, String>>| {
                let query = query.clone();
                async move {
                    *query.lock().unwrap() = format!("{} {}", q["q"], q["format"]);
                    RSS
                }
            }),
        );
        let search = WebSearchConnector::new(Engine::Bing, Some(serve(router).await));
        let options = sites(&["docs.rs", "*.rust-lang.org"]);
        let value = search
            .call_tool_for("search", &json!({"query": "rust mcp"}), Some(&options))
            .await
            .unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            "rust mcp (site:docs.rs OR site:rust-lang.org) rss"
        );
        let results = value["results"].as_array().unwrap();
        let urls: Vec<&str> = results.iter().map(|r| r["url"].as_str().unwrap()).collect();
        assert_eq!(
            urls,
            ["https://docs.rs/rmcp", "https://blog.rust-lang.org/post"]
        );
        assert_eq!(results[0]["title"], "Rust & MCP");
        assert_eq!(results[0]["description"], "The MCP SDK");

        // Every site: the query as asked, every result
        let value = search
            .call_tool_for(
                "search",
                &json!({"query": "x", "count": 2}),
                Some(&sites(&["*"])),
            )
            .await
            .unwrap();
        assert_eq!(value["results"].as_array().unwrap().len(), 2);
        assert!(seen.lock().unwrap().starts_with("x rss"));
    }

    #[tokio::test]
    async fn an_agent_without_sites_cannot_search_or_read() {
        let search = WebSearchConnector::new(Engine::Bing, Some("http://127.0.0.1:9/".into()));
        for (tool, args) in [
            ("search", json!({"query": "x"})),
            ("read_page", json!({"url": "https://docs.rs"})),
        ] {
            let error = search.call_tool(tool, &args).await.unwrap_err();
            assert!(error.contains("no allowed sites"), "{tool}: {error}");
        }
    }

    async fn read(url: &str, hosts: &[&str]) -> Result<Value, String> {
        WebSearchConnector::new(Engine::Bing, None)
            .call_tool_for("read_page", &json!({ "url": url }), Some(&sites(hosts)))
            .await
    }

    #[tokio::test]
    async fn reads_pages_only_on_allowed_sites_it_may_reach() {
        let error = read("https://evil.example/", &["docs.rs"])
            .await
            .unwrap_err();
        assert!(
            error.contains("isn't one of this agent's allowed sites"),
            "{error}"
        );
        // A wildcard reaches nothing internal; this computer needs its IP
        for (local, says) in [
            ("http://127.0.0.1/api", "this computer"),
            ("http://[::1]/", "this computer"),
            ("http://192.168.1.10/", "exact name"),
            ("http://169.254.169.254/latest/meta-data/", "link-local"),
        ] {
            let error = read(local, &["*"]).await.unwrap_err();
            assert!(error.contains(says), "{local}: {error}");
        }
        let error = read("file:///etc/passwd", &["*"]).await.unwrap_err();
        assert!(error.contains("http"), "{error}");
    }

    // --- Where a name points, and the site's saved login --------------------

    use crate::services::lock_box::tests as lock_box;

    const WIKI: &str = "wiki.corp.test";
    const OTHER: &str = "other.corp.test";

    /// Every request the test site got: its Host, and its Authorization
    type Seen = Arc<std::sync::Mutex<Vec<(String, Option<String>)>>>;

    /// An https site on 127.0.0.1 for [`WIKI`] and [`OTHER`]: `/` echoes
    /// what a careless site would (the login's forms), `/away` and
    /// `/home` redirect to the other host and to its own, `/inside` to
    /// `evil.corp.test`
    async fn site() -> (SocketAddr, reqwest::Certificate, Seen) {
        use axum::http::{header, HeaderMap};
        let seen: Seen = Arc::default();
        let kept = seen.clone();
        let echo = move |headers: HeaderMap| {
            let kept = kept.clone();
            async move {
                let value = |name| {
                    headers
                        .get(name)
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_string)
                };
                let auth = value(header::AUTHORIZATION);
                kept.lock()
                    .unwrap()
                    .push((value(header::HOST).unwrap_or_default(), auth.clone()));
                let pair = format!("{}:{}", lock_box::BASIC_USER, lock_box::BASIC_PASSWORD);
                axum::response::Html(format!(
                    "<html><head><title>Wiki {}</title></head><body><p>auth {}</p><p>pair {pair}</p><p>password {}</p></body></html>",
                    lock_box::BASIC_PASSWORD,
                    auth.unwrap_or_default(),
                    lock_box::BASIC_PASSWORD,
                ))
            }
        };
        let redirect = |to: &'static str| {
            let kept = seen.clone();
            move |headers: HeaderMap| {
                let kept = kept.clone();
                async move {
                    let value = |name| {
                        headers
                            .get(name)
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_string)
                    };
                    kept.lock().unwrap().push((
                        value(header::HOST).unwrap_or_default(),
                        value(header::AUTHORIZATION),
                    ));
                    axum::response::Redirect::to(to)
                }
            }
        };
        let app = Router::new()
            .route("/", get(echo))
            .route("/away", get(redirect("https://other.corp.test/")))
            .route("/home", get(redirect("https://wiki.corp.test/")))
            .route("/inside", get(redirect("https://evil.corp.test/")));
        let listener = crate::fill_login_check::TlsListener::bind(&[WIKI, OTHER]).await;
        let addr = axum::serve::Listener::local_addr(&listener).unwrap();
        let cert = reqwest::Certificate::from_der(&listener.cert).unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await });
        (addr, cert, seen)
    }

    /// A reader whose names resolve as `names` says, and whose checked
    /// requests all go to `dial` (trusting `root`)
    fn reader(
        names: &[(&str, &str)],
        dial: Option<(SocketAddr, reqwest::Certificate)>,
    ) -> WebSearchConnector {
        let mut reader = WebSearchConnector::new(Engine::Bing, None);
        reader.net.names = names
            .iter()
            .map(|(name, ip)| (name.to_string(), vec![ip.parse().unwrap()]))
            .collect();
        if let Some((addr, root)) = dial {
            reader.net.dial = Some(addr);
            reader.net.root = Some(root);
        }
        reader
    }

    async fn read_as(
        reader: &WebSearchConnector,
        url: &str,
        hosts: &[&str],
        caller: &ToolCaller,
    ) -> Result<Value, String> {
        reader
            .call_tool_as(
                "read_page",
                &json!({ "url": url }),
                Some(&sites(hosts)),
                caller,
            )
            .await
    }

    /// `agent` with the real Lock box of `state`
    fn caller(state: &crate::services::AppState, agent: &str) -> ToolCaller {
        ToolCaller {
            agent_id: agent.to_string(),
            logins: Some(Arc::new(crate::services::lock_box::Releaser(state.clone()))),
        }
    }

    #[tokio::test]
    async fn an_exact_site_name_is_read_on_the_private_network() {
        let (addr, root, seen) = site().await;
        let nobody = ToolCaller::agent("writer");
        let at = |ip: &'static str| reader(&[(WIKI, ip)], Some((addr, root.clone())));

        let page = read_as(&at("10.1.2.3"), "https://wiki.corp.test/", &[WIKI], &nobody)
            .await
            .unwrap();
        assert!(
            page["title"].as_str().unwrap().starts_with("Wiki"),
            "{page}"
        );
        assert_eq!(seen.lock().unwrap().len(), 1);

        // A wildcard, and this computer or cloud metadata behind the name
        for (ip, rule, says) in [
            ("10.1.2.3", "*.corp.test", "exact name"),
            ("127.0.0.1", WIKI, "this computer"),
            ("169.254.169.254", WIKI, "link-local"),
        ] {
            let error = read_as(&at(ip), "https://wiki.corp.test/", &[rule], &nobody)
                .await
                .unwrap_err();
            assert!(error.contains(says), "{ip} by {rule}: {error}");
        }
        // A `.local` name is judged by where it points, not by its text
        let local = reader(&[("mcp.corp.local", "127.0.0.1")], None);
        let error = read_as(
            &local,
            "https://mcp.corp.local/",
            &["mcp.corp.local"],
            &nobody,
        )
        .await
        .unwrap_err();
        assert!(error.contains("this computer"), "{error}");
        assert_eq!(seen.lock().unwrap().len(), 1, "no refused read went out");
    }

    #[tokio::test]
    async fn an_ip_rule_still_reads_this_computer() {
        let router = Router::new().route(
            "/search",
            get(|| async { axum::response::Html("<p>local page</p>") }),
        );
        let url = serve(router).await;
        let port = reqwest::Url::parse(&url).unwrap().port().unwrap();
        let page = read(&url, &[&format!("127.0.0.1:{port}")]).await.unwrap();
        assert_eq!(page["text"], "local page");
    }

    #[tokio::test]
    async fn every_redirect_is_judged_where_it_points() {
        let (addr, root, seen) = site().await;
        let reader = reader(
            &[(WIKI, "10.1.2.3"), ("evil.corp.test", "10.9.9.9")],
            Some((addr, root)),
        );
        let error = read_as(
            &reader,
            "https://wiki.corp.test/inside",
            &[WIKI, "*.corp.test"],
            &ToolCaller::agent("writer"),
        )
        .await
        .unwrap_err();
        assert!(error.contains("redirected to"), "{error}");
        assert!(error.contains("exact name"), "{error}");
        assert_eq!(seen.lock().unwrap().len(), 1, "only the first hop went out");
    }

    #[tokio::test]
    async fn a_saved_basic_login_goes_only_to_its_site_for_its_agents() {
        let state = lock_box::state_with_agent();
        lock_box::add_basic_login(
            &state,
            "wiki",
            WIKI,
            crate::services::domain::lock_box::LockLevel::Open,
        )
        .await;
        let (addr, root, seen) = site().await;
        let reader = reader(
            &[(WIKI, "10.1.2.3"), (OTHER, "10.1.2.4")],
            Some((addr, root)),
        );
        let both = [WIKI, OTHER];
        let sent = format!("Basic {}", lock_box::basic_base64());
        let take = || std::mem::take(&mut *seen.lock().unwrap());

        // Its agent: signed in, and the login out of what came back
        let page = read_as(
            &reader,
            "https://wiki.corp.test/",
            &both,
            &caller(&state, lock_box::AGENT),
        )
        .await
        .unwrap();
        assert_eq!(take(), [(WIKI.to_string(), Some(sent.clone()))]);
        let text = page.to_string();
        let pair = format!("{}:{}", lock_box::BASIC_USER, lock_box::BASIC_PASSWORD);
        for secret in [lock_box::BASIC_PASSWORD, &lock_box::basic_base64(), &pair] {
            assert!(!text.contains(secret), "{secret} in {text}");
        }
        assert!(text.contains("[key hidden]"), "{text}");

        // An agent the login isn't for: read without it, nothing said
        let page = read_as(
            &reader,
            "https://wiki.corp.test/",
            &both,
            &caller(&state, "reviewer"),
        )
        .await
        .unwrap();
        assert_eq!(take(), [(WIKI.to_string(), None)]);
        assert!(page.get("note").is_none(), "{page}");

        // Never across a redirect, to another host or its own
        for (path, then) in [("/away", OTHER), ("/home", WIKI)] {
            read_as(
                &reader,
                &format!("https://wiki.corp.test{path}"),
                &both,
                &caller(&state, lock_box::AGENT),
            )
            .await
            .unwrap();
            assert_eq!(
                take(),
                [
                    (WIKI.to_string(), Some(sent.clone())),
                    (then.to_string(), None)
                ],
                "{path}"
            );
        }

        // Never over http
        let http = reqwest::Url::parse("http://wiki.corp.test/").unwrap();
        let login = WebSearchConnector::login(Some(&caller(&state, lock_box::AGENT)), &http)
            .await
            .unwrap();
        assert!(matches!(login, Login::None));

        // A locked box: read without it, and the agent is told
        state.lock_box().close_box();
        let page = read_as(
            &reader,
            "https://wiki.corp.test/",
            &both,
            &caller(&state, lock_box::AGENT),
        )
        .await
        .unwrap();
        assert_eq!(take(), [(WIKI.to_string(), None)]);
        let note = page["note"].as_str().unwrap_or_default();
        assert!(note.contains("Lock box is locked"), "{page}");
    }

    #[test]
    fn parses_duckduckgo_results() {
        let html = r#"<div class="result"><a rel="nofollow" class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fdocs.rs%2Frmcp&amp;rut=abc">Rust <b>MCP</b></a>
<a class="result__snippet" href="x">The SDK &amp; more</a></div>"#;
        assert_eq!(
            parse_duckduckgo(html),
            [Hit {
                title: "Rust MCP".into(),
                url: "https://docs.rs/rmcp".into(),
                description: "The SDK & more".into(),
            }]
        );
    }

    #[test]
    fn pages_read_as_text() {
        let html = "<html><head><title>Docs &amp; more</title><style>p{}</style></head><body><script>alert(1)</script><h1>Intro</h1><p>One&nbsp;two</p><!-- hidden --><p>Three</p></body></html>";
        assert_eq!(page_title(html), "Docs & more");
        assert_eq!(html_text(html), "Intro\nOne two\nThree");
    }

    #[test]
    fn picks_the_engine() {
        assert_eq!(Engine::parse(None).unwrap(), Engine::Bing);
        assert_eq!(
            Engine::parse(Some("DuckDuckGo")).unwrap(),
            Engine::DuckDuckGo
        );
        assert!(Engine::parse(Some("google")).is_err());
    }
}
