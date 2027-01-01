//! Agent pages: web pages an agent writes to show its results.
//!
//! An agent writes them into `pages/` in its work folder
//! (`/agent/workdir/pages` in the container, `~/.nandi/local/work/<agent>/pages`
//! on the host). Nandi serves that folder read-only from its own web server
//! on 127.0.0.1:
//!
//! ```text
//! http://127.0.0.1:<web port>/pages/<agent>/<page token>/<path>
//! ```
//!
//! | Rule              | How                                                                                     |
//! | ----------------- | --------------------------------------------------------------------------------------- |
//! | Token-gated       | The page token is a keyed hash of the web token and the agent ([`page_token`]): unguessable, and one agent's never opens another's |
//! | Its own folder    | [`resolve`] refuses `..`, absolute parts, backslashes and anything (a symlink too) that resolves outside `pages/` |
//! | Read-only         | `GET` and `HEAD` only; files only, a folder means its `index.html`                       |
//! | Nothing reaches out | [`CSP`]: a sandboxed origin, scripts and styles from the page itself, no `fetch`, no forms, no frames, no popups |
//! | Nowhere to go     | A page opened in a tab gets Nandi's [`wrapper`]: it frames the page (`sandbox="allow-scripts"`) and lets frames go to this server only ([`WRAPPER_CSP`]), so a page can't navigate itself, the tab or a popup to another site |
//!
//! How a request is answered depends on how the browser loads it ([`Load`]):
//! a tab gets the wrapper for an HTML or SVG page, the wrapper's frame gets
//! the page itself ([`FRAMED_CSP`]), and anything else (a script, a style,
//! an image) gets the file with [`CSP`].
//!
//! The agent's own browser pilot may open its own pages and nothing else on
//! the computer ([`own_page`]): the browser's allowed-sites check and the
//! egress proxy both ask it, and the proxy answers those requests itself.

use std::path::{Component, Path, PathBuf};
use std::sync::RwLock;

use axum::body::Body;
use axum::http::{header, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use sha2::{Digest, Sha256};

/// The URL path every agent's pages live under
pub const ROUTE: &str = "/pages/";
/// The folder in the agent's work folder
pub const FOLDER: &str = "pages";
/// Pages bigger than this aren't served
const MAX_FILE_BYTES: u64 = 20 * 1024 * 1024;

/// No script reaches out: the page is its own opaque origin (no cookies,
/// no storage of Nandi's), loads only its own files, and can't fetch,
/// post a form, open a popup, frame anything or be framed
pub const CSP: &str = "sandbox allow-scripts; default-src 'none'; \
script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; \
img-src 'self' data: blob:; media-src 'self'; font-src 'self' data:; \
connect-src 'none'; form-action 'none'; frame-src 'none'; \
frame-ancestors 'none'; base-uri 'none'; object-src 'none'";

/// [`CSP`] for the page inside Nandi's [`wrapper`]: the same, but framed by
/// this server only
pub const FRAMED_CSP: &str = "sandbox allow-scripts; default-src 'none'; \
script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; \
img-src 'self' data: blob:; media-src 'self'; font-src 'self' data:; \
connect-src 'none'; form-action 'none'; frame-src 'none'; \
frame-ancestors 'self'; base-uri 'none'; object-src 'none'";

/// The wrapper's own policy: no script, and its frame may only ever hold a
/// page of this server. A page that navigates its frame elsewhere is refused.
pub const WRAPPER_CSP: &str = "default-src 'none'; frame-src 'self'; \
style-src 'unsafe-inline'; form-action 'none'; frame-ancestors 'none'; \
base-uri 'none'; object-src 'none'";

/// The query the wrapper's frame asks with, for browsers that don't say
/// how they load a page (`Sec-Fetch-Dest`)
pub const FRAME_QUERY: &str = "nandi-frame";

/// How the browser loads a page
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Load {
    /// In a tab (or a browser that doesn't say): an HTML or SVG page gets
    /// the [`wrapper`]
    Top,
    /// In the wrapper's frame: the page itself, framed by this server only
    Framed,
    /// A script, a style, an image, a font: the file
    Resource,
}

impl Load {
    /// From the request's `Sec-Fetch-Dest` and its query
    pub fn of(dest: Option<&str>, query: Option<&str>) -> Self {
        let marked = query.is_some_and(|q| q.split('&').any(|part| part == FRAME_QUERY));
        if marked {
            return Self::Framed;
        }
        match dest.map(str::to_ascii_lowercase).as_deref() {
            Some("iframe" | "frame") => Self::Framed,
            None | Some("document") => Self::Top,
            Some(_) => Self::Resource,
        }
    }
}

/// The web server's secret and port, set when it starts
static SERVER: RwLock<Option<(String, u16)>> = RwLock::new(None);

/// Remembers the web token and port the pages URLs are made from
pub fn init(secret: &str, port: u16) {
    *SERVER.write().unwrap_or_else(|e| e.into_inner()) = Some((secret.to_string(), port));
}

fn server() -> Option<(String, u16)> {
    SERVER.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The agent's page token: 32 hex of SHA-256 over the web token and the
/// agent's ID. Only someone holding the web token, or this agent's URL,
/// has it.
pub fn page_token(secret: &str, agent_id: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(secret.as_bytes());
    hash.update(b"\0nandi-agent-pages\0");
    hash.update(agent_id.as_bytes());
    hash.finalize()
        .iter()
        .take(16)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Constant-time comparison
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

/// Whether `token` opens `agent_id`'s pages
pub fn token_opens(secret: &str, agent_id: &str, token: &str) -> bool {
    same(&page_token(secret, agent_id), token)
}

/// `/pages/<agent>/<token>/`
fn prefix(secret: &str, agent_id: &str) -> String {
    format!("{ROUTE}{agent_id}/{}/", page_token(secret, agent_id))
}

/// The address of `path` in the agent's pages (`""`: its index), when the
/// web server runs
pub fn url(agent_id: &str, path: &str) -> Option<String> {
    let (secret, port) = server()?;
    let path = path.trim_start_matches('/');
    Some(format!(
        "http://127.0.0.1:{port}{}{path}",
        prefix(&secret, agent_id)
    ))
}

/// The page path inside `agent_id`'s pages that `url` names, when it is
/// one of that agent's own pages on this Nandi: 127.0.0.1 or localhost,
/// the web server's port, the agent's prefix and token. Anything else on
/// the computer is `None`.
pub fn own_page(agent_id: &str, url: &str) -> Option<String> {
    let (secret, port) = server()?;
    own_page_on(&secret, port, agent_id, url)
}

fn own_page_on(secret: &str, port: u16, agent_id: &str, url: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(url.trim()).ok()?;
    let loopback = matches!(parsed.host_str()?, "127.0.0.1" | "localhost");
    if parsed.scheme() != "http" || !loopback || parsed.port() != Some(port) {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    let rest = parsed.path().strip_prefix(&prefix(secret, agent_id))?;
    Some(rest.to_string())
}

/// `~/.nandi/local/work/<agent>/pages`
pub fn pages_dir(agent_id: &str) -> Result<PathBuf, String> {
    Ok(crate::utils::nandi_config::work_dir()?
        .join(agent_id)
        .join(FOLDER))
}

/// Why a page isn't served
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageError {
    /// A part that could leave the folder, or that isn't a plain name
    Refused,
    NotFound,
}

/// The file `rel` names inside `root`: plain names only (no `..`, no
/// absolute or drive parts, no backslash or NUL), a folder means its
/// `index.html`, and the real path (symlinks followed) must stay inside
/// `root`.
pub fn resolve(root: &Path, rel: &str) -> Result<PathBuf, PageError> {
    let rel = percent_decode(rel).ok_or(PageError::Refused)?;
    if rel.contains(['\\', '\0', ':']) {
        return Err(PageError::Refused);
    }
    let mut path = PathBuf::new();
    for part in rel.split('/').filter(|p| !p.is_empty()) {
        let mut components = Path::new(part).components();
        match (components.next(), components.next()) {
            (Some(Component::Normal(name)), None) => path.push(name),
            _ => return Err(PageError::Refused),
        }
    }
    let root = root.canonicalize().map_err(|_| PageError::NotFound)?;
    let mut found = root
        .join(&path)
        .canonicalize()
        .map_err(|_| PageError::NotFound)?;
    if found.is_dir() {
        found = found
            .join("index.html")
            .canonicalize()
            .map_err(|_| PageError::NotFound)?;
    }
    if !found.starts_with(&root) {
        return Err(PageError::Refused);
    }
    if !found.is_file() {
        return Err(PageError::NotFound);
    }
    Ok(found)
}

/// `%xx` decoded; `None` when it isn't UTF-8 or a `%` is cut short
fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = text.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The content type a page file is served with. Unknown kinds download
/// (`application/octet-stream`), never render.
pub fn content_type(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "txt" | "md" | "log" => "text/plain; charset=utf-8",
        "csv" => "text/csv; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "pdf" => "application/pdf",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        _ => "application/octet-stream",
    }
}

fn plain(status: StatusCode, text: &'static str) -> Response {
    let mut response = (status, text).into_response();
    harden(&mut response, Load::Resource);
    response
}

/// Whether a tab gets this file inside the [`wrapper`]: the kinds a browser
/// shows as a document that can run script
fn is_document(path: &Path) -> bool {
    matches!(
        content_type(path),
        "text/html; charset=utf-8" | "image/svg+xml"
    )
}

/// `&`, `<`, `>`, `"` and `'` escaped for an HTML attribute
fn escape_attribute(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// Nandi's page around an agent's page `src` (a path on this server): one
/// full-size frame, scripts only, no popups and no way to move the tab
pub fn wrapper(src: &str) -> String {
    let src = escape_attribute(src);
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
<meta name=\"referrer\" content=\"no-referrer\">\
<style>html,body{{margin:0;height:100%}}\
iframe{{display:block;border:0;width:100%;height:100%}}</style></head>\
<body><iframe src=\"{src}\" sandbox=\"allow-scripts\" referrerpolicy=\"no-referrer\"></iframe>\
</body></html>"
    )
}

fn harden(response: &mut Response, load: Load) {
    let (csp, frame_options) = match load {
        Load::Framed => (FRAMED_CSP, "SAMEORIGIN"),
        Load::Top | Load::Resource => (CSP, "DENY"),
    };
    let headers = response.headers_mut();
    for (name, value) in [
        (header::CONTENT_SECURITY_POLICY, csp),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        // The token is in the URL: never send it on
        (header::REFERRER_POLICY, "no-referrer"),
        (header::CACHE_CONTROL, "no-store"),
        (header::X_FRAME_OPTIONS, frame_options),
    ] {
        if let Ok(value) = header::HeaderValue::from_str(value) {
            headers.insert(name, value);
        }
    }
    headers.insert(
        header::HeaderName::from_static("cross-origin-resource-policy"),
        header::HeaderValue::from_static("same-origin"),
    );
}

/// Serves `rel` of `agent_id`'s pages from `root`, when `token` is the
/// agent's page token, as the browser loads it (`load`). The one place
/// both the web server and the egress proxy answer from.
pub fn respond(
    secret: &str,
    root_of: impl Fn(&str) -> Result<PathBuf, String>,
    method: &Method,
    agent_id: &str,
    token: &str,
    rel: &str,
    load: Load,
) -> Response {
    if method != Method::GET && method != Method::HEAD {
        return plain(StatusCode::METHOD_NOT_ALLOWED, "Pages are read-only");
    }
    let valid_agent = crate::services::agents::validate_agent_id(agent_id).is_ok();
    if !valid_agent || !token_opens(secret, agent_id, token) {
        return plain(StatusCode::NOT_FOUND, "No such page");
    }
    let Ok(root) = root_of(agent_id) else {
        return plain(StatusCode::NOT_FOUND, "No such page");
    };
    // `_runs/<run id>/...`: the run's own folder, next to `pages/`. The
    // prefix is its own, so an agent's `pages/runs/` stays reachable
    let (root, rel) = match rel.strip_prefix(crate::services::run_outputs::URL_PREFIX) {
        Some(rest) => (
            root.with_file_name(crate::services::run_outputs::FOLDER),
            rest,
        ),
        None => (root, rel),
    };
    let file = match resolve(&root, rel) {
        Ok(file) => file,
        Err(PageError::Refused) => return plain(StatusCode::FORBIDDEN, "Not a page"),
        Err(PageError::NotFound) => return plain(StatusCode::NOT_FOUND, "No such page"),
    };
    let too_big = std::fs::metadata(&file).map_or(true, |m| m.len() > MAX_FILE_BYTES);
    if too_big {
        return plain(StatusCode::PAYLOAD_TOO_LARGE, "This page is too big");
    }
    let wrapped = load == Load::Top && is_document(&file);
    let (bytes, kind) = if wrapped {
        let src = format!("{ROUTE}{agent_id}/{token}/{rel}?{FRAME_QUERY}");
        (wrapper(&src).into_bytes(), "text/html; charset=utf-8")
    } else {
        let Ok(bytes) = std::fs::read(&file) else {
            return plain(StatusCode::NOT_FOUND, "No such page");
        };
        (bytes, content_type(&file))
    };
    let body = if method == Method::HEAD {
        Body::empty()
    } else {
        Body::from(bytes)
    };
    let mut response = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, kind)
        .body(body)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    harden(&mut response, load);
    if wrapped {
        if let Ok(value) = header::HeaderValue::from_str(WRAPPER_CSP) {
            response
                .headers_mut()
                .insert(header::CONTENT_SECURITY_POLICY, value);
        }
    }
    response
}

/// The web server's answer for `/pages/<agent>/<token>/<rel>`, loaded as
/// `load`
pub fn serve_path(secret: &str, method: &Method, path: &str, load: Load) -> Response {
    let Some(rest) = path.strip_prefix(ROUTE) else {
        return plain(StatusCode::NOT_FOUND, "No such page");
    };
    let mut parts = rest.splitn(3, '/');
    let (Some(agent_id), Some(token)) = (parts.next(), parts.next()) else {
        return plain(StatusCode::NOT_FOUND, "No such page");
    };
    let rel = parts.next().unwrap_or("");
    respond(secret, pages_dir, method, agent_id, token, rel, load)
}

/// The egress proxy's answer when `agent_id`'s browser asks for `url`
/// through it: the agent's own page, or `None` for anything else.
/// `dest` is the request's `Sec-Fetch-Dest`.
pub fn serve_own(
    agent_id: &str,
    method: &Method,
    url: &str,
    dest: Option<&str>,
) -> Option<Response> {
    let (secret, _) = server()?;
    let rel = own_page(agent_id, url)?;
    let query = reqwest::Url::parse(url.trim())
        .ok()
        .and_then(|parsed| parsed.query().map(str::to_string));
    Some(respond(
        &secret,
        pages_dir,
        method,
        agent_id,
        &page_token(&secret, agent_id),
        &rel,
        Load::of(dest, query.as_deref()),
    ))
}

// ---------------------------------------------------------------------------
// The `show_page` tool
// ---------------------------------------------------------------------------

/// The tool that gives an agent the address of one of its pages
pub const SHOW_PAGE: &str = "show_page";

pub fn is_show_page(name: &str) -> bool {
    name == SHOW_PAGE
}

/// Whether the agent has a browser pilot to open its pages in
pub fn has_browser(pilots: &[String]) -> bool {
    use crate::services::pilots::browser::{BROWSER, HEADLESS};
    pilots.iter().any(|p| p == BROWSER || p == HEADLESS)
}

/// The tool, offered to every agent with a work folder. Its description is
/// where the agent learns where pages go.
pub fn spec() -> crate::llm::ToolSpec {
    crate::llm::ToolSpec {
        name: SHOW_PAGE.to_string(),
        description: format!(
            "Show your results as a web page. Write the page (HTML, CSS, images) into \
`{FOLDER}/` in your workdir first, for example with write_file `{FOLDER}/index.html`, then call \
this with its path. It returns the page's address on this computer. If you have a browser, \
open that address with browser_navigate to show it; otherwise give the person the link. Pages \
can't fetch anything or load files from other sites, so put everything in the folder and embed libraries instead of CDN links (Plotly: `write_html(include_plotlyjs=True)`). Save this run's outputs in runs/<run_id>/ and link them as nandi://run/<run_id>/files/<name>; use my-notes only for lasting notes."
        ),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "The page inside pages/, e.g. index.html or report/summary.html (default: index.html)"
                }
            }
        }),
    }
}

/// What `show_page` answers: the page's address, or why there is none
pub fn show(
    agent_id: &str,
    root: &Path,
    url_of: impl Fn(&str) -> Option<String>,
    args: &serde_json::Value,
    browser: bool,
) -> crate::engine::ToolOutcome {
    let fail = |result: String| crate::engine::ToolOutcome {
        result,
        is_error: true,
    };
    let path = args["path"]
        .as_str()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .unwrap_or("index.html");
    let path = path
        .strip_prefix("pages/")
        .unwrap_or(path)
        .trim_start_matches('/');
    match resolve(root, path) {
        Ok(_) => {}
        Err(PageError::Refused) => {
            return fail(format!("'{path}' isn't a page in your {FOLDER}/ folder"))
        }
        Err(PageError::NotFound) => {
            return fail(format!(
                "There is no {FOLDER}/{path} yet. Write it with write_file first."
            ))
        }
    }
    let Some(url) = url_of(path) else {
        return fail("Pages can't be shown right now: Nandi's web server isn't running".into());
    };
    let next = if browser {
        "Open it with browser_navigate to show the person."
    } else {
        "Give the person this link. It opens on this computer only."
    };
    log::info!("Agent '{agent_id}' shows its page {path}");
    crate::engine::ToolOutcome {
        result: serde_json::json!({ "url": url, "next": next }).to_string(),
        is_error: false,
    }
}

/// Runs `show_page` for `agent_id`
pub fn call(agent_id: &str, args: &serde_json::Value, browser: bool) -> crate::engine::ToolOutcome {
    match pages_dir(agent_id) {
        Ok(root) => show(agent_id, &root, |path| url(agent_id, path), args, browser),
        Err(e) => crate::engine::ToolOutcome {
            result: e,
            is_error: true,
        },
    }
}

/// The agent's pages' index address, when it has one, for its page in Nandi
pub fn index_url(agent_id: &str) -> Option<String> {
    let root = pages_dir(agent_id).ok()?;
    resolve(&root, "").ok()?;
    url(agent_id, "")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "web-token-0123456789abcdef0123456789";

    fn site() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("writer").join(FOLDER);
        std::fs::create_dir_all(root.join("charts")).unwrap();
        std::fs::write(root.join("index.html"), "<h1>Results</h1>").unwrap();
        std::fs::write(root.join("charts").join("a.svg"), "<svg/>").unwrap();
        std::fs::write(root.join("data.json"), "{}").unwrap();
        std::fs::write(dir.path().join("secret.txt"), "keep out").unwrap();
        let other = dir.path().join("reviewer").join(FOLDER);
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("index.html"), "reviewer's").unwrap();
        (dir, root)
    }

    fn get(base: &Path, agent: &str, token: &str, rel: &str) -> Response {
        load(base, agent, token, rel, Load::Resource)
    }

    fn load(base: &Path, agent: &str, token: &str, rel: &str, how: Load) -> Response {
        let base = base.to_path_buf();
        respond(
            SECRET,
            move |id| Ok(base.join(id).join(FOLDER)),
            &Method::GET,
            agent,
            token,
            rel,
            how,
        )
    }

    async fn body(response: Response) -> String {
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[tokio::test]
    async fn a_run_s_own_folder_is_served_with_the_same_policy_and_stays_inside() {
        let (dir, _) = site();
        let run = dir.path().join("writer").join("runs").join("r1");
        std::fs::create_dir_all(&run).unwrap();
        std::fs::write(run.join("report.html"), "<h1>Run</h1>").unwrap();
        let token = page_token(SECRET, "writer");
        let page = get(dir.path(), "writer", &token, "_runs/r1/report.html");
        assert_eq!(page.status(), StatusCode::OK);
        assert_eq!(page.headers()[header::CONTENT_SECURITY_POLICY], CSP);
        assert_eq!(body(page).await, "<h1>Run</h1>");
        for rel in [
            "_runs/r1/../../pages/data.json",
            "_runs/../secret.txt",
            "_runs/r2/x.html",
        ] {
            assert_ne!(
                get(dir.path(), "writer", &token, rel).status(),
                StatusCode::OK,
                "{rel}"
            );
        }
        // A pages/runs folder of the agent's own is still its own page
        std::fs::create_dir_all(dir.path().join("writer").join(FOLDER).join("runs")).unwrap();
        std::fs::write(
            dir.path()
                .join("writer")
                .join(FOLDER)
                .join("runs")
                .join("x.html"),
            "mine",
        )
        .unwrap();
        assert_eq!(
            body(get(dir.path(), "writer", &token, "runs/x.html")).await,
            "mine"
        );
        // Another agent's token never opens it
        let other = page_token(SECRET, "reviewer");
        assert_ne!(
            get(dir.path(), "writer", &other, "_runs/r1/report.html").status(),
            StatusCode::OK
        );
    }

    #[tokio::test]
    async fn serves_the_agent_s_own_pages_with_their_types() {
        let (dir, _) = site();
        let token = page_token(SECRET, "writer");
        let index = get(dir.path(), "writer", &token, "");
        assert_eq!(index.status(), StatusCode::OK);
        assert_eq!(
            index.headers()[header::CONTENT_TYPE],
            "text/html; charset=utf-8"
        );
        assert_eq!(body(index).await, "<h1>Results</h1>");
        let svg = get(dir.path(), "writer", &token, "charts/a.svg");
        assert_eq!(svg.headers()[header::CONTENT_TYPE], "image/svg+xml");
        let json = get(dir.path(), "writer", &token, "data.json");
        assert_eq!(json.headers()[header::CONTENT_TYPE], "application/json");
        assert_eq!(content_type(Path::new("x.exe")), "application/octet-stream");
        assert_eq!(
            get(dir.path(), "writer", &token, "missing.html").status(),
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn refuses_traversal_out_of_the_folder() {
        let (dir, root) = site();
        let token = page_token(SECRET, "writer");
        for rel in [
            "../../secret.txt",
            "..%2F..%2Fsecret.txt",
            "%2e%2e/%2e%2e/secret.txt",
            "charts/../../../secret.txt",
            "..\\..\\secret.txt",
            "C:/Windows/win.ini",
            "/etc/passwd",
            "a%00.html",
            "%zz",
        ] {
            let status = get(dir.path(), "writer", &token, rel).status();
            assert!(
                status == StatusCode::FORBIDDEN || status == StatusCode::NOT_FOUND,
                "{rel}: {status}"
            );
            assert_ne!(status, StatusCode::OK, "{rel}");
        }
        assert_eq!(resolve(&root, "../../secret.txt"), Err(PageError::Refused));
        // "/etc/passwd" is the plain name path etc/passwd inside the folder
        assert_eq!(resolve(&root, "/etc/passwd"), Err(PageError::NotFound));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn refuses_a_symlink_out_of_the_folder() {
        let (dir, root) = site();
        std::os::unix::fs::symlink(dir.path().join("secret.txt"), root.join("link.txt")).unwrap();
        assert_eq!(resolve(&root, "link.txt"), Err(PageError::Refused));
    }

    #[test]
    fn refuses_a_symlinked_folder_out_of_the_folder() {
        let (dir, root) = site();
        // A junction on Windows needs no privilege; a symlink elsewhere
        #[cfg(windows)]
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(root.join("out"))
            .arg(dir.path())
            .output()
            .is_ok_and(|o| o.status.success());
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(dir.path(), root.join("out")).is_ok();
        if made {
            assert_eq!(resolve(&root, "out/secret.txt"), Err(PageError::Refused));
        }
    }

    #[tokio::test]
    async fn a_wrong_token_or_another_agent_s_token_opens_nothing() {
        let (dir, _) = site();
        let writer = page_token(SECRET, "writer");
        assert_eq!(
            get(dir.path(), "writer", "0".repeat(32).as_str(), "").status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            get(dir.path(), "writer", "", "").status(),
            StatusCode::NOT_FOUND
        );
        // The writer's token doesn't open the reviewer's pages
        assert_eq!(
            get(dir.path(), "reviewer", &writer, "").status(),
            StatusCode::NOT_FOUND
        );
        assert_ne!(page_token(SECRET, "writer"), page_token(SECRET, "reviewer"));
        // Another Nandi's secret makes other tokens
        assert_ne!(page_token("other-secret", "writer"), writer);
        // An agent ID that isn't one is refused before the folder
        let token = page_token(SECRET, "../writer");
        assert_eq!(
            get(dir.path(), "../writer", &token, "").status(),
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn pages_are_read_only() {
        let (dir, _) = site();
        let base = dir.path().to_path_buf();
        let response = respond(
            SECRET,
            move |id| Ok(base.join(id).join(FOLDER)),
            &Method::POST,
            "writer",
            &page_token(SECRET, "writer"),
            "",
            Load::Top,
        );
        assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
    }

    #[tokio::test]
    async fn every_answer_carries_the_strict_policy() {
        let (dir, _) = site();
        let token = page_token(SECRET, "writer");
        for response in [
            get(dir.path(), "writer", &token, ""),
            get(dir.path(), "writer", "wrong", ""),
            get(dir.path(), "writer", &token, "../x"),
        ] {
            let headers = response.headers();
            assert_eq!(headers[header::CONTENT_SECURITY_POLICY], CSP);
            assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
            assert_eq!(headers[header::REFERRER_POLICY], "no-referrer");
        }
        // Its own origin, and nothing reaches out
        for directive in [
            "sandbox allow-scripts",
            "default-src 'none'",
            "connect-src 'none'",
            "form-action 'none'",
            "frame-ancestors 'none'",
            "base-uri 'none'",
            "object-src 'none'",
        ] {
            assert!(CSP.contains(directive), "{directive}");
        }
        assert!(!CSP.contains('*') && !CSP.contains("http"));
    }

    #[test]
    fn only_the_agent_s_own_pages_count_as_its_own() {
        let token = page_token(SECRET, "writer");
        let own = format!("http://127.0.0.1:4100/pages/writer/{token}/charts/a.svg");
        assert_eq!(
            own_page_on(SECRET, 4100, "writer", &own).as_deref(),
            Some("charts/a.svg")
        );
        let localhost = format!("http://localhost:4100/pages/writer/{token}/");
        assert_eq!(
            own_page_on(SECRET, 4100, "writer", &localhost).as_deref(),
            Some("")
        );
        for other in [
            // Another agent asking for the writer's pages
            (own.as_str(), "reviewer"),
            // Nandi's own API and frontend
            ("http://127.0.0.1:4100/api/rpc/list_agents", "writer"),
            ("http://127.0.0.1:4100/", "writer"),
            // Another port or host on the computer
            (&own.replace("4100", "3000"), "writer"),
            (&own.replace("127.0.0.1", "10.0.0.5"), "writer"),
            (&own.replace("http://", "https://"), "writer"),
            (&own.replace("http://", "http://user:pw@"), "writer"),
            // A wrong token
            (
                "http://127.0.0.1:4100/pages/writer/00000000000000000000000000000000/",
                "writer",
            ),
        ] {
            assert_eq!(
                own_page_on(SECRET, 4100, other.1, other.0),
                None,
                "{other:?}"
            );
        }
    }

    #[test]
    fn show_page_gives_the_address_of_a_page_that_exists() {
        let (_dir, root) = site();
        let url_of = |path: &str| Some(format!("http://127.0.0.1:4100/pages/writer/t/{path}"));
        let shown = show("writer", &root, url_of, &serde_json::json!({}), true);
        assert!(!shown.is_error, "{}", shown.result);
        let value: serde_json::Value = serde_json::from_str(&shown.result).unwrap();
        assert_eq!(
            value["url"],
            "http://127.0.0.1:4100/pages/writer/t/index.html"
        );
        assert!(value["next"].as_str().unwrap().contains("browser_navigate"));
        let link = show(
            "writer",
            &root,
            url_of,
            &serde_json::json!({ "path": "pages/charts/a.svg" }),
            false,
        );
        assert!(link.result.contains("charts/a.svg") && link.result.contains("link"));
        for (path, why) in [("../secret.txt", "isn't a page"), ("nope.html", "Write it")] {
            let refused = show(
                "writer",
                &root,
                url_of,
                &serde_json::json!({ "path": path }),
                true,
            );
            assert!(
                refused.is_error && refused.result.contains(why),
                "{path}: {}",
                refused.result
            );
        }
        let offline = show("writer", &root, |_| None, &serde_json::json!({}), true);
        assert!(offline.is_error && offline.result.contains("web server"));
        assert!(spec().description.contains("pages/"));
        assert!(spec().description.contains("include_plotlyjs"));
    }

    #[test]
    fn the_web_path_splits_into_agent_token_and_page() {
        let token = page_token(SECRET, "writer");
        let response = serve_path(SECRET, &Method::GET, "/pages/writer", Load::Top);
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let response = serve_path(
            SECRET,
            &Method::GET,
            &format!("/pages/writer/{token}x/"),
            Load::Top,
        );
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn how_a_page_is_loaded_comes_from_the_browser_and_the_frame_query() {
        assert_eq!(Load::of(Some("document"), None), Load::Top);
        assert_eq!(Load::of(None, None), Load::Top);
        assert_eq!(Load::of(Some("iframe"), None), Load::Framed);
        assert_eq!(Load::of(Some("Frame"), None), Load::Framed);
        assert_eq!(Load::of(None, Some(FRAME_QUERY)), Load::Framed);
        assert_eq!(
            Load::of(Some("document"), Some("a=1&nandi-frame")),
            Load::Framed
        );
        assert_eq!(Load::of(Some("script"), None), Load::Resource);
        assert_eq!(
            Load::of(Some("image"), Some("nandi-frame-x")),
            Load::Resource
        );
    }

    /// A page opened in a tab is framed by Nandi's wrapper, which lets its
    /// frame go to this server only; the frame gets the page itself
    #[tokio::test]
    async fn a_tab_gets_the_wrapper_and_its_frame_gets_the_page() {
        let (dir, _) = site();
        let token = page_token(SECRET, "writer");
        let top = load(dir.path(), "writer", &token, "", Load::Top);
        assert_eq!(top.status(), StatusCode::OK);
        assert_eq!(top.headers()[header::CONTENT_SECURITY_POLICY], WRAPPER_CSP);
        assert_eq!(top.headers()[header::X_FRAME_OPTIONS], "DENY");
        assert_eq!(
            top.headers()[header::CONTENT_TYPE],
            "text/html; charset=utf-8"
        );
        let html = body(top).await;
        let frame = format!(
            "<iframe src=\"/pages/writer/{token}/?nandi-frame\" sandbox=\"allow-scripts\""
        );
        assert!(html.contains(&frame), "{html}");
        assert!(!html.contains("Results"), "the page itself isn't inlined");
        // An SVG opened in a tab is a document too
        let svg = load(dir.path(), "writer", &token, "charts/a.svg", Load::Top);
        assert_eq!(svg.headers()[header::CONTENT_SECURITY_POLICY], WRAPPER_CSP);
        // Other files in a tab are served as they are, with the strict policy
        let json = load(dir.path(), "writer", &token, "data.json", Load::Top);
        assert_eq!(json.headers()[header::CONTENT_SECURITY_POLICY], CSP);
        assert_eq!(body(json).await, "{}");
        // The frame gets the page, framed by this server only
        let framed = load(dir.path(), "writer", &token, "", Load::Framed);
        assert_eq!(
            framed.headers()[header::CONTENT_SECURITY_POLICY],
            FRAMED_CSP
        );
        assert_eq!(framed.headers()[header::X_FRAME_OPTIONS], "SAMEORIGIN");
        assert_eq!(body(framed).await, "<h1>Results</h1>");
        // A wrong token still opens nothing, in a tab too
        let wrong = load(dir.path(), "writer", "wrong", "", Load::Top);
        assert_eq!(wrong.status(), StatusCode::NOT_FOUND);
        assert_eq!(wrong.headers()[header::CONTENT_SECURITY_POLICY], CSP);
    }

    #[test]
    fn the_wrapper_frames_without_popups_or_top_navigation() {
        assert!(WRAPPER_CSP.contains("frame-src 'self'"));
        assert!(WRAPPER_CSP.contains("default-src 'none'"));
        assert!(WRAPPER_CSP.contains("frame-ancestors 'none'"));
        assert!(!WRAPPER_CSP.contains("script-src"));
        for policy in [CSP, FRAMED_CSP] {
            assert!(!policy.contains("allow-popups"), "{policy}");
            assert!(!policy.contains("allow-top-navigation"), "{policy}");
            assert!(!policy.contains("allow-same-origin"), "{policy}");
        }
        assert!(FRAMED_CSP.contains("frame-ancestors 'self'"));
        let html = wrapper("/pages/a/t/x\"><script>.html?nandi-frame");
        assert!(html.contains("sandbox=\"allow-scripts\""));
        assert!(!html.contains("<script>"));
        assert!(!html.contains("allow-popups") && !html.contains("allow-top-navigation"));
    }
}
