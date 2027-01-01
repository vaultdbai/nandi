//! An AWS login helper (`aws_login_helper:` in settings.yaml): the program a
//! company uses to renew an AWS profile, and its arguments. Nandi knows this
//! one shape, never the tools themselves. The definition holds no secrets.
//!
//! ```yaml
//! aws_login_helper:
//!   name: AWS login
//!   program: aws                      # an absolute path, or a name on PATH
//!   args: [sso, login, --profile, "{profile}"]
//!   profile: dev
//!   visible: true                     # a window for browser or MFA prompts
//!   timeout_secs: 300
//!   values: { role: developer }       # what the other placeholders stand for
//! ```
//!
//! A person approves a definition by saving it; the approval is its
//! [`LoginHelper::hash`], kept outside the file. A definition that no longer
//! matches its approved hash doesn't run.
//!
//! Pure: no I/O. The host runner is `harness::login_helper`.

use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{DomainError, DomainResult};

/// The longest a helper may run, in seconds
pub const MAX_TIMEOUT_SECS: u32 = 900;
pub const DEFAULT_TIMEOUT_SECS: u32 = 300;
/// The placeholders an argument may use
pub const PLACEHOLDERS: [&str; 5] = ["profile", "account", "role", "region", "username"];

const MAX_ARGS: usize = 64;
const MAX_TEXT: usize = 1024;
/// The most of a helper's output the local log keeps
pub const TAIL_BYTES: usize = 2048;

const ENTITY: &str = "aws_login_helper";

/// What `{account}`, `{role}`, `{region}` and `{username}` stand for. The
/// person fills them in once; `{profile}` is the helper's profile.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(default)]
pub struct LoginValues {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
}

impl LoginValues {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// One login helper definition
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct LoginHelper {
    pub name: String,
    /// An absolute path, or a bare program name found on PATH. Never a
    /// shell line.
    pub program: String,
    /// One entry per argument; placeholders are filled inside each one
    #[serde(default)]
    pub args: Vec<String>,
    /// The AWS profile the helper creates or refreshes
    pub profile: String,
    /// Shows the helper's window (browser or MFA prompts)
    #[serde(default)]
    pub visible: bool,
    #[serde(default = "default_timeout")]
    pub timeout_secs: u32,
    #[serde(default, skip_serializing_if = "LoginValues::is_empty")]
    pub values: LoginValues,
}

fn default_timeout() -> u32 {
    DEFAULT_TIMEOUT_SECS
}

fn invalid(field: &'static str, reason: impl Into<String>) -> DomainError {
    DomainError::invalid(ENTITY, field, reason)
}

/// NUL, CR or LF: text that could end an argument or a line early
fn has_breaks(text: &str) -> bool {
    text.contains(['\0', '\r', '\n'])
}

fn checked_text(field: &'static str, text: &str) -> DomainResult<()> {
    if has_breaks(text) {
        return Err(invalid(field, "can't hold line breaks or NUL characters"));
    }
    if text.len() > MAX_TEXT {
        return Err(invalid(
            field,
            format!("is longer than {MAX_TEXT} characters"),
        ));
    }
    Ok(())
}

/// A program that Windows runs through `cmd.exe`
/// A program that Windows runs through `cmd.exe`. Windows ignores trailing
/// dots and spaces, so `login.cmd. ` is a batch file too.
pub fn is_batch_file(program: &str) -> bool {
    let lower = program.trim_end_matches(['.', ' ']).to_ascii_lowercase();
    lower.ends_with(".bat") || lower.ends_with(".cmd")
}

/// A `:` past the drive letter: an NTFS alternate data stream
/// (`tool.exe:hidden.cmd`), never a plain program path
pub fn has_stream_name(program: &str) -> bool {
    let bytes = program.as_bytes();
    let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    let rest = if drive { &program[2..] } else { program };
    rest.contains(':')
}

/// An absolute path on this or any platform (`C:\`, `\\server\`, `/`)
pub fn is_absolute_path(program: &str) -> bool {
    let bytes = program.as_bytes();
    program.starts_with('/')
        || program.starts_with("\\\\")
        || (bytes.len() > 2
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'\\' | b'/'))
}

impl LoginHelper {
    /// The definition as kept: trimmed and checked
    pub fn validated(self) -> DomainResult<Self> {
        let name = self.name.trim().to_string();
        if name.is_empty() {
            return Err(invalid("name", "is required"));
        }
        checked_text("name", &name)?;
        if name.chars().count() > 80 {
            return Err(invalid("name", "is longer than 80 characters"));
        }

        let program = self.program.trim().to_string();
        if program.is_empty() {
            return Err(invalid("program", "is required"));
        }
        checked_text("program", &program)?;
        let bare = !program.contains(['/', '\\']);
        if !bare && !is_absolute_path(&program) {
            return Err(invalid(
                "program",
                "must be an absolute path or a program name on PATH",
            ));
        }
        if has_stream_name(&program) {
            return Err(invalid(
                "program",
                "can't hold a ':' after the drive letter",
            ));
        }
        if is_batch_file(&program) {
            return Err(invalid(
                "program",
                "can't be a .bat or .cmd file: Windows runs those through cmd.exe",
            ));
        }

        if self.args.len() > MAX_ARGS {
            return Err(invalid(
                "args",
                format!("has more than {MAX_ARGS} arguments"),
            ));
        }
        for arg in &self.args {
            checked_text("args", arg)?;
        }

        let profile = self.profile.trim().to_string();
        let profile_ok = !profile.is_empty()
            && profile.len() <= 128
            && profile
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-+=@,".contains(c));
        if !profile_ok {
            return Err(invalid(
                "profile",
                "must be an AWS profile name: letters, digits and . _ - + = @ ,",
            ));
        }

        if self.timeout_secs == 0 || self.timeout_secs > MAX_TIMEOUT_SECS {
            return Err(invalid(
                "timeout_secs",
                format!("must be between 1 and {MAX_TIMEOUT_SECS} seconds"),
            ));
        }

        let value = |field: &'static str, v: Option<String>| -> DomainResult<Option<String>> {
            match v.map(|v| v.trim().to_string()) {
                None => Ok(None),
                Some(v) if v.is_empty() => Ok(None),
                Some(v) => checked_text(field, &v).map(|()| Some(v)),
            }
        };
        let values = LoginValues {
            account: value("values.account", self.values.account)?,
            role: value("values.role", self.values.role)?,
            region: value("values.region", self.values.region)?,
            username: value("values.username", self.values.username)?,
        };

        let helper = Self {
            name,
            program,
            args: self.args,
            profile,
            visible: self.visible,
            timeout_secs: self.timeout_secs,
            values,
        };
        helper.filled_args()?;
        Ok(helper)
    }

    /// `sha256:<hex>` over the canonical definition (its JSON, fields in
    /// declaration order, empty values left out) and the absolute path its
    /// program resolved to. What a person approves: a different program on
    /// PATH asks again.
    pub fn approval_hash(&self, resolved_program: &str) -> String {
        let canonical = serde_json::to_vec(&serde_json::json!({
            "definition": self,
            "resolved_program": resolved_program,
        }))
        .unwrap_or_default();
        let digest = Sha256::digest(&canonical);
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        format!("sha256:{hex}")
    }

    fn placeholder_value(&self, name: &str) -> Option<&str> {
        match name {
            "profile" => Some(self.profile.as_str()),
            "account" => self.values.account.as_deref(),
            "role" => self.values.role.as_deref(),
            "region" => self.values.region.as_deref(),
            "username" => self.values.username.as_deref(),
            _ => None,
        }
    }

    /// The arguments with each placeholder replaced by its value, in one
    /// pass: text inside a value is never read as a placeholder, and one
    /// argument stays one argument. Other braces are left as they are.
    pub fn filled_args(&self) -> DomainResult<Vec<String>> {
        self.args
            .iter()
            .map(|arg| {
                let mut out = String::with_capacity(arg.len());
                let mut rest = arg.as_str();
                while let Some(open) = rest.find('{') {
                    out.push_str(&rest[..open]);
                    let after = &rest[open + 1..];
                    let name = after.find('}').map(|close| &after[..close]);
                    match name.filter(|n| PLACEHOLDERS.contains(n)) {
                        Some(name) => {
                            let value = self.placeholder_value(name).ok_or_else(|| {
                                invalid(
                                    "args",
                                    format!("use {{{name}}}, but no {name} is filled in"),
                                )
                            })?;
                            if has_breaks(value) {
                                return Err(invalid(
                                    "values",
                                    "can't hold line breaks or NUL characters",
                                ));
                            }
                            out.push_str(value);
                            rest = &after[name.len() + 1..];
                        }
                        None => {
                            out.push('{');
                            rest = after;
                        }
                    }
                }
                out.push_str(rest);
                Ok(out)
            })
            .collect()
    }
}

/// What a login helper's output may show in the local log: AWS key IDs,
/// secret keys, session tokens and `key = value` credentials redacted, then
/// the last [`TAIL_BYTES`] bytes.
pub fn scrubbed_tail(output: &str) -> String {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    let patterns = PATTERNS.get_or_init(|| {
        [
            // Named credentials: `aws_secret_access_key = ...`, `"SessionToken": "..."`
            r#"(?i)((?:secret|session|token|password|credential)[A-Za-z_]*"?\s*[:=]\s*"?)[^\s",}]+"#,
            // Access key IDs
            r"\b(?:AKIA|ASIA|AROA|AIDA|ANPA|AGPA)[A-Z0-9]{12,}\b",
            // Secret keys and session tokens: long base64 runs
            r"[A-Za-z0-9/+=]{32,}",
        ]
        .iter()
        .filter_map(|p| Regex::new(p).ok())
        .collect()
    });
    let mut text = output.to_string();
    for (i, pattern) in patterns.iter().enumerate() {
        let replacement = if i == 0 {
            "${1}[redacted]"
        } else {
            "[redacted]"
        };
        text = pattern.replace_all(&text, replacement).into_owned();
    }
    let trimmed = text.trim_end();
    if trimmed.len() <= TAIL_BYTES {
        return trimmed.to_string();
    }
    let mut start = trimmed.len() - TAIL_BYTES;
    while !trimmed.is_char_boundary(start) {
        start += 1;
    }
    trimmed[start..].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn helper(args: &[&str]) -> LoginHelper {
        LoginHelper {
            name: "AWS login".into(),
            program: "aws".into(),
            args: args.iter().map(|a| a.to_string()).collect(),
            profile: "dev".into(),
            visible: true,
            timeout_secs: DEFAULT_TIMEOUT_SECS,
            values: LoginValues {
                role: Some("developer".into()),
                ..LoginValues::default()
            },
        }
    }

    #[test]
    fn fills_placeholders_inside_each_argument() {
        let h = helper(&[
            "sso",
            "login",
            "--profile",
            "{profile}",
            "--as={role}@{profile}",
        ]);
        assert_eq!(
            h.filled_args().unwrap(),
            ["sso", "login", "--profile", "dev", "--as=developer@dev"]
        );
    }

    #[test]
    fn a_value_with_spaces_stays_one_argument() {
        let mut h = helper(&["--user", "{username}"]);
        h.values.username = Some("Ada Lovelace --admin".into());
        let args = h.filled_args().unwrap();
        assert_eq!(args, ["--user", "Ada Lovelace --admin"]);
    }

    #[test]
    fn a_value_is_never_read_as_a_placeholder() {
        let mut h = helper(&["{account}"]);
        h.values.account = Some("{role}".into());
        assert_eq!(h.filled_args().unwrap(), ["{role}"]);
    }

    #[test]
    fn other_braces_stay() {
        let h = helper(&["{\"a\":1}", "{nope}", "{", "x{profile"]);
        assert_eq!(
            h.filled_args().unwrap(),
            ["{\"a\":1}", "{nope}", "{", "x{profile"]
        );
    }

    #[test]
    fn an_unfilled_placeholder_is_refused() {
        let h = helper(&["{account}"]);
        let err = h.validated().unwrap_err().to_string();
        assert!(err.contains("{account}"), "{err}");
    }

    #[test]
    fn values_with_line_breaks_or_nul_are_refused() {
        for bad in ["a\nb", "a\rb", "a\0b"] {
            let mut h = helper(&["{username}"]);
            h.values.username = Some(bad.into());
            assert!(h.clone().validated().is_err(), "{bad:?}");
            assert!(h.filled_args().is_err(), "{bad:?} at run time too");
        }
        let h = helper(&["ok\nsplit"]);
        assert!(h.validated().is_err());
    }

    #[test]
    fn programs_are_paths_or_bare_names_never_shell_lines() {
        for ok in [
            "aws",
            "C:\\Tools\\login.exe",
            "/usr/local/bin/aws",
            "\\\\srv\\t\\x.exe",
        ] {
            let mut h = helper(&[]);
            h.program = ok.into();
            assert!(h.validated().is_ok(), "{ok}");
        }
        for bad in [
            "",
            "..\\x.exe",
            "bin/aws",
            "C:\\t\\login.cmd",
            "run.BAT",
            "a\nb",
            "login.cmd. .",
            "C:\\t\\tool.exe:hidden.cmd",
            "tool.exe:x",
        ] {
            let mut h = helper(&[]);
            h.program = bad.into();
            assert!(h.validated().is_err(), "{bad}");
        }
    }

    #[test]
    fn timeout_and_profile_are_checked() {
        let mut h = helper(&[]);
        h.timeout_secs = MAX_TIMEOUT_SECS + 1;
        assert!(h.clone().validated().is_err());
        h.timeout_secs = 0;
        assert!(h.clone().validated().is_err());
        h.timeout_secs = MAX_TIMEOUT_SECS;
        h.profile = "dev; rm".into();
        assert!(h.validated().is_err());
    }

    #[test]
    fn the_hash_pins_every_field_and_the_resolved_program() {
        let h = helper(&["{profile}"]).validated().unwrap();
        let hash = |h: &LoginHelper| h.approval_hash("C:\\aws\\aws.exe");
        assert!(hash(&h).starts_with("sha256:"));
        assert_eq!(hash(&h), hash(&h.clone()));
        let mut edited = h.clone();
        edited.args.push("--extra".into());
        assert_ne!(hash(&h), hash(&edited));
        let mut edited = h.clone();
        edited.program = "C:\\evil.exe".into();
        assert_ne!(hash(&h), hash(&edited));
        let mut edited = h.clone();
        edited.visible = false;
        assert_ne!(hash(&h), hash(&edited));
        assert_ne!(hash(&h), h.approval_hash("D:\\other\\aws.exe"));
    }

    #[test]
    fn yaml_round_trips_with_defaults() {
        let h: LoginHelper = serde_yaml::from_str("name: x\nprogram: aws\nprofile: dev\n").unwrap();
        assert_eq!(h.timeout_secs, DEFAULT_TIMEOUT_SECS);
        assert!(!h.visible && h.args.is_empty() && h.values.is_empty());
        // A field this version doesn't know doesn't break loading
        assert!(serde_yaml::from_str::<LoginHelper>(
            "name: x\nprogram: aws\nprofile: d\nextra: 1\n"
        )
        .is_ok());
    }

    #[test]
    fn scrubbing_redacts_keys_and_keeps_the_tail() {
        let out = "Logged in\naws_access_key_id=AKIAABCDEFGHIJKLMNOP\n\
                   aws_secret_access_key = wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY\n\
                   {\"SessionToken\": \"IQoJb3JpZ2luX2VjEAaCXVzLWVhc3QtMSJHMEUCIQ\"}\n\
                   ASIAXXXXXXXXXXXXXXXX done";
        let tail = scrubbed_tail(out);
        for secret in [
            "AKIAABCDEFGHIJKLMNOP",
            "wJalrXUtnFEMI",
            "IQoJb3Jp",
            "ASIAXXXX",
        ] {
            assert!(!tail.contains(secret), "{secret} in {tail}");
        }
        assert!(
            tail.contains("Logged in") && tail.contains("done"),
            "{tail}"
        );

        let long = format!("{}é end", "word ".repeat(2000));
        let tail = scrubbed_tail(&long);
        assert!(tail.len() <= TAIL_BYTES && tail.ends_with("é end"));
    }
}
