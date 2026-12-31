//! `browser_fill_login {site}`: the browser signs in with a password saved
//! in the Lock box. The agent names the site; Nandi reads the page's
//! address, asks the Lock box (`lock_box::sign_in`: the page must be that
//! site, the box unlocked, and the person allows it), and types the
//! username and password into the page's fields itself. The model never
//! sees either value: the result says only that it filled, or why not.
//!
//! The fill runs in the page as one function that first checks the page
//! is still on the origin the Lock box allowed, so a page that moved while
//! the person was asked gets nothing.
//!
//! A site behind HTTP basic auth shows the browser's own sign-in popup, not
//! a form. The same tool answers it ([`SignInUse::HttpBasic`]): a hidden
//! script lets the browser answer that one https origin's challenge (never
//! a proxy's) and opens the page again.

use serde_json::{json, Value};
use zeroize::Zeroizing;

use crate::llm::ToolSpec;

/// The tool's name, beside Playwright's `browser_*` tools
pub const TOOL: &str = "browser_fill_login";

/// A saved login, opened for one fill. Wiped from memory when dropped;
/// never printed.
pub struct Login {
    pub username: Zeroizing<String>,
    pub password: Zeroizing<String>,
}

impl std::fmt::Debug for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Login([hidden])")
    }
}

/// What a login is for: a sign-in form on the page, or the browser's own
/// popup for HTTP basic auth
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignInUse {
    Form,
    HttpBasic,
}

/// What the browser asks the Lock box for a fill (`lock_box::sign_in`)
#[async_trait::async_trait]
pub trait SignIn: Send + Sync {
    /// The login saved for `site`, if `agent` may use it for `purpose` on
    /// the page at `page` now. May wait for the person.
    async fn login(
        &self,
        agent: &str,
        site: &str,
        page: &reqwest::Url,
        purpose: SignInUse,
    ) -> Result<Login, String>;
}

pub fn spec() -> ToolSpec {
    ToolSpec {
        name: TOOL.to_string(),
        description: "Sign in with a password the person saved in Nandi's Lock box. It handles a sign-in form \
            and the browser's own sign-in popup (a site that asks for an HTTP sign-in). For a form, open the \
            site's sign-in page first, then call this with the site's name: Nandi types the username and \
            password into the page's fields, and you press the page's sign-in button. For the popup, open the \
            site, then call this: Nandi answers it and opens the page again. You never see them. The person \
            may be asked first. It works only on the saved site itself, over https."
            .to_string(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "site": {
                    "type": "string",
                    "description": "The site's name, e.g. github.com"
                }
            },
            "required": ["site"],
            "additionalProperties": false
        }),
    }
}

/// The site the agent named
pub fn site_of(args: &Value) -> Option<&str> {
    args["site"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// What happened on the page
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filled {
    /// The username and the password
    Both,
    /// The password; no username field was found (or none is saved)
    PasswordOnly,
    /// The page left the allowed site before the fill: nothing typed
    Moved,
    /// No password field on the page: nothing typed
    NoPasswordField,
}

impl Filled {
    /// From the function's answer, as Playwright reports it
    pub fn of(reply: &str) -> Option<Self> {
        // The longest marker first: one is the start of another
        [
            ("nandi-fill:password-only", Self::PasswordOnly),
            ("nandi-fill:both", Self::Both),
            ("nandi-fill:moved", Self::Moved),
            ("nandi-fill:no-password-field", Self::NoPasswordField),
        ]
        .into_iter()
        .find(|(marker, _)| reply.contains(marker))
        .map(|(_, filled)| filled)
    }

    /// What the agent reads: never a value
    pub fn message(self, site: &str) -> (String, bool) {
        match self {
            Self::Both => (
                format!("Filled the username and password on {site}. Press the page's sign-in button next."),
                false,
            ),
            Self::PasswordOnly => (
                format!(
                    "Filled the password on {site}; the page had no username field to fill. Press the page's sign-in button next."
                ),
                false,
            ),
            Self::Moved => (
                format!("Nothing was filled: the page is no longer {site}. Open its sign-in page and try again."),
                true,
            ),
            Self::NoPasswordField => (
                format!("Nothing was filled: this page of {site} has no password field. Open its sign-in page first."),
                true,
            ),
        }
    }
}

/// Whether the page may hold the password after a fill that answered
/// `filled`: anything but a clear "nothing typed" (an unclear answer may
/// have come after the typing)
pub fn may_have_typed(filled: &Result<Filled, String>) -> bool {
    !matches!(filled, Ok(Filled::Moved | Filled::NoPasswordField))
}

/// The function the page runs: only on `origin`, it types `login` into
/// the first password field and the username field before it (or the one
/// marked `autocomplete="username"`), the way a person typing would look
/// to the page (input and change events). The values are JSON string
/// literals, so nothing in them can break out.
pub fn script(origin: &str, login: &Login) -> Zeroizing<String> {
    let quote = |text: &str| serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_string());
    Zeroizing::new(format!(
        r#"() => {{
  const origin = {origin}, user = {user}, pass = {pass};
  if (location.origin !== origin) return 'nandi-fill:moved';
  const usable = e => !e.disabled && !e.readOnly && e.getClientRects().length > 0;
  const fields = [...document.querySelectorAll('input')].filter(usable);
  const password = fields.find(e => e.type === 'password');
  if (!password) return 'nandi-fill:no-password-field';
  const named = fields.find(e => (e.autocomplete || '').split(' ').includes('username'));
  const before = fields.slice(0, fields.indexOf(password)).filter(e => ['text', 'email', 'tel'].includes(e.type));
  const username = named || before[before.length - 1];
  const type = (field, value) => {{
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
    field.focus();
    setter.call(field, value);
    field.dispatchEvent(new Event('input', {{ bubbles: true }}));
    field.dispatchEvent(new Event('change', {{ bubbles: true }}));
  }};
  const both = !!(username && user);
  if (both) type(username, user);
  type(password, pass);
  return both ? 'nandi-fill:both' : 'nandi-fill:password-only';
}}"#,
        origin = quote(origin),
        user = quote(&login.username),
        pass = quote(&login.password),
    ))
}

/// What the agent reads when a site's page answered 401 on opening
pub const CHALLENGE_HINT: &str =
    "\nThis site asks for an HTTP sign-in: call browser_fill_login with its site.";

/// Whether the browser's request list (`browser_network_requests`) shows
/// that the last request for `url` (the page just opened) answered 401
pub fn answered_401(requests: &str, url: &str) -> bool {
    let Some(wanted) = same_page_key(url) else {
        return false;
    };
    let status = requests
        .lines()
        .filter_map(|line| {
            let (before, after) = line.split_once(" => [")?;
            let address = before.split_whitespace().last()?;
            (same_page_key(address)? == wanted).then(|| after.split(']').next().unwrap_or(""))
        })
        .next_back();
    status == Some("401")
}

/// An address as one page: no fragment, the path normalised
fn same_page_key(url: &str) -> Option<String> {
    let mut url = reqwest::Url::parse(url.trim()).ok()?;
    url.set_fragment(None);
    Some(url.to_string())
}

/// How the browser signs in, and on which address: the sign-in form of the
/// page it shows, or the answer to the site's HTTP popup on the page that
/// asked for it. Pure, so the decision is tested without a browser.
///
/// - `current`: the page the browser shows (none when it can't be read)
/// - `challenged`: the page Nandi last opened for the agent, if it answered 401
/// - `remembered`: the page Nandi last saw
pub fn plan(
    site: &str,
    current: Option<&reqwest::Url>,
    challenged: Option<&str>,
    remembered: Option<&str>,
) -> Result<(SignInUse, reqwest::Url), String> {
    use crate::services::domain::lock_box::{normalize_bound_host, page_is_site};
    let site_name = normalize_bound_host(site).ok();
    let on_site = |url: &reqwest::Url| {
        site_name
            .as_deref()
            .is_some_and(|name| page_is_site(name, url))
    };
    let shown_on_site = current.is_some_and(on_site);
    let no_page = current.is_none_or(|url| !matches!(url.scheme(), "http" | "https"));
    let challenge_here = challenged
        .and_then(same_page_key)
        .zip(current.and_then(|url| same_page_key(url.as_str())))
        .is_some_and(|(asked, shown)| asked == shown);
    let basic = challenge_here || (!shown_on_site && (challenged.is_some() || no_page));
    if !basic {
        return match current {
            Some(page) => Ok((SignInUse::Form, page.clone())),
            None => Err("No page is open: open the site's sign-in page first".to_string()),
        };
    }
    let target = challenged
        .map(str::to_string)
        .or_else(|| {
            remembered
                .and_then(|url| reqwest::Url::parse(url).ok())
                .filter(on_site)
                .map(|url| url.to_string())
        })
        .or_else(|| {
            site_name
                .as_deref()
                .filter(|name| !name.starts_with("*."))
                .map(|name| format!("https://{name}/"))
        })
        .ok_or_else(|| format!("Open a page of {site} first, then sign in"))?;
    let target =
        reqwest::Url::parse(&target).map_err(|_| format!("'{target}' isn't a web address"))?;
    if !on_site(&target) {
        return Err(format!(
            "Nandi answers an HTTP sign-in only on {site} itself, over https: this page is {target}"
        ));
    }
    Ok((SignInUse::HttpBasic, target))
}

/// The `### Result` block of an MCP reply (up to the next `### ` heading).
/// A reply with no headings at all is the bare result; one with headings but
/// no result block has none.
fn result_block(reply: &str) -> Option<&str> {
    const HEADING: &str = "### ";
    let has_heading = |text: &str| {
        text.starts_with(HEADING)
            || text.contains(
                "
### ",
            )
    };
    let Some(start) = reply.find("### Result") else {
        return (!has_heading(reply)).then_some(reply);
    };
    let block = &reply[start + "### Result".len()..];
    Some(
        block
            .find(
                "
### ",
            )
            .map_or(block, |end| &block[..end]),
    )
}

/// What happened when the browser opened the page with the login ready
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answered {
    /// The page opened and didn't ask again
    Done,
    /// The site answered 401 again: it doesn't accept the saved login
    Rejected,
    /// The page ended up off the site: nothing more was sent
    Moved,
    /// The page didn't open
    Failed,
}

impl Answered {
    /// From the script's answer, as Playwright reports it: the result is a
    /// quoted string (the echoed code holds the markers in single quotes,
    /// which never match). Only the `### Result` block is read: a page
    /// snapshot in the same reply can hold any text, a marker too.
    pub fn of(reply: &str) -> Option<Self> {
        let reply = result_block(reply)?;
        [
            ("\"nandi-basic:ok\"", Self::Done),
            ("\"nandi-basic:rejected\"", Self::Rejected),
            ("\"nandi-basic:moved\"", Self::Moved),
            ("\"nandi-basic:failed\"", Self::Failed),
        ]
        .into_iter()
        .find(|(marker, _)| reply.contains(marker))
        .map(|(_, answered)| answered)
    }

    /// What the agent reads: never a value
    pub fn message(self, site: &str) -> (String, bool) {
        match self {
            Self::Done => (
                format!("Answered {site}'s HTTP sign-in and opened the page again. Take a browser_snapshot to see it."),
                false,
            ),
            Self::Rejected => (
                format!("{site} didn't accept the saved login. Tell the person: it may have changed, and they can update it in the Lock box."),
                true,
            ),
            Self::Moved => (
                format!("The page left {site} after sign-in, so nothing more was sent. Open the site again."),
                true,
            ),
            Self::Failed => (
                format!("{site} didn't open, so Nandi couldn't sign in. Try opening it again."),
                true,
            ),
        }
    }
}

/// The script the hidden `browser_run_code_unsafe` runs: lets the browser
/// answer the HTTP sign-in of `origin` (the site's https origin) with
/// `login` while it opens `target` again. The page never sees the login.
///
/// Playwright's `setHTTPCredentials` isn't used: whether the pinned release
/// restricts it to one origin couldn't be confirmed, and without that it
/// would answer any site the page reaches. Chrome's own protocol answers
/// each challenge here, and only one that comes from the server (never a
/// proxy), is Basic and names exactly `origin`. It answers once (a wrong
/// login is cancelled, never retried), and the interception is off again
/// before the script ends. Values are JSON string literals, so nothing in
/// them can break out.
pub fn basic_script(origin: &str, target: &str, login: &Login) -> Zeroizing<String> {
    let quote = |text: &str| serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_string());
    Zeroizing::new(format!(
        r#"async (page) => {{
  const origin = {origin}, target = {target}, user = {user}, pass = {pass};
  let answered = false;
  const session = await page.context().newCDPSession(page);
  session.on('Fetch.requestPaused', e => {{
    session.send('Fetch.continueRequest', {{ requestId: e.requestId }}).catch(() => {{}});
  }});
  session.on('Fetch.authRequired', e => {{
    const c = e.authChallenge || {{}};
    const mine = c.source === 'Server' && String(c.scheme).toLowerCase() === 'basic' && c.origin === origin;
    let response = {{ response: 'Default' }};
    if (mine) {{
      response = answered ? {{ response: 'CancelAuth' }} : {{ response: 'ProvideCredentials', username: user, password: pass }};
      answered = true;
    }}
    session.send('Fetch.continueWithAuth', {{ requestId: e.requestId, authChallengeResponse: response }}).catch(() => {{}});
  }});
  let status = -1;
  try {{
    await session.send('Fetch.enable', {{ handleAuthRequests: true, patterns: [{{ urlPattern: '*' }}] }});
    const reply = await page.goto(target, {{ waitUntil: 'domcontentloaded' }});
    status = reply ? reply.status() : 0;
  }} catch (_) {{
    status = -1;
  }} finally {{
    await session.send('Fetch.disable').catch(() => {{}});
    await session.detach().catch(() => {{}});
  }}
  if (status === -1) return 'nandi-basic:failed';
  if (new URL(page.url()).origin !== origin) return 'nandi-basic:moved';
  return status === 401 ? 'nandi-basic:rejected' : 'nandi-basic:ok';
}}"#,
        origin = quote(origin),
        target = quote(target),
        user = quote(&login.username),
        pass = quote(&login.password),
    ))
}

/// Whether a page shows a filled password where a screenshot would catch it
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shown {
    /// Nowhere a screenshot would show it
    Hidden,
    /// As text: a field that isn't a password field, or the page's text
    Visible,
    /// The page left the origin the password was filled on before the check
    Moved,
}

impl Shown {
    /// From the check's answer, as Playwright reports it
    pub fn of(reply: &str) -> Option<Self> {
        [
            ("nandi-shown:no", Self::Hidden),
            ("nandi-shown:yes", Self::Visible),
            ("nandi-shown:moved", Self::Moved),
        ]
        .into_iter()
        .find(|(marker, _)| reply.contains(marker))
        .map(|(_, shown)| shown)
    }
}

/// The check the page runs before a screenshot, only on `origin` (where
/// `passwords` were filled): whether any of them shows as text in a field
/// that isn't a password field, in the page's visible text, or in a
/// same-origin frame. It answers yes or no, never a value. The values are
/// JSON string literals, and strict mode keeps the page's own scripts from
/// reading this function's source through `caller`. A page could still
/// draw a password into a canvas or an image: out of scope.
pub fn shown_script(origin: &str, passwords: &[&str]) -> Zeroizing<String> {
    let quote = |text: &str| serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_string());
    // The page's text collapses runs of spaces
    let mut forms: Vec<Zeroizing<String>> = Vec::new();
    for password in passwords {
        for form in [
            password.to_string(),
            password.split_whitespace().collect::<Vec<_>>().join(" "),
        ] {
            let form = Zeroizing::new(form);
            if !form.is_empty() && !forms.contains(&form) {
                forms.push(form);
            }
        }
    }
    let secrets = Zeroizing::new(
        forms
            .iter()
            .map(|form| quote(form))
            .collect::<Vec<_>>()
            .join(", "),
    );
    Zeroizing::new(format!(
        r#"() => {{
  'use strict';
  const origin = {origin}, secrets = [{secrets}];
  if (location.origin !== origin) return 'nandi-shown:moved';
  const shows = text => typeof text === 'string' && secrets.some(s => text.includes(s));
  const look = doc => {{
    for (const e of doc.querySelectorAll('input, textarea')) {{
      if (e.type !== 'password' && e.type !== 'hidden' && shows(e.value)) return true;
    }}
    if (doc.body && shows(doc.body.innerText)) return true;
    for (const frame of doc.querySelectorAll('iframe, frame')) {{
      let inner = null;
      try {{ inner = frame.contentDocument; }} catch (_) {{}}
      if (inner && look(inner)) return true;
    }}
    return false;
  }};
  return look(document) ? 'nandi-shown:yes' : 'nandi-shown:no';
}}"#,
        origin = quote(origin),
        secrets = secrets.as_str(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn login(user: &str, pass: &str) -> Login {
        Login {
            username: Zeroizing::new(user.into()),
            password: Zeroizing::new(pass.into()),
        }
    }

    #[test]
    fn the_values_go_in_as_string_literals_that_can_t_break_out() {
        let text = script(
            "https://github.com",
            &login("ada", "p'w\"}); alert(1); ({\n"),
        );
        assert!(text.contains(r#"user = "ada""#), "{}", *text);
        assert!(
            text.contains(r#"pass = "p'w\"}); alert(1); ({\n""#),
            "{}",
            *text
        );
        assert!(text.contains(r#"origin = "https://github.com""#));
    }

    #[test]
    fn the_page_s_answer_reads_and_the_agent_never_gets_a_value() {
        assert_eq!(
            Filled::of("### Result\n\"nandi-fill:both\""),
            Some(Filled::Both)
        );
        assert_eq!(
            Filled::of("\"nandi-fill:password-only\""),
            Some(Filled::PasswordOnly)
        );
        assert_eq!(Filled::of("\"nandi-fill:moved\""), Some(Filled::Moved));
        assert_eq!(
            Filled::of("\"nandi-fill:no-password-field\""),
            Some(Filled::NoPasswordField)
        );
        assert_eq!(Filled::of("Error: boom"), None);
        let (text, is_error) = Filled::Both.message("github.com");
        assert!(!is_error && text.contains("github.com"));
        assert!(Filled::Moved.message("github.com").1);
        assert!(format!("{:?}", login("ada", "secret")).contains("[hidden]"));
    }

    #[test]
    fn the_password_is_hidden_unless_surely_nothing_was_typed() {
        assert!(may_have_typed(&Ok(Filled::Both)));
        assert!(may_have_typed(&Ok(Filled::PasswordOnly)));
        assert!(may_have_typed(&Err("timed out".to_string())));
        assert!(!may_have_typed(&Ok(Filled::Moved)));
        assert!(!may_have_typed(&Ok(Filled::NoPasswordField)));
    }

    #[test]
    fn the_shown_check_carries_the_passwords_as_literals_and_answers_yes_or_no() {
        let text = shown_script("https://github.com", &["p'w\"}); x(", "a  b"]);
        assert!(
            text.contains(r#"origin = "https://github.com""#),
            "{}",
            *text
        );
        assert!(text.contains(r#""p'w\"}); x(""#), "{}", *text);
        assert!(
            text.contains(r#""a  b", "a b""#),
            "spaces collapsed too: {}",
            *text
        );
        assert!(text.contains("'use strict'"));
        assert_eq!(
            Shown::of("### Result\n\"nandi-shown:no\""),
            Some(Shown::Hidden)
        );
        assert_eq!(Shown::of("\"nandi-shown:yes\""), Some(Shown::Visible));
        assert_eq!(Shown::of("\"nandi-shown:moved\""), Some(Shown::Moved));
        assert_eq!(Shown::of("Error: boom"), None);
    }

    #[test]
    fn the_agent_names_a_site() {
        assert_eq!(
            site_of(&json!({"site": " github.com "})),
            Some("github.com")
        );
        assert_eq!(site_of(&json!({"site": ""})), None);
        assert_eq!(site_of(&json!({})), None);
        assert_eq!(spec().input_schema["required"][0], "site");
        assert!(spec().description.contains("HTTP sign-in"));
    }

    #[test]
    fn the_basic_script_carries_the_values_as_literals_and_pins_the_origin() {
        let text = basic_script(
            "https://wiki.corp.example",
            "https://wiki.corp.example/a?b=1",
            &login("ada", "p'w\"}); </script>\\\n"),
        );
        assert!(text.contains(r#"origin = "https://wiki.corp.example""#));
        assert!(text.contains(r#"user = "ada""#), "{}", *text);
        assert!(
            text.contains(r#"pass = "p'w\"}); </script>\\\n""#),
            "{}",
            *text
        );
        // Only the site's own Basic challenge is answered, never a proxy's
        assert!(text.contains("c.source === 'Server'"));
        assert!(text.contains("c.origin === origin"));
        assert!(text.contains("{ response: 'Default' }"));
        assert!(text.contains("Fetch.disable"));
        assert!(!text.contains("setHTTPCredentials"));
    }

    #[test]
    fn the_basic_answer_reads_and_the_agent_never_gets_a_value() {
        assert_eq!(
            Answered::of("### Result\n\"nandi-basic:ok\""),
            Some(Answered::Done)
        );
        assert_eq!(
            Answered::of("\"nandi-basic:rejected\""),
            Some(Answered::Rejected)
        );
        assert_eq!(Answered::of("\"nandi-basic:moved\""), Some(Answered::Moved));
        assert_eq!(
            Answered::of("\"nandi-basic:failed\""),
            Some(Answered::Failed)
        );
        // A page snapshot in the reply is not the script's answer
        let snapshot = "### Page
- Page URL: https://wiki.corp.example/
### Snapshot
- text: \"nandi-basic:ok\"
### Result
\"nandi-basic:rejected\"
### Ran Playwright code
```js
return \"nandi-basic:ok\"
```";
        assert_eq!(Answered::of(snapshot), Some(Answered::Rejected));
        assert_eq!(
            Answered::of(
                "### Snapshot
- text: \"nandi-basic:ok\"
### Result
Error: boom"
            ),
            None
        );
        assert_eq!(
            Answered::of(
                "### Snapshot
- text: \"nandi-basic:ok\""
            ),
            None,
            "no result block, no answer"
        );
        // The echoed code names the markers in single quotes: no answer
        assert_eq!(Answered::of("return 'nandi-basic:ok';"), None);
        assert_eq!(Answered::of("Error: boom"), None);
        assert!(!Answered::Done.message("wiki.corp.example").1);
        assert!(Answered::Rejected.message("wiki.corp.example").1);
    }

    #[test]
    fn a_401_is_read_from_the_request_list() {
        let requests = "1. [GET] https://wiki.corp.example/ => [401] Unauthorized\n2. [GET] https://wiki.corp.example/x.js => [200] OK";
        assert!(answered_401(requests, "https://wiki.corp.example"));
        assert!(answered_401(requests, "https://wiki.corp.example/#top"));
        assert!(!answered_401(requests, "https://wiki.corp.example/x.js"));
        assert!(!answered_401(requests, "https://other.example/"));
        let later = "1. [GET] https://a.example/ => [401] Unauthorized\n2. [GET] https://a.example/ => [200] OK";
        assert!(!answered_401(later, "https://a.example/"));
    }

    fn url(text: &str) -> reqwest::Url {
        reqwest::Url::parse(text).unwrap()
    }

    #[test]
    fn a_page_of_the_site_is_a_form_and_a_challenged_one_is_the_popup() {
        let wiki = url("https://wiki.corp.example/login");
        let (way, page) = plan("wiki.corp.example", Some(&wiki), None, None).unwrap();
        assert_eq!((way, page), (SignInUse::Form, wiki.clone()));
        let home = url("https://wiki.corp.example/");
        let (way, page) = plan(
            "wiki.corp.example",
            Some(&home),
            Some("https://wiki.corp.example/"),
            None,
        )
        .unwrap();
        assert_eq!((way, page), (SignInUse::HttpBasic, home));
        // The page moved on from the challenged one: a form again
        let (way, _) = plan(
            "wiki.corp.example",
            Some(&wiki),
            Some("https://wiki.corp.example/"),
            None,
        )
        .unwrap();
        assert_eq!(way, SignInUse::Form);
    }

    #[test]
    fn a_blank_page_or_a_challenged_page_off_the_site_opens_the_site_s_page() {
        let blank = url("about:blank");
        let (way, page) = plan("wiki.corp.example", Some(&blank), None, None).unwrap();
        assert_eq!(
            (way, page.as_str()),
            (SignInUse::HttpBasic, "https://wiki.corp.example/")
        );
        let (_, page) = plan(
            "wiki.corp.example",
            None,
            None,
            Some("https://wiki.corp.example/docs"),
        )
        .unwrap();
        assert_eq!(page.as_str(), "https://wiki.corp.example/docs");
        let chrome_error = url("chrome-error://chromewebdata/");
        let (_, page) = plan(
            "wiki.corp.example",
            Some(&chrome_error),
            Some("https://wiki.corp.example/a"),
            None,
        )
        .unwrap();
        assert_eq!(page.as_str(), "https://wiki.corp.example/a");
    }

    #[test]
    fn a_page_of_another_site_is_left_to_the_lock_box_to_refuse() {
        let other = url("https://other.example/");
        let (way, page) = plan("wiki.corp.example", Some(&other), None, None).unwrap();
        assert_eq!((way, page), (SignInUse::Form, other));
    }

    #[test]
    fn the_popup_is_answered_only_over_https_on_the_site_itself() {
        let blank = url("about:blank");
        for target in ["http://wiki.corp.example/", "https://evil.example/"] {
            assert!(
                plan("wiki.corp.example", Some(&blank), Some(target), None).is_err(),
                "{target}"
            );
        }
        // A `*.` login names no page to open
        assert!(plan("*.corp.example", Some(&blank), None, None).is_err());
        let (way, page) = plan(
            "*.corp.example",
            Some(&blank),
            None,
            Some("https://a.corp.example/"),
        )
        .unwrap();
        assert_eq!(
            (way, page.as_str()),
            (SignInUse::HttpBasic, "https://a.corp.example/")
        );
    }
}
