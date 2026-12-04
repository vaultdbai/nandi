//! What one browser hides in its replies before the agent reads them: the
//! secrets it types (each shown as `[NAME]`) and every password
//! `browser_fill_login` typed into its pages (`[LOCK_BOX_PASSWORD]`).
//!
//! A page shows a typed value back in many places: a snapshot lists each
//! field's value, a console line or a request may repeat it. So each value
//! is hidden in the forms a reply can carry it in: as typed, with its
//! spaces collapsed (how a snapshot shows text), JSON-escaped, YAML-quoted
//! (a snapshot's quoting), HTML-escaped, URL-encoded (a request's query
//! or form body) and base64. A value inside a longer encoded string (a
//! base64 `user:password`) can't be matched this way.
//!
//! The browser also writes text files into its output folder, which the
//! agent's work folder holds (a snapshot after each action, console logs):
//! [`OutputFiles`] hides the same values in them after each call.
//!
//! Memory only: the values are wiped when the browser stops or restarts
//! (its `Masks` drop with it). Never logged. A very short value (one to
//! three characters) also hides unrelated text that happens to match it:
//! hiding too much is safer than showing a password.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use zeroize::Zeroizing;

/// How a password the Lock box filled reads in a reply
pub const FILLED_PASSWORD: &str = "LOCK_BOX_PASSWORD";

/// The values one browser hides, each in every form a reply can show it
#[derive(Default)]
pub struct Masks {
    /// `(form, label)`, the longest form first
    forms: Vec<(Zeroizing<String>, String)>,
    /// The passwords the Lock box filled in this browser, by the origin
    /// of the page each went into
    filled: Vec<(String, Zeroizing<String>)>,
}

impl Masks {
    /// Hides the pilot's configured secrets, by name
    pub fn new(secrets: &HashMap<String, String>) -> Self {
        let mut masks = Self::default();
        for (name, value) in secrets {
            masks.add(value, &format!("[{name}]"));
        }
        masks
    }

    /// Whether the Lock box filled a password in this browser
    pub fn filled(&self) -> bool {
        !self.filled.is_empty()
    }

    /// The passwords filled on pages of `origin`
    pub fn filled_on(&self, origin: &str) -> Vec<&str> {
        self.filled
            .iter()
            .filter(|(on, _)| on == origin)
            .map(|(_, password)| password.as_str())
            .collect()
    }

    /// Hides `password`, typed into a page of `origin`, from now on
    pub fn add_filled(&mut self, origin: &str, password: &str) {
        self.add(password, &format!("[{FILLED_PASSWORD}]"));
        if !password.is_empty() {
            self.filled
                .push((origin.to_string(), Zeroizing::new(password.to_string())));
        }
    }

    fn add(&mut self, value: &str, label: &str) {
        for form in forms(value) {
            if !self.forms.iter().any(|(known, _)| *known == form) {
                self.forms.push((form, label.to_string()));
            }
        }
        // Longest first: an escaped form holds the plain one's pieces
        self.forms
            .sort_by_key(|(form, _)| std::cmp::Reverse(form.len()));
    }

    /// `content` with every form of every value replaced by its label, in
    /// one pass (a label is never searched again)
    pub fn apply(&self, content: String) -> String {
        if self.forms.is_empty() {
            return content;
        }
        let mut masked = String::with_capacity(content.len());
        let mut rest = content.as_str();
        while let Some(c) = rest.chars().next() {
            match self
                .forms
                .iter()
                .find(|(form, _)| rest.starts_with(form.as_str()))
            {
                Some((form, label)) => {
                    masked.push_str(label);
                    rest = &rest[form.len()..];
                }
                None => {
                    masked.push(c);
                    rest = &rest[c.len_utf8()..];
                }
            }
        }
        masked
    }
}

/// The text files a browser writes into its output folder. Playwright
/// hides the pilot's own secrets in them, not a filled password, so after
/// a fill each new or changed file is masked in place.
pub struct OutputFiles {
    dir: PathBuf,
    /// Each file as last checked: its size and when it changed
    checked: HashMap<PathBuf, (u64, Option<SystemTime>)>,
}

/// The files that hold text (screenshots and videos can't hold a value
/// the page renders as dots)
const TEXT_FILES: &[&str] = &["yml", "yaml", "log", "md", "txt", "json", "html", "csv"];

impl OutputFiles {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            checked: HashMap::new(),
        }
    }

    /// The folder the browser writes into
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Masks every text file written or changed since the last check
    pub fn scrub(&mut self, masks: &Masks) {
        if !masks.filled() {
            return;
        }
        let mut files = Vec::new();
        text_files(&self.dir, 0, &mut files);
        for path in files {
            let Ok(meta) = std::fs::metadata(&path) else {
                continue;
            };
            let stamp = (meta.len(), meta.modified().ok());
            if self.checked.get(&path) == Some(&stamp) {
                continue;
            }
            if let Ok(text) = std::fs::read_to_string(&path) {
                let text = Zeroizing::new(text);
                let masked = masks.apply(text.to_string());
                if masked != *text && std::fs::write(&path, &masked).is_err() {
                    // Not masked: never shown as checked, and never kept
                    let _ = std::fs::remove_file(&path);
                    continue;
                }
            }
            if let Ok(meta) = std::fs::metadata(&path) {
                self.checked
                    .insert(path, (meta.len(), meta.modified().ok()));
            }
        }
    }
}

/// The text files in `dir` and the folders in it, a few levels deep
fn text_files(dir: &Path, depth: usize, files: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        match entry.file_type() {
            Ok(kind) if kind.is_dir() && depth < 3 => text_files(&path, depth + 1, files),
            Ok(kind) if kind.is_file() => {
                let text = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| TEXT_FILES.contains(&e.to_ascii_lowercase().as_str()));
                if text {
                    files.push(path);
                }
            }
            _ => {}
        }
    }
}

/// The forms a reply can show `value` in. Empty values hide nothing.
fn forms(value: &str) -> Vec<Zeroizing<String>> {
    let collapsed = Zeroizing::new(value.split_whitespace().collect::<Vec<_>>().join(" "));
    let mut forms: Vec<Zeroizing<String>> = Vec::new();
    for base in [value, collapsed.as_str()] {
        for form in [
            base.to_string(),
            json_escaped(base),
            yaml_double_quoted(base),
            base.replace('\'', "''"),
            html_escaped(base, "&#39;"),
            html_escaped(base, "&#x27;"),
        ]
        .into_iter()
        .chain(url_encoded(base))
        .chain(base64_encoded(base))
        {
            let form = Zeroizing::new(form);
            if !form.is_empty() && !forms.contains(&form) {
                forms.push(form);
            }
        }
    }
    forms
}

/// The characters each common URL encoder leaves as they are, beside
/// letters and digits: RFC 3986, an HTML form, JavaScript's
/// `encodeURIComponent`
const URL_KEPT: &[&str] = &["-._~", "*-._", "!'()*-._~"];

/// Percent-encoded by each encoder, a space as `%20` or `+`, the hex in
/// upper and lower case
fn url_encoded(text: &str) -> Vec<String> {
    let mut forms = Vec::new();
    for kept in URL_KEPT {
        for space in ["%20", "+"] {
            for upper in [true, false] {
                let mut out = String::with_capacity(text.len() * 3);
                for byte in text.bytes() {
                    match byte {
                        b' ' => out.push_str(space),
                        b if b.is_ascii_alphanumeric() || kept.as_bytes().contains(&b) => {
                            out.push(b as char)
                        }
                        b if upper => out.push_str(&format!("%{b:02X}")),
                        b => out.push_str(&format!("%{b:02x}")),
                    }
                }
                forms.push(out);
            }
        }
    }
    forms
}

/// Base64, standard and URL-safe, with and without padding
fn base64_encoded(text: &str) -> Vec<String> {
    use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
    use base64::Engine;
    [STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD]
        .iter()
        .map(|engine| engine.encode(text))
        .collect()
}

/// Inside a JSON string (without its quotes)
fn json_escaped(text: &str) -> String {
    let quoted = Zeroizing::new(serde_json::to_string(text).unwrap_or_default());
    quoted
        .strip_prefix('"')
        .and_then(|q| q.strip_suffix('"'))
        .unwrap_or_default()
        .to_string()
}

/// Inside a double-quoted YAML string, as Playwright's snapshot writes it
fn yaml_double_quoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if ('\u{0}'..='\u{1f}').contains(&c) || ('\u{7f}'..='\u{9f}').contains(&c) => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

/// HTML-escaped, with `apostrophe` for `'`
fn html_escaped(text: &str, apostrophe: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str(apostrophe),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORIGIN: &str = "https://github.com";

    fn filled(password: &str) -> Masks {
        let mut masks = Masks::default();
        masks.add_filled(ORIGIN, password);
        masks
    }

    #[test]
    fn a_filled_password_never_reaches_a_snapshot() {
        let masks = filled("hunter2-xyz");
        let snapshot = "- textbox \"Email\" [ref=e5]: ada@example.com\n\
                        - textbox \"Password\" [active] [ref=e6]: hunter2-xyz"
            .to_string();
        let masked = masks.apply(snapshot);
        assert!(!masked.contains("hunter2"), "{masked}");
        assert!(masked.contains("textbox \"Password\" [active] [ref=e6]: [LOCK_BOX_PASSWORD]"));
        assert!(
            masked.contains("ada@example.com"),
            "the username isn't secret"
        );
    }

    #[test]
    fn every_escaped_form_is_hidden() {
        let password = "p\"w\\d 'x' <&>";
        let masks = filled(password);
        let replies = [
            // As typed (a console line)
            format!("log: {password}"),
            // A snapshot's YAML quoting, and a JSON body
            "- textbox \"Password\": \"p\\\"w\\\\d 'x' <&>\"".to_string(),
            format!(
                "{{\"password\":{}}}",
                serde_json::to_string(password).unwrap()
            ),
            // YAML single quotes, HTML
            "'p\"w\\d ''x'' <&>'".to_string(),
            "value=\"p&quot;w\\d &#39;x&#39; &lt;&amp;&gt;\"".to_string(),
            "value=\"p&quot;w\\d &#x27;x&#x27; &lt;&amp;&gt;\"".to_string(),
        ];
        for reply in replies {
            let masked = masks.apply(reply.clone());
            assert!(
                masked.contains("[LOCK_BOX_PASSWORD]"),
                "{reply} -> {masked}"
            );
            assert!(
                !masked.contains("w\\d") && !masked.contains("x'"),
                "{reply} -> {masked}"
            );
        }
    }

    #[test]
    fn a_snapshot_s_collapsed_spaces_and_control_characters_are_hidden() {
        let masks = filled("  two  spaces\tand tab ");
        let masked = masks.apply("- textbox \"Password\": two spaces and tab".to_string());
        assert_eq!(masked, "- textbox \"Password\": [LOCK_BOX_PASSWORD]");
        let masks = filled("bell\u{7}");
        let masked = masks.apply("- textbox: \"bell\\x07\"".to_string());
        assert_eq!(masked, "- textbox: \"[LOCK_BOX_PASSWORD]\"");
    }

    #[test]
    fn secrets_read_as_their_names_and_short_values_are_still_hidden() {
        let mut masks = Masks::new(&HashMap::from([
            ("SITE_PASSWORD".to_string(), "hunter2-xyz".to_string()),
            ("EMPTY".to_string(), String::new()),
        ]));
        masks.add_filled(ORIGIN, "ab");
        let masked = masks.apply("[value=hunter2-xyz] cab ab".to_string());
        assert_eq!(
            masked,
            "[value=[SITE_PASSWORD]] c[LOCK_BOX_PASSWORD] [LOCK_BOX_PASSWORD]"
        );
        assert_eq!(masks.apply("plain".into()), "plain");
        assert_eq!(Masks::default().apply("hunter2".into()), "hunter2");
    }

    #[test]
    fn the_browser_s_text_files_are_masked_after_a_fill() {
        let dir = tempfile::tempdir().unwrap();
        let snapshot = dir.path().join("page-1.yml");
        let screenshot = dir.path().join("page-1.png");
        std::fs::write(&snapshot, "- textbox \"Password\": hunter2-xyz").unwrap();
        std::fs::write(&screenshot, "hunter2-xyz").unwrap();
        let mut files = OutputFiles::new(dir.path().to_path_buf());
        let mut masks = Masks::default();
        files.scrub(&masks);
        assert!(
            std::fs::read_to_string(&snapshot)
                .unwrap()
                .contains("hunter2"),
            "no fill yet"
        );
        masks.add_filled(ORIGIN, "hunter2-xyz");
        files.scrub(&masks);
        assert_eq!(
            std::fs::read_to_string(&snapshot).unwrap(),
            "- textbox \"Password\": [LOCK_BOX_PASSWORD]"
        );
        assert_eq!(
            std::fs::read_to_string(&screenshot).unwrap(),
            "hunter2-xyz",
            "not text"
        );
        // A file written after the check, in a folder, is masked on the next
        std::fs::create_dir(dir.path().join("logs")).unwrap();
        let log = dir.path().join("logs/console-2.log");
        std::fs::write(&log, "typed hunter2-xyz").unwrap();
        files.scrub(&masks);
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            "typed [LOCK_BOX_PASSWORD]"
        );
    }

    #[test]
    fn url_encoded_forms_are_hidden() {
        let password = "p w&d=1/~*!";
        let masks = filled(password);
        let bodies = [
            // An HTML form's POST body: `+` for a space, `~` encoded
            "username=ada%40example.com&password=p+w%26d%3D1%2F%7E*%21",
            // Lowercase hex
            "password=p+w%26d%3d1%2f%7e*%21&next=%2F",
            // RFC 3986 in a query string
            "GET /login?password=p%20w%26d%3D1%2F~%2A%21",
            // JavaScript's encodeURIComponent
            "password=p%20w%26d%3D1%2F~*!",
        ];
        for body in bodies {
            let masked = masks.apply(body.to_string());
            assert!(
                masked.contains("password=[LOCK_BOX_PASSWORD]"),
                "{body} -> {masked}"
            );
            assert!(!masked.contains("%26d"), "{body} -> {masked}");
        }
        let masked = masks.apply(bodies[0].to_string());
        assert!(
            masked.starts_with("username=ada%40example.com&"),
            "{masked}"
        );
    }

    #[test]
    fn base64_forms_are_hidden() {
        // Its bytes encode with `+` and `/` (standard) or `-` and `_`
        // (URL-safe); "hunter2" needs padding
        let password = "~~~>?>";
        let masks = filled(password);
        for encoded in ["fn5+Pj8+", "fn5-Pj8-"] {
            let masked = masks.apply(format!("token={encoded}"));
            assert_eq!(masked, "token=[LOCK_BOX_PASSWORD]", "{encoded}");
        }
        let masks = filled("hunter2");
        for encoded in ["aHVudGVyMg==", "aHVudGVyMg"] {
            let masked = masks.apply(format!("auth \"{encoded}\""));
            assert_eq!(masked, "auth \"[LOCK_BOX_PASSWORD]\"", "{encoded}");
        }
    }

    #[test]
    fn filled_passwords_are_kept_by_origin() {
        let mut masks = Masks::default();
        assert!(!masks.filled());
        masks.add_filled(ORIGIN, "one");
        masks.add_filled("https://example.com", "two");
        assert!(masks.filled());
        assert_eq!(masks.filled_on(ORIGIN), ["one"]);
        assert!(masks.filled_on("https://other.example").is_empty());
    }

    #[test]
    fn a_label_is_never_masked_again() {
        // "A" is in the label "[LOCK_BOX_PASSWORD]"
        let masks = filled("A");
        assert_eq!(masks.apply("xAx".into()), "x[LOCK_BOX_PASSWORD]x");
    }
}
