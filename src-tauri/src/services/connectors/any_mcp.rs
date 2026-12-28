//! Library › Connectors › **Add MCP server**: any MCP server, by its
//! address (HTTP) or the command that starts it (`npx`, `uvx`,
//! `docker run`), and the servers found in Claude Code's settings.
//!
//! ```text
//! check_mcp_server(input) ─▶ plan: needs this computer? ─▶ exact version
//!   (npm / PyPI, or asked) ─▶ start once in the connectors container
//!   (HTTP: from the host) ─▶ tools/list with readOnlyHint ─▶ dialog
//! add_mcp_server(input + confirmed tools) ─▶ env and header values to the
//!   keyring ─▶ connector.md (`source: local`) + connectors.yaml ─▶ no grants
//! ```
//!
//! Tools the person didn't confirm as read count as write: they ask on
//! every call. A new server has no grants, so an agent's first call asks
//! through the `connector_access` approval like any connector.
//!
//! Found in Claude Code ([`find_imports`]) is a list, never an install:
//! nothing found runs or gets a grant until the person reviews it, which
//! is the same dialog pre-filled. Every env and header value from those
//! files is a secret. It crosses to the keyring at review (read again from
//! the file then), never to the UI, a file or a log.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use specta::Type;

use super::ConnectorInfo;
use crate::services::domain::connector_package::{
    AuthKind, AuthSpec, ConnectorPackage, PackageRunner, PackageTool, Placement, RunSpec,
};
use crate::services::domain::mcp_server::{
    self, CommandPlan, DiscoveredTool, FoundServer, FoundTransport, ImportOrigin, SecretSlot,
    VersionWanted,
};
use crate::services::domain::site_pattern;
use crate::services::domain::ConnectorId;
use crate::services::secrets::Secrets;
use crate::services::AppState;

/// One env variable or header, as the dialog sends it
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SecretField {
    pub name: String,
    /// `None`: keep what's there (the imported value, or the keyring's)
    #[serde(default)]
    pub value: Option<String>,
}

/// What the person typed in Add MCP server (or the review of a found one)
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct McpServerInput {
    /// Empty: made from the name
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// `npx -y <package>[@version] …`, `uvx …` or `docker run <image> …`
    #[serde(default)]
    pub command: Option<String>,
    /// An `https://` address
    #[serde(default)]
    pub url: Option<String>,
    /// What the server may reach (its egress allow list)
    #[serde(default)]
    pub hosts: Vec<String>,
    #[serde(default)]
    pub env: Vec<SecretField>,
    #[serde(default)]
    pub headers: Vec<SecretField>,
    /// An HTTP server that signs in with OAuth
    #[serde(default)]
    pub oauth: bool,
    /// The tools the person confirmed; any other tool counts as write
    #[serde(default)]
    pub tools: Vec<PackageTool>,
    /// The found server this reviews ([`FoundServerInfo::key`])
    #[serde(default)]
    pub import_key: Option<String>,
}

/// What starting the server once showed
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct McpServerCheck {
    pub id: String,
    /// The exact command or address that will run
    pub runs: String,
    /// The version asked for (`latest`, `^1.2.0`) when Nandi pinned it
    pub pinned_from: Option<String>,
    /// Why it can't run in the container (a program on this computer)
    pub needs_this_computer: Option<String>,
    /// The server answered 401: sign in after adding it
    pub needs_sign_in: bool,
    /// What starting it said, when it didn't start
    pub error: Option<String>,
    pub tools: Vec<DiscoveredTool>,
    /// The hosts it will reach: the person's, plus an HTTP server's own
    pub hosts: Vec<String>,
}

/// Version lookups for `npx` and `uvx` packages
#[derive(Debug, Clone)]
pub struct PackageIndexes {
    pub npm: String,
    pub pypi: String,
}

impl Default for PackageIndexes {
    fn default() -> Self {
        Self {
            npm: "https://registry.npmjs.org".to_string(),
            pypi: "https://pypi.org/pypi".to_string(),
        }
    }
}

impl PackageIndexes {
    /// The exact version `wanted` means, from the package index. A Python
    /// range is asked, never guessed
    pub async fn resolve(
        &self,
        runner: PackageRunner,
        package: &str,
        wanted: &VersionWanted,
    ) -> Result<String, String> {
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(15))
            .build()
            .map_err(|e| e.to_string())?;
        let get = |url: String| {
            let client = client.clone();
            async move {
                let response = client
                    .get(&url)
                    .header(reqwest::header::ACCEPT, "application/json")
                    .send()
                    .await
                    .map_err(|e| format!("Couldn't look up the version: {}", e.without_url()))?;
                if !response.status().is_success() {
                    return Err(format!(
                        "Couldn't find '{package}' ({}): check its name",
                        response.status()
                    ));
                }
                response
                    .json::<serde_json::Value>()
                    .await
                    .map_err(|e| format!("Couldn't read the version: {e}"))
            }
        };
        match (runner, wanted) {
            (_, VersionWanted::Exact(v)) => Ok(v.clone()),
            (PackageRunner::Npx, VersionWanted::Latest) => {
                let doc = get(format!("{}/{package}/latest", self.npm)).await?;
                doc["version"]
                    .as_str()
                    .map(str::to_string)
                    .ok_or_else(|| format!("'{package}' has no latest version"))
            }
            (PackageRunner::Npx, VersionWanted::Range(range)) => {
                let req = semver::VersionReq::parse(range).map_err(|_| {
                    format!("'{range}' isn't a version Nandi can pin: give an exact x.y.z")
                })?;
                let doc = get(format!("{}/{package}", self.npm)).await?;
                doc["versions"]
                    .as_object()
                    .into_iter()
                    .flat_map(|versions| versions.keys())
                    .filter_map(|v| semver::Version::parse(v).ok())
                    .filter(|v| v.pre.is_empty() && req.matches(v))
                    .max()
                    .map(|v| v.to_string())
                    .ok_or_else(|| format!("No version of '{package}' matches {range}"))
            }
            (PackageRunner::Uvx, VersionWanted::Latest) => {
                let doc = get(format!("{}/{package}/json", self.pypi)).await?;
                doc["info"]["version"]
                    .as_str()
                    .map(str::to_string)
                    .ok_or_else(|| format!("'{package}' has no latest version"))
            }
            (PackageRunner::Uvx, VersionWanted::Range(range)) => Err(format!(
                "'{package}{range}' is a range: give one exact version (<package>==<version>)"
            )),
        }
    }
}

/// The server the input describes, with its run pinned to exact versions
struct Planned {
    package: ConnectorPackage,
    pinned_from: Option<String>,
}

/// Why a server can't be added as typed
enum PlanError {
    NeedsThisComputer(String),
    Invalid(String),
}

impl From<String> for PlanError {
    fn from(e: String) -> Self {
        Self::Invalid(e)
    }
}

fn id_of(input: &McpServerInput) -> Result<ConnectorId, String> {
    let raw = input
        .id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(mcp_server::slug)
        .unwrap_or_else(|| mcp_server::slug(&input.name));
    ConnectorId::parse(raw).map_err(|e| e.to_string())
}

async fn plan(input: &McpServerInput, indexes: &PackageIndexes) -> Result<Planned, PlanError> {
    let id = id_of(input)?;
    let name = input.name.trim();
    if name.is_empty() {
        return Err(PlanError::Invalid("Give the server a name".into()));
    }
    let mut hosts: Vec<String> = input
        .hosts
        .iter()
        .map(|h| site_pattern::host_and_port(h).to_ascii_lowercase())
        .filter(|h| !h.is_empty())
        .collect();
    let mut pinned_from = None;
    let mut extra_env = Vec::new();
    let run = match (
        input
            .command
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty()),
        input
            .url
            .as_deref()
            .map(str::trim)
            .filter(|u| !u.is_empty()),
    ) {
        (Some(line), None) => {
            let mut words = mcp_server::split_command_line(line)?;
            let command = words.remove(0);
            match mcp_server::plan_command(&command, &words)? {
                CommandPlan::NeedsThisComputer { reason } => {
                    return Err(PlanError::NeedsThisComputer(reason))
                }
                CommandPlan::Package {
                    runner,
                    package,
                    version,
                    args,
                } => {
                    let exact = indexes.resolve(runner, &package, &version).await?;
                    if let VersionWanted::Latest | VersionWanted::Range(_) = &version {
                        pinned_from = Some(match version {
                            VersionWanted::Range(range) => range,
                            _ => "latest".to_string(),
                        });
                    }
                    RunSpec::Package {
                        command: runner,
                        package,
                        version: exact,
                        args,
                    }
                }
                CommandPlan::Image { image, args, env } => {
                    extra_env = env.into_iter().map(|(name, _)| name).collect();
                    RunSpec::Image { image, args }
                }
            }
        }
        (None, Some(url)) => {
            if let Some(reason) = mcp_server::plan_url(url)? {
                return Err(PlanError::NeedsThisComputer(reason));
            }
            if let Some(host) = mcp_server::url_host(url) {
                if !hosts.contains(&host) {
                    hosts.insert(0, host);
                }
            }
            RunSpec::Url {
                url: url.to_string(),
            }
        }
        _ => {
            return Err(PlanError::Invalid(
                "Give the server's address (https://…) or the command that starts it".into(),
            ))
        }
    };
    let is_http = matches!(run, RunSpec::Url { .. });
    let mut env: Vec<String> = Vec::new();
    for name in input
        .env
        .iter()
        .map(|f| f.name.trim().to_string())
        .chain(extra_env)
    {
        if !name.is_empty() && !env.contains(&name) {
            env.push(name);
        }
    }
    let headers: Vec<String> = input
        .headers
        .iter()
        .map(|f| f.name.trim().to_string())
        .filter(|n| !n.is_empty())
        .collect();
    if is_http && !env.is_empty() {
        return Err(PlanError::Invalid(
            "An HTTP server takes headers, not environment variables".into(),
        ));
    }
    if !is_http && !headers.is_empty() {
        return Err(PlanError::Invalid(
            "A server started by a command takes environment variables, not headers".into(),
        ));
    }
    let description = match input.description.trim() {
        "" => format!("{name}, added on this computer."),
        d => d.chars().take(200).collect(),
    };
    let package = ConnectorPackage {
        id,
        name: name.to_string(),
        description,
        version: semver::Version::new(0, 1, 0),
        run,
        image: None,
        placement: Placement::Container,
        auth: AuthSpec {
            kind: if input.oauth && is_http {
                AuthKind::Oauth
            } else {
                AuthKind::None
            },
            ..AuthSpec::default()
        },
        hosts,
        tools: input
            .tools
            .iter()
            .map(|t| PackageTool {
                name: t.name.clone(),
                description: mcp_server::tool_description(&t.name, &t.description),
                access: t.access,
            })
            .collect(),
        reads: Vec::new(),
        writes: Vec::new(),
        tags: Vec::new(),
        instructions: String::new(),
        local: true,
        env: if is_http { Vec::new() } else { env },
        headers: if is_http { headers } else { Vec::new() },
    };
    // The same checks as a file read back
    let package = ConnectorPackage::parse(package.id.as_str(), &package.to_markdown())
        .map_err(|e| e.to_string())?;
    Ok(Planned {
        package,
        pinned_from,
    })
}

/// The values for each secret the package reads: what the person typed,
/// else the found server's, else what the keyring already holds
fn secret_values(
    package: &ConnectorPackage,
    input: &McpServerInput,
    found: Option<&FoundServer>,
    keyring: &Secrets,
) -> Result<Vec<(String, String)>, String> {
    let typed = |slot: &SecretSlot| -> Option<String> {
        let fields = match slot {
            SecretSlot::Env(_) => &input.env,
            SecretSlot::Header(_) => &input.headers,
        };
        let name = match slot {
            SecretSlot::Env(n) | SecretSlot::Header(n) => n,
        };
        fields
            .iter()
            .find(|f| f.name.trim() == name)
            .and_then(|f| f.value.clone())
            .filter(|v| !v.is_empty())
    };
    let imported = |slot: &SecretSlot| -> Option<String> {
        found?
            .secrets()
            .iter()
            .find(|(s, _)| s == slot)
            .map(|(_, v)| v.clone())
            .filter(|v| !v.is_empty())
    };
    let slots = package
        .env
        .iter()
        .map(|n| SecretSlot::Env(n.clone()))
        .chain(
            package
                .headers
                .iter()
                .map(|n| SecretSlot::Header(n.clone())),
        );
    let mut out = Vec::new();
    for slot in slots {
        let entry = mcp_server::secret_entry(package.id.as_str(), &slot);
        let value = match typed(&slot).or_else(|| imported(&slot)) {
            Some(value) => Some(value),
            None => keyring.get(&entry)?,
        };
        if let Some(value) = value {
            out.push((entry, value));
        }
    }
    Ok(out)
}

fn hosts_of(package: &ConnectorPackage) -> Vec<String> {
    package.hosts.clone()
}

/// Starts the server once and lists its tools. Nothing is saved: values
/// for the try are held in memory only
pub async fn check(state: &AppState, input: McpServerInput) -> Result<McpServerCheck, String> {
    check_with(state, input, &PackageIndexes::default(), &home()).await
}

pub(crate) async fn check_with(
    state: &AppState,
    input: McpServerInput,
    indexes: &PackageIndexes,
    home: &Path,
) -> Result<McpServerCheck, String> {
    let planned = match plan(&input, indexes).await {
        Ok(planned) => planned,
        Err(PlanError::NeedsThisComputer(reason)) => {
            return Ok(McpServerCheck {
                id: id_of(&input).map(|id| id.to_string()).unwrap_or_default(),
                needs_this_computer: Some(reason),
                ..McpServerCheck::default()
            })
        }
        Err(PlanError::Invalid(e)) => return Err(e),
    };
    let package = planned.package;
    let found = found_for(state, &input, home);
    let values = secret_values(&package, &input, found.as_ref(), state.secrets())?;
    let scratch = Secrets::in_memory();
    for (entry, value) in &values {
        scratch.set(entry, value)?;
    }
    // A sign-in made already (reviewing an added server) is used as is
    if package.auth.kind == AuthKind::Oauth {
        let id = package.id.as_str();
        for entry in [package.oauth_entry(), super::mcp_oauth::client_entry(id)] {
            if let Some(value) = state.secrets().get(&entry)? {
                scratch.set(&entry, &value)?;
            }
        }
    }
    let decl = package.declaration(None);
    let mut out = McpServerCheck {
        id: package.id.to_string(),
        runs: package.run.summary(),
        pinned_from: planned.pinned_from,
        hosts: hosts_of(&package),
        ..McpServerCheck::default()
    };
    match state.connectors().discover_tools(&decl, &scratch).await {
        Ok(tools) => out.tools = tools,
        Err(e) if needs_sign_in(&e) => out.needs_sign_in = true,
        Err(e) => out.error = Some(e),
    }
    Ok(out)
}

/// An HTTP server's answer that means "sign in first"
pub fn needs_sign_in(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    lower.contains("authorization required")
        || lower.contains("401")
        || lower.contains("unauthorized")
        || lower.contains("not signed in")
}

/// Adds the server: its values to the keyring, then the same two gold
/// copy files as an installed package, marked `source: local`. No grants
pub async fn add(state: &AppState, input: McpServerInput) -> Result<ConnectorInfo, String> {
    add_with(state, input, &PackageIndexes::default(), &home()).await
}

pub(crate) async fn add_with(
    state: &AppState,
    input: McpServerInput,
    indexes: &PackageIndexes,
    home: &Path,
) -> Result<ConnectorInfo, String> {
    let package = match plan(&input, indexes).await {
        Ok(planned) => planned.package,
        Err(PlanError::NeedsThisComputer(reason)) => {
            return Err(format!("Needs this computer: {reason}"))
        }
        Err(PlanError::Invalid(e)) => return Err(e),
    };
    let id = package.id.as_str();
    if let Ok(Some(existing)) = state.store().repos().connectors.load_package(id) {
        if !existing.local {
            return Err(format!(
                "'{id}' is already installed from a registry: pick another name"
            ));
        }
    }
    let found = found_for(state, &input, home);
    if input.import_key.is_some() && found.is_none() {
        return Err("That server isn't in Claude Code's settings any more".to_string());
    }
    for (entry, value) in secret_values(&package, &input, found.as_ref(), state.secrets())? {
        state.secrets().set(&entry, &value)?;
    }
    // Checking an added server again keeps where it came from
    let imported_before = super::imported_keys(state)
        .into_iter()
        .find_map(|(key, added)| (added == id).then_some(key));
    super::install_package(state, &package, None, None).await?;
    if let Some(key) = input.import_key.clone().or(imported_before) {
        super::mark_imported(state, id, &key)?;
    }
    super::list_connectors(state)
        .await?
        .into_iter()
        .find(|c| c.id == id)
        .ok_or_else(|| "The server was saved but couldn't be read back".to_string())
}

// ---------------------------------------------------------------------------
// Sign-in
// ---------------------------------------------------------------------------

/// Starts the OAuth sign-in of added HTTP server `id`
pub async fn start_sign_in(
    state: &AppState,
    id: &str,
) -> Result<crate::services::auth::oauth::DeviceFlowState, String> {
    let package = state
        .store()
        .repos()
        .connectors
        .load_package(id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("Connector '{id}' isn't installed"))?;
    let RunSpec::Url { url } = &package.run else {
        return Err(format!(
            "'{id}' isn't an HTTP server: it has nothing to sign in to"
        ));
    };
    if package.auth.kind != AuthKind::Oauth {
        return Err(format!("'{id}' doesn't sign in with OAuth"));
    }
    super::mcp_oauth::start(state.connector_sign_in_flows(), id, url, state.secrets()).await
}

/// Checks the sign-in once; once it's done the server starts again with it
pub async fn poll_sign_in(state: &AppState, id: &str) -> Result<bool, String> {
    let done =
        super::mcp_oauth::finish(state.connector_sign_in_flows(), id, state.secrets()).await?;
    if done {
        let registry = state.connectors();
        if registry.is_running(id) {
            registry.stop(id).await;
        }
        super::lock(&registry.stopped).remove(id);
        crate::services::problems::clear_source(&super::problem_source(id));
        crate::services::events::emit(state.bus(), &super::ConnectorsChanged {});
    }
    Ok(done)
}

// ---------------------------------------------------------------------------
// Found in Claude Code
// ---------------------------------------------------------------------------

/// Where a found server stands
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum FoundStatus {
    /// Not added: review it to add it. Nothing runs until then
    NeedsReview,
    /// Added already, as connector `id`
    Added { id: String },
    /// Runs only on this computer: listed, never run
    NeedsThisComputer { reason: String },
}

/// A server in Claude Code's settings, as the Library lists it: names
/// only, never a value
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FoundServerInfo {
    pub key: String,
    pub name: String,
    pub origin: ImportOrigin,
    pub file: String,
    pub transport: FoundTransport,
    pub env_names: Vec<String>,
    pub header_names: Vec<String>,
    pub status: FoundStatus,
    /// The Add MCP server dialog, pre-filled (names only)
    pub review: McpServerInput,
}

/// The found servers and whether to offer them on its own
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FoundServers {
    pub servers: Vec<FoundServerInfo>,
    /// The connectors view hasn't offered them yet
    pub offer: bool,
}

fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_default()
}

/// The folders shared with agents: each may hold a `.mcp.json`
fn shared_folders(state: &AppState) -> Vec<PathBuf> {
    let manifest = super::manifest(state);
    manifest
        .connectors()
        .iter()
        .filter(|c| c.kind == "filesystem" || c.id.as_str() == super::catalog::FILESYSTEM)
        .flat_map(|decl| super::folders::shared_folders(decl).unwrap_or_default())
        .map(|f| super::expand_home(&f.path))
        .collect()
}

fn read_json(path: &Path) -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// Every server in Claude Code's and Claude Desktop's settings under
/// `home`, and in `.mcp.json` in `folders`
pub fn find_in(home: &Path, folders: &[PathBuf]) -> Vec<FoundServer> {
    let lookup = |var: &str| std::env::var(var).ok();
    let mut found = Vec::new();
    let claude_json = home.join(".claude.json");
    if let Some(json) = read_json(&claude_json) {
        found.extend(mcp_server::parse_claude_json(&json, &claude_json));
    }
    for folder in folders {
        let path = folder.join(".mcp.json");
        if let Some(json) = read_json(&path) {
            found.extend(mcp_server::parse_mcp_servers(
                &json["mcpServers"],
                &ImportOrigin::McpJson {
                    folder: folder.to_string_lossy().to_string(),
                },
                &path,
            ));
        }
    }
    let desktop = mcp_server::claude_desktop_config(home);
    if let Some(json) = read_json(&desktop) {
        found.extend(mcp_server::parse_mcp_servers(
            &json["mcpServers"],
            &ImportOrigin::ClaudeDesktop,
            &desktop,
        ));
    }
    found.into_iter().map(|f| f.expand_env(lookup)).collect()
}

fn found_for(state: &AppState, input: &McpServerInput, home: &Path) -> Option<FoundServer> {
    let key = input.import_key.as_deref()?;
    find_in(home, &shared_folders(state))
        .into_iter()
        .find(|f| f.key() == key)
}

/// The dialog for a found server: names only, values stay in the file
fn review_of(found: &FoundServer) -> McpServerInput {
    let field = |name: &String| SecretField {
        name: name.clone(),
        value: None,
    };
    let (command, url) = match &found.transport {
        FoundTransport::Stdio { command, args } => {
            let mut words = vec![command.clone()];
            words.extend(args.iter().cloned());
            (Some(mcp_server::join_command_line(&words)), None)
        }
        FoundTransport::Http { url } => (None, Some(url.clone())),
    };
    McpServerInput {
        id: Some(mcp_server::slug(&found.name)),
        name: found.name.clone(),
        description: String::new(),
        command,
        url,
        hosts: Vec::new(),
        env: found.env_names().iter().map(field).collect(),
        headers: found.header_names().iter().map(field).collect(),
        oauth: false,
        tools: Vec::new(),
        import_key: Some(found.key()),
    }
}

fn status_of(found: &FoundServer, imported: &BTreeMap<String, String>) -> FoundStatus {
    if let Some(id) = imported.get(&found.key()) {
        return FoundStatus::Added { id: id.clone() };
    }
    let needs = match &found.transport {
        FoundTransport::Stdio { command, args } => match mcp_server::plan_command(command, args) {
            Ok(CommandPlan::NeedsThisComputer { reason }) => Some(reason),
            _ => None,
        },
        FoundTransport::Http { url } => mcp_server::plan_url(url).ok().flatten(),
    };
    match needs {
        Some(reason) => FoundStatus::NeedsThisComputer { reason },
        None => FoundStatus::NeedsReview,
    }
}

/// The found servers, with what each needs. Reads the files only
pub fn find_imports(state: &AppState) -> Result<FoundServers, String> {
    find_imports_in(state, &home())
}

pub(crate) fn find_imports_in(state: &AppState, home: &Path) -> Result<FoundServers, String> {
    let imported = super::imported_keys(state);
    let servers = find_in(home, &shared_folders(state))
        .iter()
        .map(|found| FoundServerInfo {
            key: found.key(),
            name: found.name.clone(),
            origin: found.origin.clone(),
            file: found.path.to_string_lossy().to_string(),
            transport: found.transport.clone(),
            env_names: found.env_names(),
            header_names: found.header_names(),
            status: status_of(found, &imported),
            review: review_of(found),
        })
        .collect();
    let offered = crate::utils::nandi_config::load_from(state.nandi_dir())
        .map(|c| c.claude_import_offered)
        .unwrap_or(false);
    Ok(FoundServers {
        servers,
        offer: !offered,
    })
}

/// The connectors view offered the found servers: don't offer them on
/// its own again (the button stays)
pub fn imports_offered(state: &AppState) -> Result<(), String> {
    crate::utils::nandi_config::update_in(state.nandi_dir(), |config| {
        config.claude_import_offered = true;
    })
}

#[cfg(test)]
#[path = "any_mcp_tests.rs"]
mod tests;
