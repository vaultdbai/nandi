//! Any MCP server, added by hand or found in Claude Code's settings
//! (`docs/developer/connector-hub.md` › Any MCP server). Pure: what a
//! command line means, where it may run, and what Claude Code's
//! `mcpServers` say. The service side (`services/connectors/any_mcp.rs`)
//! resolves versions, connects once and writes the package.
//!
//! The rules this module holds:
//!
//! - A stdio server runs only in the connectors container. A command that
//!   needs this computer (a local program, a path on this disk, a server
//!   on `localhost`) is [`CommandPlan::NeedsThisComputer`] and never runs.
//! - Every env and header value from a config is a secret: it is kept in
//!   [`FoundServer`] only until the review writes it to the keyring, and it
//!   never serializes.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use specta::Type;

use super::connector_package::PackageRunner;
use super::net_guard::{self, Reach};

// ---------------------------------------------------------------------------
// Command lines
// ---------------------------------------------------------------------------

/// The version a package command asks for
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VersionWanted {
    Exact(String),
    /// No version, or `latest`
    Latest,
    /// `^1.2.0`, `~1.2`, `>=1.0`: resolved to one exact version, or asked
    Range(String),
}

/// Where and how a stdio command line can run
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandPlan {
    /// `npx` / `uvx`: runs in the connectors image once its version is exact
    Package {
        runner: PackageRunner,
        package: String,
        version: VersionWanted,
        args: Vec<String>,
    },
    /// `docker run <image>`: runs as its own container on Nandi's network
    Image {
        image: String,
        args: Vec<String>,
        /// `-e NAME` and `-e NAME=value`; values are secrets
        env: Vec<(String, Option<String>)>,
    },
    /// A program, path or port on this computer: listed, never run
    NeedsThisComputer { reason: String },
}

/// Splits a command line the way a shell would for simple quoting:
/// spaces separate words, `"…"` and `'…'` keep them together
pub fn split_command_line(line: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut quote: Option<char> = None;
    for c in line.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => word.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                in_word = true;
            }
            (None, c) if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            (None, c) => {
                word.push(c);
                in_word = true;
            }
        }
    }
    if quote.is_some() {
        return Err("A quote isn't closed".to_string());
    }
    if in_word {
        words.push(word);
    }
    Ok(words)
}

/// The words of a command line, quoted where they need it
pub fn join_command_line(words: &[String]) -> String {
    words
        .iter()
        .map(|w| {
            if w.is_empty() || w.contains(char::is_whitespace) || w.contains(['"', '\'']) {
                if w.contains('"') {
                    format!("'{w}'")
                } else {
                    format!("\"{w}\"")
                }
            } else {
                w.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// `npx`, `C:\…\npx.cmd`, `/usr/local/bin/uvx` → `npx` / `uvx`
fn program_name(command: &str) -> String {
    let base = command.rsplit(['/', '\\']).next().unwrap_or(command);
    let lower = base.to_ascii_lowercase();
    for ext in [".exe", ".cmd", ".bat", ".ps1"] {
        if let Some(stripped) = lower.strip_suffix(ext) {
            return stripped.to_string();
        }
    }
    lower
}

/// An argument that names something on this computer's disk
fn host_path(arg: &str) -> Option<&str> {
    let value = arg
        .strip_prefix("--")
        .and_then(|flag| flag.split_once('='))
        .map_or(arg, |(_, value)| value);
    let bytes = value.as_bytes();
    let windows_drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/');
    let looks_local = value.starts_with('/')
        || value.starts_with('~')
        || value.starts_with("./")
        || value.starts_with("../")
        || value.starts_with("\\\\")
        || value.starts_with("file:")
        || windows_drive;
    looks_local.then_some(value)
}

fn needs_computer(reason: impl Into<String>) -> CommandPlan {
    CommandPlan::NeedsThisComputer {
        reason: reason.into(),
    }
}

/// What a stdio command means: a package or image Nandi can run in its
/// container, or something that needs this computer. `Err` is a command
/// Nandi could run once it's changed (a flag it won't pass through)
pub fn plan_command(command: &str, args: &[String]) -> Result<CommandPlan, String> {
    let program = program_name(command.trim());
    if program.is_empty() {
        return Err("Give the command that starts the server".to_string());
    }
    if let Some(path) = args.iter().find_map(|a| host_path(a)) {
        return Ok(needs_computer(format!(
            "It uses {path} on this computer, which the connectors container can't see"
        )));
    }
    match program.as_str() {
        "npx" => plan_package(PackageRunner::Npx, args),
        "uvx" => plan_package(PackageRunner::Uvx, args),
        "docker" => plan_image(args),
        other => Ok(needs_computer(format!(
            "'{other}' is a program on this computer. Nandi runs servers only with npx, uvx or docker run, in its container"
        ))),
    }
}

fn plan_package(runner: PackageRunner, args: &[String]) -> Result<CommandPlan, String> {
    let mut words = args.iter();
    let spec = loop {
        match words.next().map(String::as_str) {
            Some("-y" | "--yes" | "-q" | "--quiet") if runner == PackageRunner::Npx => {}
            Some(flag) if flag.starts_with('-') => {
                return Err(format!(
                    "Nandi can't pass '{flag}' to {}: name the package first",
                    runner.as_str()
                ))
            }
            Some(spec) => break spec,
            None => return Err("The command names no package".to_string()),
        }
    };
    let (package, version) = match runner {
        PackageRunner::Npx => match spec.rfind('@') {
            Some(at) if at > 0 => (&spec[..at], Some(&spec[at + 1..])),
            _ => (spec, None),
        },
        PackageRunner::Uvx => match spec.find(['=', '>', '<', '~', '!']) {
            Some(at) => {
                let (name, rest) = spec.split_at(at);
                match rest.strip_prefix("==") {
                    Some(exact) if !exact.contains([',', '*']) => (name, Some(exact)),
                    _ => {
                        return Ok(CommandPlan::Package {
                            runner,
                            package: name.to_string(),
                            version: VersionWanted::Range(rest.to_string()),
                            args: words.cloned().collect(),
                        })
                    }
                }
            }
            None => (spec, None),
        },
    };
    let version = match version.map(str::trim) {
        None | Some("") | Some("latest") => VersionWanted::Latest,
        Some(v) if is_exact(v, runner) => VersionWanted::Exact(v.to_string()),
        Some(v) => VersionWanted::Range(v.to_string()),
    };
    Ok(CommandPlan::Package {
        runner,
        package: package.to_string(),
        version,
        args: words.cloned().collect(),
    })
}

fn is_exact(version: &str, runner: PackageRunner) -> bool {
    let line = match runner {
        PackageRunner::Npx => format!("npx -y probe@{version}"),
        PackageRunner::Uvx => format!("uvx probe=={version}"),
    };
    super::connector_package::RunSpec::parse_command(&line).is_ok()
}

/// `docker run` flags Nandi drops because it sets them itself
const DOCKER_OWN_FLAGS: &[&str] = &[
    "-i",
    "--interactive",
    "--rm",
    "-t",
    "--tty",
    "-it",
    "--init",
];

fn plan_image(args: &[String]) -> Result<CommandPlan, String> {
    let mut words = args.iter().peekable();
    if words.next().map(String::as_str) != Some("run") {
        return Err("Only 'docker run <image>' can start a server".to_string());
    }
    let mut env = Vec::new();
    let image = loop {
        let Some(word) = words.next() else {
            return Err("'docker run' names no image".to_string());
        };
        let word = word.as_str();
        if DOCKER_OWN_FLAGS.contains(&word) {
            continue;
        }
        let env_value = match word {
            "-e" | "--env" => Some(words.next().cloned().unwrap_or_default()),
            w => w.strip_prefix("--env=").map(str::to_string),
        };
        if let Some(pair) = env_value {
            let (name, value) = match pair.split_once('=') {
                Some((name, value)) => (name.to_string(), Some(value.to_string())),
                None => (pair, None),
            };
            if name.is_empty() {
                return Err("'-e' needs a variable name".to_string());
            }
            env.push((name, value));
            continue;
        }
        let flag = word.split('=').next().unwrap_or(word);
        if matches!(flag, "-v" | "--volume" | "--mount") {
            let what = words.peek().map_or(word, |w| w.as_str());
            return Ok(needs_computer(format!(
                "It mounts {what} from this computer into the container"
            )));
        }
        if matches!(flag, "--network" | "--net") {
            let network = match word.split_once('=') {
                Some((_, value)) => value.to_string(),
                None => words.next().cloned().unwrap_or_default(),
            };
            if network == "host" {
                return Ok(needs_computer("It uses this computer's network"));
            }
            return Err(format!(
                "Nandi runs the container on its own network: remove '{flag} {network}'"
            ));
        }
        if word.starts_with('-') {
            return Err(format!(
                "Nandi runs the container in its own sandbox: remove '{flag}'"
            ));
        }
        break word.to_string();
    };
    pinned_image(&image)?;
    Ok(CommandPlan::Image {
        image,
        args: words.cloned().collect(),
        env,
    })
}

/// An image pinned to a digest, or to a tag other than `latest`
pub fn pinned_image(image: &str) -> Result<(), String> {
    if image.contains("@sha256:") {
        return Ok(());
    }
    let last = image.rsplit('/').next().unwrap_or(image);
    match last.split_once(':') {
        Some((_, tag)) if !tag.is_empty() && tag != "latest" => Ok(()),
        _ => Err(format!(
            "'{image}' needs an exact tag or digest (like {image}:1.2.3), not latest"
        )),
    }
}

/// An HTTP server's address: `https://` on the internet or the company's
/// private network is fine; `localhost` or a loopback IP is a server on
/// this computer; cloud metadata, link-local and reserved IPs are refused.
/// Names are resolved and checked again at connect time
/// (`connectors/remote.rs`)
pub fn plan_url(url: &str) -> Result<Option<String>, String> {
    let parsed =
        reqwest::Url::parse(url.trim()).map_err(|_| format!("'{url}' isn't an address"))?;
    let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
    if net_guard::names_this_computer(&host) {
        return Ok(Some(format!(
            "{host} is a server on this computer; Nandi reaches only servers on the internet"
        )));
    }
    if let Some(reason) = net_guard::host_refusal(&host, Reach::PrivateNetwork) {
        return Err(reason);
    }
    if parsed.scheme() != "https" {
        return Err(format!("'{url}' must be an https:// address"));
    }
    Ok(None)
}

/// The host part of an HTTP server's address, for its hosts list
pub fn url_host(url: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(url.trim()).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    Some(match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host,
    })
}

/// A connector id from a display name: lowercase letters, digits and `-`
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-').to_string();
    if out.is_empty() {
        "mcp-server".to_string()
    } else {
        out.chars().take(60).collect()
    }
}

/// The keyring entry of one env variable or header of connector `id`
pub fn secret_entry(id: &str, slot: &SecretSlot) -> String {
    let clean = |s: &str| -> String {
        s.chars()
            .map(|c| {
                let c = c.to_ascii_lowercase();
                if c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-') {
                    c
                } else {
                    '-'
                }
            })
            .collect()
    };
    match slot {
        SecretSlot::Env(name) => format!("nandi.connector.{}.env.{}", clean(id), clean(name)),
        SecretSlot::Header(name) => {
            format!("nandi.connector.{}.header.{}", clean(id), clean(name))
        }
    }
}

/// The `secret_refs` key a header is kept under in `connectors.yaml`
pub const HEADER_REF_PREFIX: &str = "header:";

/// Where a secret goes
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SecretSlot {
    Env(String),
    Header(String),
}

// ---------------------------------------------------------------------------
// Claude Code's settings
// ---------------------------------------------------------------------------

/// Which settings file a server was found in
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum ImportOrigin {
    /// `~/.claude.json` `mcpServers`
    ClaudeCode,
    /// `~/.claude.json` `projects.<folder>.mcpServers`
    ClaudeCodeProject { folder: String },
    /// `.mcp.json` in a shared folder
    McpJson { folder: String },
    /// Claude Desktop's `claude_desktop_config.json`
    ClaudeDesktop,
}

impl ImportOrigin {
    fn tag(&self) -> String {
        match self {
            Self::ClaudeCode => "claude-code".to_string(),
            Self::ClaudeCodeProject { folder } => format!("claude-code-project:{folder}"),
            Self::McpJson { folder } => format!("mcp-json:{folder}"),
            Self::ClaudeDesktop => "claude-desktop".to_string(),
        }
    }
}

/// How a found server is reached
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", tag = "type")]
pub enum FoundTransport {
    Stdio { command: String, args: Vec<String> },
    Http { url: String },
}

/// A server in a settings file. No `Serialize` and no `Debug` of the
/// values: `secrets` holds every env and header value until review moves
/// them to the keyring
#[derive(Clone, PartialEq, Eq)]
pub struct FoundServer {
    pub name: String,
    pub origin: ImportOrigin,
    pub path: PathBuf,
    pub transport: FoundTransport,
    secrets: Vec<(SecretSlot, String)>,
}

impl std::fmt::Debug for FoundServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FoundServer")
            .field("name", &self.name)
            .field("origin", &self.origin)
            .field("transport", &self.transport)
            .field("secrets", &self.secret_names())
            .finish()
    }
}

impl FoundServer {
    /// Stable while the file says the same: `<origin>/<name>`
    pub fn key(&self) -> String {
        format!("{}/{}", self.origin.tag(), self.name)
    }

    pub fn env_names(&self) -> Vec<String> {
        self.slots(|slot| match slot {
            SecretSlot::Env(name) => Some(name.clone()),
            SecretSlot::Header(_) => None,
        })
    }

    pub fn header_names(&self) -> Vec<String> {
        self.slots(|slot| match slot {
            SecretSlot::Header(name) => Some(name.clone()),
            SecretSlot::Env(_) => None,
        })
    }

    fn slots(&self, pick: impl Fn(&SecretSlot) -> Option<String>) -> Vec<String> {
        self.secrets
            .iter()
            .filter_map(|(slot, _)| pick(slot))
            .collect()
    }

    fn secret_names(&self) -> Vec<String> {
        self.secrets
            .iter()
            .map(|(slot, _)| match slot {
                SecretSlot::Env(n) => format!("env {n}"),
                SecretSlot::Header(n) => format!("header {n}"),
            })
            .collect()
    }

    /// The values, for the review to write to the keyring and nowhere else
    pub fn secrets(&self) -> &[(SecretSlot, String)] {
        &self.secrets
    }

    /// Replaces `${VAR}` values with what `lookup` says (Claude Code
    /// expands them from its environment); unknown ones become empty, for
    /// the person to fill in
    pub fn expand_env(mut self, lookup: impl Fn(&str) -> Option<String>) -> Self {
        for (_, value) in &mut self.secrets {
            if let Some(var) = value
                .strip_prefix("${")
                .and_then(|v| v.strip_suffix('}'))
                .map(|v| v.split(":-").next().unwrap_or(v).to_string())
            {
                *value = lookup(&var).unwrap_or_default();
            }
        }
        self
    }
}

/// The servers in one `mcpServers` object
pub fn parse_mcp_servers(servers: &Value, origin: &ImportOrigin, path: &Path) -> Vec<FoundServer> {
    let Some(map) = servers.as_object() else {
        return Vec::new();
    };
    let strings = |v: &Value| -> Vec<(String, String)> {
        v.as_object()
            .map(|m| {
                m.iter()
                    .map(|(k, v)| {
                        let value = match v {
                            Value::String(s) => s.clone(),
                            other => other.to_string(),
                        };
                        (k.clone(), value)
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut found = Vec::new();
    for (name, server) in map {
        let kind = server["type"].as_str().unwrap_or_default();
        let transport = match (server["command"].as_str(), server["url"].as_str()) {
            (Some(command), _) if kind.is_empty() || kind == "stdio" => FoundTransport::Stdio {
                command: command.to_string(),
                args: server["args"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default(),
            },
            (_, Some(url)) => FoundTransport::Http {
                url: url.to_string(),
            },
            _ => continue,
        };
        let mut secrets: Vec<(SecretSlot, String)> = strings(&server["env"])
            .into_iter()
            .map(|(k, v)| (SecretSlot::Env(k), v))
            .collect();
        secrets.extend(
            strings(&server["headers"])
                .into_iter()
                .map(|(k, v)| (SecretSlot::Header(k), v)),
        );
        found.push(FoundServer {
            name: name.clone(),
            origin: origin.clone(),
            path: path.to_path_buf(),
            transport,
            secrets,
        });
    }
    found
}

/// `~/.claude.json`: the user's servers and each project's
pub fn parse_claude_json(json: &Value, path: &Path) -> Vec<FoundServer> {
    let mut found = parse_mcp_servers(&json["mcpServers"], &ImportOrigin::ClaudeCode, path);
    if let Some(projects) = json["projects"].as_object() {
        for (folder, project) in projects {
            found.extend(parse_mcp_servers(
                &project["mcpServers"],
                &ImportOrigin::ClaudeCodeProject {
                    folder: folder.clone(),
                },
                path,
            ));
        }
    }
    found
}

/// Claude Desktop's settings file on this OS, under `home`
pub fn claude_desktop_config(home: &std::path::Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/Claude/claude_desktop_config.json")
    } else if cfg!(windows) {
        home.join("AppData/Roaming/Claude/claude_desktop_config.json")
    } else {
        home.join(".config/Claude/claude_desktop_config.json")
    }
}

// ---------------------------------------------------------------------------
// Tools
// ---------------------------------------------------------------------------

/// A tool the server listed, with what it says about itself
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredTool {
    pub name: String,
    pub description: String,
    /// The server's `readOnlyHint`: a suggestion the person confirms, never
    /// trusted on its own
    pub read_only_hint: bool,
}

/// A tool description that fits a connector file: 1-200 characters
pub fn tool_description(name: &str, description: &str) -> String {
    let d: String = description.trim().chars().take(200).collect();
    if d.is_empty() {
        name.to_string()
    } else {
        d
    }
}

#[cfg(test)]
#[path = "mcp_server_tests.rs"]
mod tests;
