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

/// What the browser asks the Lock box for a fill (`lock_box::sign_in`)
#[async_trait::async_trait]
pub trait SignIn: Send + Sync {
    /// The login saved for `site`, if `agent` may fill it on the page at
    /// `page` now. May wait for the person.
    async fn login(&self, agent: &str, site: &str, page: &reqwest::Url) -> Result<Login, String>;
}

pub fn spec() -> ToolSpec {
    ToolSpec {
        name: TOOL.to_string(),
        description: "Sign in with a password the person saved in Nandi's Lock box. Open the site's sign-in \
            page first, then call this with the site's name: Nandi types the username and password into the \
            page's fields. You never see them. The person may be asked first. Then press the page's sign-in \
            button. It works only on the saved site itself, over https."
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
    fn the_agent_names_a_site() {
        assert_eq!(
            site_of(&json!({"site": " github.com "})),
            Some("github.com")
        );
        assert_eq!(site_of(&json!({"site": ""})), None);
        assert_eq!(site_of(&json!({})), None);
        assert_eq!(spec().input_schema["required"][0], "site");
    }
}
