//! Claude Code through the Claude Agent SDK (`@anthropic-ai/claude-agent-sdk`).
//!
//! Nandi's own LLM calls (Studio, chat, compaction, native agents' turns)
//! for `claude:` models, signed in the way Claude Code is: the user's
//! `claude` executable answers through the SDK, so a company's Claude
//! login, or its Bedrock identity, works with no API key in Nandi.
//!
//! A completion here is a plain model call, like an HTTPS request to a
//! provider: no tools, no MCP servers, no hooks, no settings or project
//! files, one turn. Nothing an agent wrote runs on the host; agents'
//! code runs only in the sandbox container (`runtime: claude-code` agents
//! too, over ACP: `claude_code`).
//!
//! The SDK is a Node package, so Nandi runs a small bridge script
//! (`runtimes/claude-sdk/bridge.mjs`, embedded here) under the user's Node.
//! It is installed on first use into `~/.nandi/local/runtimes/claude-sdk`
//! (`npm install --omit=optional`: the SDK's bundled CLI is skipped, the
//! user's `claude` is the one that runs). With a company npm registry (set
//! in Settings › Package registries, or found in this computer's own npm
//! config, `~/.npmrc`) the install goes through Nandi's egress proxy like
//! the container tool installs, so one registry and one login serve both.
//! The host's `npm_config_*` variables are dropped for that install, and
//! `--no-package-lock` keeps an old lock's resolved URLs from bypassing
//! the registry.
//!
//! The bridge speaks JSON lines on stdio: a config line in, then
//! `AcpSessionUpdate`-shaped lines out (text deltas, then `turnFinished`).
//! `llm::claude_code` builds the request on top of `complete`.
//!
//! Sign-in, in order (API keys last: Nandi is for teams, whose identity is
//! their company's):
//! 1. The team's Bedrock choice (`.nandi/llm.yaml` `provider: bedrock`, its
//!    `aws_profile` and `aws_region`): Claude Code runs on Bedrock with
//!    `CLAUDE_CODE_USE_BEDROCK=1` and that profile. Claude Code resolves it
//!    on the host from `~/.aws` itself: SSO (`aws sso login`), SAML or
//!    `credential_process` helpers, assume-role, or keys.
//! 2. Claude Code's own setup: its account login (Pro, Max, Team,
//!    Enterprise), or the Bedrock, Vertex, or Foundry switches in its
//!    settings (including ones IT manages).
//! 3. An API key, only through Claude Code's own environment.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::ChildStdout;
use tokio::sync::mpsc;

use super::acp::{AcpSessionUpdate, AcpUsage};
use super::adapter::{spawn_piped, HarnessError, SpawnedHarness};
use super::detection::{self, DetectEnv};
use crate::services::egress::{self, build_registries, registry_proxy::NPM_HOST};
use crate::services::host_load;

/// The SDK version Nandi is tested with (also in
/// `runtimes/claude-sdk/package.json`)
pub const SDK_PACKAGE: &str = "@anthropic-ai/claude-agent-sdk";
pub const SDK_VERSION: &str = "0.3.304";

const BRIDGE_JS: &str = include_str!("../../../../runtimes/claude-sdk/bridge.mjs");
const PACKAGE_JSON: &str = include_str!("../../../../runtimes/claude-sdk/package.json");

/// The bridge must load the SDK within this
const READY_TIMEOUT: Duration = Duration::from_secs(60);
/// `npm install` of the SDK (about 50 MB without the bundled CLI)
const INSTALL_TIMEOUT: Duration = Duration::from_secs(600);
/// Generous, as for `llm`: a completion on a large model can take minutes
const COMPLETE_TIMEOUT: Duration = Duration::from_secs(300);
/// How long `usable()` trusts its last look at the machine
#[cfg_attr(test, allow(dead_code))]
const READINESS_TTL: Duration = Duration::from_secs(30);
/// Model calls running at once. Each is a Node bridge plus a `claude`
/// process (250 to 400 MB); more wait their turn, in order
const MAX_CONCURRENT_CALLS: usize = 2;
/// Claude Code's switches for a call that only needs the model: no
/// auto-updater, and none of the non-essential traffic (telemetry, error
/// reporting, release notes, update and availability checks). Names from
/// code.claude.com/docs/en/env-vars. `DISABLE_UPDATES` is left alone: it
/// would also block the user's own `claude update`.
const QUIET_ENV: [(&str, &str); 2] = [
    ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
    ("DISABLE_AUTOUPDATER", "1"),
];

static CALL_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(MAX_CONCURRENT_CALLS);

/// Waits for a free call slot (first come, first served); dropping the
/// permit frees it
async fn call_slot(slots: &tokio::sync::Semaphore) -> tokio::sync::SemaphorePermit<'_> {
    slots
        .acquire()
        .await
        .expect("the call slots are never closed")
}

/// The environment of a bridge: the sign-in's, then the quiet switches
fn bridge_env(sign_in: &[(String, String)]) -> Vec<(String, String)> {
    sign_in
        .iter()
        .cloned()
        .chain(
            QUIET_ENV
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string())),
        )
        .collect()
}

// ---------------------------------------------------------------------------
// Readiness
// ---------------------------------------------------------------------------

/// The team's Bedrock choice: Claude Code runs on Bedrock with this AWS
/// profile and region (`None`: the AWS defaults)
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BedrockRoute {
    pub aws_profile: Option<String>,
    pub aws_region: Option<String>,
}

impl BedrockRoute {
    /// Claude Code's switches for it. No keys: Claude Code resolves the
    /// profile from the host's `~/.aws`.
    pub fn env(&self) -> Vec<(String, String)> {
        let mut env = vec![("CLAUDE_CODE_USE_BEDROCK".to_string(), "1".to_string())];
        if let Some(profile) = &self.aws_profile {
            env.push(("AWS_PROFILE".to_string(), profile.clone()));
        }
        if let Some(region) = &self.aws_region {
            env.push(("AWS_REGION".to_string(), region.clone()));
        }
        env
    }
}

type RouteSource = Box<dyn Fn() -> Option<BedrockRoute> + Send + Sync>;

static BEDROCK_ROUTE: std::sync::OnceLock<RouteSource> = std::sync::OnceLock::new();

/// Where the team's Bedrock choice is read from (`harness::init`: the
/// repo's `.nandi/llm.yaml`)
pub fn set_bedrock_route_source(source: RouteSource) {
    let _ = BEDROCK_ROUTE.set(source);
}

/// The team's Bedrock choice, if it made one
pub fn bedrock_route() -> Option<BedrockRoute> {
    BEDROCK_ROUTE.get().and_then(|source| source())
}

/// What the SDK route needs on this machine
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Readiness {
    /// The user's `claude`
    pub claude: Option<PathBuf>,
    /// Node, to run the bridge
    pub node: Option<PathBuf>,
    /// Claude Code looks signed in (its own login, a key, or a cloud
    /// provider it is set up for)
    pub signed_in: bool,
    /// The team chose Bedrock: Claude Code signs in with the AWS profile
    pub bedrock: Option<BedrockRoute>,
}

impl Readiness {
    pub fn check(env: &DetectEnv) -> Self {
        let claude = detection::find_executable(
            detection::spec("claude-code")
                .expect("built-in")
                .executables,
            env,
        );
        let signed_in = claude.is_some() && detection::provider_and_auth("claude-code", env).1;
        Self {
            claude,
            node: detection::find_executable(&["node"], env),
            signed_in,
            bedrock: bedrock_route(),
        }
    }

    pub fn usable(&self) -> bool {
        self.problem().is_none()
    }

    /// Claude Code's environment for a session: the team's Bedrock route,
    /// else nothing (Claude Code signs in its own way)
    pub fn sign_in_env(&self) -> Vec<(String, String)> {
        self.bedrock
            .as_ref()
            .map(BedrockRoute::env)
            .unwrap_or_default()
    }

    /// What's missing, in words the user can act on
    pub fn problem(&self) -> Option<HarnessError> {
        let Some(claude) = &self.claude else {
            return Some(HarnessError::NotInstalled("Claude Code".to_string()));
        };
        if let Err(error) = launchable(claude) {
            Some(error)
        } else if self.node.is_none() {
            Some(HarnessError::NotInstalled(
                "Node.js (the Claude Agent SDK runs on it)".to_string(),
            ))
        } else if !self.signed_in && self.bedrock.is_none() {
            Some(HarnessError::Auth(
                "run `claude` once and sign in, or set up AWS Bedrock in Settings, \
                 then try again"
                    .to_string(),
            ))
        } else {
            None
        }
    }
}

static READINESS: Mutex<Option<(Instant, Readiness)>> = Mutex::new(None);

/// This machine's readiness, re-checked at most every `READINESS_TTL`
#[cfg_attr(test, allow(dead_code))]
pub fn readiness() -> Readiness {
    let mut cached = READINESS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, readiness)) = cached.as_ref() {
        if at.elapsed() < READINESS_TTL {
            return readiness.clone();
        }
    }
    let readiness = Readiness::check(&DetectEnv::current());
    *cached = Some((Instant::now(), readiness.clone()));
    readiness
}

/// Forgets the cached readiness (after detection, or a sign-in)
pub fn invalidate() {
    *READINESS.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

#[cfg(test)]
thread_local! {
    static TEST_USABLE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Tests: whether `usable()` says yes on this thread (never the real machine)
#[cfg(test)]
pub fn set_usable_for_tests(usable: bool) {
    TEST_USABLE.with(|cell| cell.set(usable));
}

/// Whether LLM calls can go through Claude Code on this machine
pub fn usable() -> bool {
    #[cfg(test)]
    {
        TEST_USABLE.with(|cell| cell.get())
    }
    #[cfg(not(test))]
    {
        readiness().usable()
    }
}

// ---------------------------------------------------------------------------
// The bridge
// ---------------------------------------------------------------------------

/// `~/.nandi/local/runtimes/claude-sdk`
pub fn bridge_dir() -> Result<PathBuf, String> {
    Ok(crate::utils::nandi_config::local_dir()?
        .join("runtimes")
        .join("claude-sdk"))
}

/// One install at a time (runs and LLM calls may race on first use)
static INSTALL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Writes the bridge and installs the SDK if it isn't (at `SDK_VERSION`).
/// Returns the bridge script's path.
pub async fn ensure_bridge(env: &DetectEnv) -> Result<PathBuf, HarnessError> {
    let dir = bridge_dir().map_err(HarnessError::Other)?;
    let _install = INSTALL.lock().await;
    tokio::fs::create_dir_all(&dir).await?;
    write_if_changed(&dir.join("bridge.mjs"), BRIDGE_JS).await?;
    write_if_changed(&dir.join("package.json"), PACKAGE_JSON).await?;
    if installed_version(&dir).as_deref() != Some(SDK_VERSION) {
        install(&dir, env).await?;
    }
    Ok(dir.join("bridge.mjs"))
}

async fn write_if_changed(path: &Path, content: &str) -> Result<(), HarnessError> {
    if tokio::fs::read_to_string(path).await.ok().as_deref() != Some(content) {
        tokio::fs::write(path, content).await?;
    }
    Ok(())
}

fn installed_version(dir: &Path) -> Option<String> {
    let manifest = dir
        .join("node_modules")
        .join("@anthropic-ai")
        .join("claude-agent-sdk")
        .join("package.json");
    let json: Value = serde_json::from_str(&std::fs::read_to_string(manifest).ok()?).ok()?;
    json.get("version")?.as_str().map(str::to_string)
}

async fn install(dir: &Path, env: &DetectEnv) -> Result<(), HarnessError> {
    let npm = detection::find_executable(&["npm"], env)
        .ok_or_else(|| HarnessError::NotInstalled("npm (it comes with Node.js)".to_string()))?;
    log::info!(
        "Installing {SDK_PACKAGE}@{SDK_VERSION} into {}",
        dir.display()
    );
    // A company npm registry: through the egress proxy, which adds the Lock
    // box credential. Held until the install ends (dropping revokes the token).
    let session = build_registries::start("tools").map_err(HarnessError::Other)?;
    let mut command = tokio::process::Command::new(npm);
    let host_found = session
        .as_ref()
        .and_then(|s| s.registries().npm.as_ref())
        .is_some_and(|npm| npm.found_on_host());
    let scopes: Vec<String> = if host_found {
        egress::host_registries::DETECTOR
            .detect()
            .npm_scopes
            .keys()
            .cloned()
            .collect()
    } else {
        Vec::new()
    };
    command.args(install_args(session.is_some(), &scopes));
    if let Some(session) = &session {
        let port = egress::proxy_port();
        if port == 0 {
            return Err(HarnessError::Other(format!(
                "Installing the Claude Agent SDK failed: {PROXY_NOT_RUNNING}"
            )));
        }
        // The host's own `npm_config_*` (any case) must not win over ours
        for name in npm_config_names(std::env::vars().map(|(name, _)| name)) {
            command.env_remove(name);
        }
        command.envs(session.host_npm_env(port));
    }
    command
        .current_dir(dir)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        command.creation_flags(0x0800_0000);
    }
    let output = tokio::time::timeout(INSTALL_TIMEOUT, command.output())
        .await
        .map_err(|_| HarnessError::Timeout(INSTALL_TIMEOUT))?
        .map_err(|e| HarnessError::Spawn(format!("npm install: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr = match &session {
            Some(session) => session.mask(&stderr),
            None => stderr.into_owned(),
        };
        let detail: String = stderr.chars().take(600).collect();
        let registry = session
            .as_ref()
            .and_then(|s| s.registries().npm.as_ref())
            .map(|npm| (npm.url.as_str(), npm.found_on_host()));
        return Err(HarnessError::Other(install_failed(detail.trim(), registry)));
    }
    log::info!("Installed {SDK_PACKAGE}@{SDK_VERSION}");
    Ok(())
}

const PROXY_NOT_RUNNING: &str =
    "Nandi's egress proxy isn't running yet, and a company npm registry is set. Restart Nandi and try again.";

/// The names among `names` that npm reads as config (`npm_config_*`, any case)
fn npm_config_names(names: impl Iterator<Item = String>) -> Vec<String> {
    names
        .filter(|name| name.to_ascii_lowercase().starts_with("npm_config_"))
        .collect()
}

/// A scope name (`@acme`) safe to put in an argument
fn valid_scope(scope: &str) -> bool {
    scope.strip_prefix('@').is_some_and(|name| {
        !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    })
}

/// The `npm install` arguments. Through the company registry the `@anthropic-ai`
/// scope is pinned to it too, so a scoped line in the user's `~/.npmrc` can't
/// send the SDK elsewhere, and so is each scope the host's npm config names
/// (the proxy serves those scopes' registries on the virtual host). No
/// secret goes on the command line. `--no-package-lock`: an old lock's
/// resolved URLs would go around the registry.
fn install_args(through_registry: bool, host_scopes: &[String]) -> Vec<String> {
    let mut args: Vec<String> = [
        "install",
        "--omit=optional",
        "--no-audit",
        "--no-fund",
        "--no-package-lock",
        "--loglevel=error",
    ]
    .map(String::from)
    .into();
    if through_registry {
        args.push(format!("--@anthropic-ai:registry=http://{NPM_HOST}/"));
        for scope in host_scopes {
            if valid_scope(scope) && scope != "@anthropic-ai" {
                args.push(format!("--{scope}:registry=http://{NPM_HOST}/"));
            }
        }
    }
    args
}

/// What a failed install says. With a company npm registry it names that:
/// one set in Settings › Package registries (as `images::tools` does), or one
/// found in this computer's npm config. `registry` is its URL and whether
/// the host's config named it.
fn install_failed(detail: &str, registry: Option<(&str, bool)>) -> String {
    match registry {
        Some((url, true)) => format!(
            "Installing the Claude Agent SDK failed: {detail}. Check your npm config (~/.npmrc): the registry it names ({url}) and its login."
        ),
        Some((url, false)) => format!(
            "Installing the Claude Agent SDK failed: {detail}. Check the company's npm registry ({url}) and that its Lock box entry works (Settings › Package registries › Test)."
        ),
        None => {
            let lower = detail.to_lowercase();
            if lower.contains("e401") || lower.contains("e403") {
                format!(
                    "This computer's own npm was refused (401). Nandi uses your npm settings for this install. Check with `npm view left-pad version` in a terminal, then fix the login in your .npmrc (an expired token, or an old `_auth` line for registry.npmjs.org), or set your company's npm registry in Settings › Package registries. Installing the Claude Agent SDK failed: {detail}"
                )
            } else {
                format!("Installing the Claude Agent SDK failed: {detail}")
            }
        }
    }
}

/// The bridge's first line
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct BridgeConfig<'a> {
    claude_path: String,
    cwd: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<&'a str>,
    system_prompt: &'a str,
    prompt: &'a str,
}

/// One line from the bridge
#[derive(Debug, Clone, PartialEq)]
enum BridgeLine {
    /// The SDK loaded
    Ready,
    Update(AcpSessionUpdate),
    /// Informational (`sessionInfo`) or unknown
    Other,
}

fn parse_line(line: &str) -> Result<BridgeLine, HarnessError> {
    let value: Value = serde_json::from_str(line)
        .map_err(|e| HarnessError::Protocol(format!("bad line from the bridge: {e}")))?;
    Ok(match value.get("kind").and_then(Value::as_str) {
        Some("ready") => BridgeLine::Ready,
        Some(
            "messageDelta" | "thinkingDelta" | "toolCallStarted" | "toolCallFinished"
            | "turnFinished" | "permissionRequest" | "error",
        ) => BridgeLine::Update(
            serde_json::from_value(value)
                .map_err(|e| HarnessError::Protocol(format!("bad update from the bridge: {e}")))?,
        ),
        _ => BridgeLine::Other,
    })
}

/// A running bridge, past its `ready` line
struct Bridge {
    process: SpawnedHarness,
    lines: Lines<BufReader<ChildStdout>>,
}

async fn spawn_bridge(
    env: &DetectEnv,
    readiness: Readiness,
    working_dir: &Path,
    extra_env: &[(String, String)],
    config: BridgeConfig<'_>,
) -> Result<Bridge, HarnessError> {
    if let Some(problem) = readiness.problem() {
        return Err(problem);
    }
    let (Some(node), Some(claude)) = (readiness.node, readiness.claude) else {
        unreachable!("checked by problem()");
    };
    let script = ensure_bridge(env).await?;
    let config = BridgeConfig {
        claude_path: launchable(&claude)?.display().to_string(),
        ..config
    };
    // The one harness process on the host: Nandi's own tool-less model call
    // (no tools, no settings, one turn; see the module docs). Agents' CLIs
    // run only in their container (`adapter::spawn_in_container`).
    let program = node.display().to_string();
    let mut command = tokio::process::Command::new(&program);
    command.arg(&script).current_dir(working_dir);
    host_load::record_launch("llm-bridge");
    let mut process = spawn_piped(command, &bridge_env(extra_env), &program, None)?;
    let (Some(mut stdin), Some(stdout)) = (process.child.stdin.take(), process.child.stdout.take())
    else {
        return Err(HarnessError::Spawn("no stdio".to_string()));
    };
    let line = serde_json::to_string(&config).map_err(|e| HarnessError::Other(e.to_string()))?;
    stdin.write_all(format!("{line}\n").as_bytes()).await?;
    stdin.flush().await?;
    // The config is all the bridge reads
    drop(stdin);
    let mut lines = BufReader::new(stdout).lines();
    let ready = tokio::time::timeout(READY_TIMEOUT, async {
        loop {
            match lines.next_line().await? {
                None => return Err(HarnessError::Exited(None)),
                Some(line) if line.trim().is_empty() => continue,
                Some(line) => match parse_line(&line)? {
                    BridgeLine::Ready => return Ok(()),
                    BridgeLine::Update(AcpSessionUpdate::Error { message }) => {
                        return Err(HarnessError::Other(message))
                    }
                    _ => continue,
                },
            }
        }
    })
    .await
    .unwrap_or(Err(HarnessError::Timeout(READY_TIMEOUT)));
    if let Err(error) = ready {
        let detail = process.stderr_summary();
        let _ = process.child.start_kill();
        return Err(match detail {
            Some(detail) => HarnessError::Other(format!("{error}: {detail}")),
            None => error,
        });
    }
    Ok(Bridge { process, lines })
}

// ---------------------------------------------------------------------------
// Completions
// ---------------------------------------------------------------------------

/// One completion's answer
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Completion {
    pub text: String,
    pub stop_reason: String,
    pub usage: AcpUsage,
}

/// One tool-less completion on Claude Code: `system` as the whole system
/// prompt, `prompt` as the user turn. Text deltas go to `text` as they
/// arrive. Dropping the future kills the bridge.
pub async fn complete(
    system: &str,
    prompt: &str,
    model: Option<&str>,
    text: Option<mpsc::Sender<String>>,
) -> Result<Completion, String> {
    let _slot = call_slot(&CALL_SLOTS).await;
    let env = DetectEnv::current();
    // An empty folder: Claude Code finds no project there
    let cwd = bridge_dir()?.join("scratch");
    tokio::fs::create_dir_all(&cwd)
        .await
        .map_err(|e| format!("Could not create {}: {e}", cwd.display()))?;
    // One look at the machine per call (cached for `READINESS_TTL`)
    let readiness = readiness();
    let sign_in = readiness.sign_in_env();
    let spawn_started = Instant::now();
    let mut bridge = spawn_bridge(
        &env,
        readiness,
        &cwd,
        &sign_in,
        BridgeConfig {
            claude_path: String::new(),
            cwd: cwd.display().to_string(),
            model,
            system_prompt: system,
            prompt,
        },
    )
    .await
    .map_err(|e| format!("Claude Code: {e}"))?;
    host_load::note_spawn(spawn_started.elapsed());
    let read = async {
        let mut completion = Completion::default();
        while let Some(line) = bridge.lines.next_line().await.map_err(|e| e.to_string())? {
            if line.trim().is_empty() {
                continue;
            }
            match parse_line(&line).map_err(|e| e.to_string())? {
                BridgeLine::Update(AcpSessionUpdate::MessageDelta { text: delta }) => {
                    if let Some(text) = &text {
                        let _ = text.send(delta.clone()).await;
                    }
                    completion.text.push_str(&delta);
                }
                BridgeLine::Update(AcpSessionUpdate::TurnFinished { stop_reason, usage }) => {
                    completion.stop_reason = stop_reason;
                    completion.usage = usage.unwrap_or_default();
                    return Ok(completion);
                }
                BridgeLine::Update(AcpSessionUpdate::Error { message }) => return Err(message),
                _ => {}
            }
        }
        Err(match bridge.process.stderr_summary() {
            Some(detail) => format!("Claude Code exited: {detail}"),
            None => "Claude Code exited before it answered".to_string(),
        })
    };
    let result = tokio::time::timeout(COMPLETE_TIMEOUT, read)
        .await
        .unwrap_or_else(|_| {
            Err(format!(
                "Claude Code did not answer within {}s",
                COMPLETE_TIMEOUT.as_secs()
            ))
        });
    let _ = bridge.process.child.start_kill();
    result.map_err(|e| format!("Claude Code: {e}"))
}

/// How many shims deep `shim_target` follows (yarn's shim calls npm's)
const SHIM_HOPS: usize = 4;

/// A `.cmd`/`.bat` file: Node refuses to spawn one without a shell
/// (EINVAL, CVE-2024-27980)
fn is_batch_script(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"))
}

/// What a `.cmd`/`.bat` shim (npm, pnpm, yarn) launches: its `claude.exe`
/// or `cli.js`, following a shim that calls another shim. npm installs
/// `claude` on Windows as one, and the SDK spawns it without a shell.
/// Anything else, or a shim we can't read, is returned as it is
fn shim_target(path: &Path) -> PathBuf {
    let mut current = path.to_path_buf();
    for _ in 0..SHIM_HOPS {
        match shim_step(&current) {
            Some(next) => current = next,
            None => break,
        }
    }
    current
}

/// One shim's target, if `path` is a shim naming one that exists
fn shim_step(path: &Path) -> Option<PathBuf> {
    if !is_batch_script(path) {
        return None;
    }
    let dir = path.parent()?;
    let script = std::fs::read_to_string(path).ok()?;
    script
        .split('"')
        .filter_map(|quoted| {
            let lower = quoted.to_ascii_lowercase();
            // A shim may also name the node.exe it runs the script with
            let launched = [".exe", ".js", ".mjs", ".cjs", ".cmd", ".bat"]
                .iter()
                .any(|ext| lower.ends_with(ext))
                && !lower.ends_with("node.exe");
            if !launched {
                return None;
            }
            match quoted
                .strip_prefix("%dp0%")
                .or_else(|| quoted.strip_prefix("%~dp0"))
            {
                Some(rest) => Some(
                    rest.split(['\\', '/'])
                        .filter(|part| !part.is_empty())
                        .fold(dir.to_path_buf(), |path, part| path.join(part)),
                ),
                None => Some(PathBuf::from(quoted)).filter(|target| target.is_absolute()),
            }
        })
        .find(|target| names_claude(target) && target.is_file() && target != path)
}

/// Only Claude Code's own files: a shim that runs `cmd.exe /c ...` must not
/// resolve to `cmd.exe`, nor another package's `cli.js`. A `cli.js` counts
/// only in a folder named for Claude (`@anthropic-ai/claude-code/cli.js`)
fn names_claude(target: &Path) -> bool {
    let lower = |name: Option<&std::ffi::OsStr>| {
        name.and_then(|name| name.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default()
    };
    let name = lower(target.file_name());
    let folder = lower(target.parent().and_then(Path::file_name));
    name.contains("claude") || (name == "cli.js" && folder.contains("claude"))
}

/// Says so when Claude Code is still a shim after `shim_target`, instead of
/// letting the SDK fail with `spawn EINVAL`
fn launchable(claude: &Path) -> Result<PathBuf, HarnessError> {
    let target = shim_target(claude);
    if is_batch_script(&target) {
        return Err(HarnessError::Other(format!(
            "Claude Code at {} is a script Nandi can't start directly. Install it with \
             Claude Code's native installer, or with `npm install -g @anthropic-ai/claude-code`, \
             then try again",
            claude.display()
        )));
    }
    Ok(target)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_install_pins_the_sdk_scope_only_through_a_company_registry() {
        assert!(!super::install_args(false, &[])
            .iter()
            .any(|a| a.contains("registry")));
        let args = super::install_args(true, &[]);
        assert!(args.contains(&"--@anthropic-ai:registry=http://npm.nandi.internal/".to_string()));
        assert!(args
            .iter()
            .all(|a| !a.contains('@') || a.starts_with("--@anthropic-ai:registry=")));
        assert!(args.contains(&"--no-package-lock".to_string()));
        assert!(args.contains(&"--omit=optional".to_string()));
    }

    #[test]
    fn host_scopes_are_pinned_through_the_virtual_host() {
        let scopes = [
            "@acme".to_string(),
            "@bad scope".to_string(),
            "@anthropic-ai".to_string(),
        ];
        let args = super::install_args(true, &scopes);
        assert!(args.contains(&"--@acme:registry=http://npm.nandi.internal/".to_string()));
        assert!(!args.iter().any(|a| a.contains("bad scope")));
        assert_eq!(
            args.iter()
                .filter(|a| a.starts_with("--@anthropic-ai:"))
                .count(),
            1
        );
        // Without a registry no scope is touched
        assert!(!super::install_args(false, &scopes)
            .iter()
            .any(|a| a.contains("@acme")));
    }

    #[test]
    fn every_npm_config_variable_is_dropped_whatever_its_case() {
        let names = [
            "PATH",
            "NPM_CONFIG_REGISTRY",
            "npm_config_userconfig",
            "Npm_Config_Https_Proxy",
            "NPM_TOKEN",
            "HOME",
        ]
        .map(String::from);
        assert_eq!(
            super::npm_config_names(names.into_iter()),
            [
                "NPM_CONFIG_REGISTRY",
                "npm_config_userconfig",
                "Npm_Config_Https_Proxy"
            ]
        );
    }

    #[test]
    fn a_failed_install_names_the_company_registry_when_one_is_set() {
        let refused = super::install_failed("npm error code E401", None);
        assert!(refused.starts_with("This computer's own npm was refused (401)"));
        assert!(refused.ends_with("npm error code E401"));
        assert!(super::install_failed("npm error code e403", None).contains("refused"));
        let plain = super::install_failed("ENOTFOUND", None);
        assert!(plain.contains("ENOTFOUND") && !plain.contains("Package registries"));
        let company = super::install_failed("E401", Some(("https://art.example.com/npm/", false)));
        assert!(company.contains("https://art.example.com/npm/"));
        assert!(company.contains("Settings › Package registries › Test"));
        let host = super::install_failed("E401", Some(("https://art.example.com/npm/", true)));
        assert!(host.contains("your npm config (~/.npmrc)") && !host.contains("Lock box"));
    }

    use super::*;

    #[test]
    fn an_npm_shim_resolves_to_what_it_launches() {
        let dir = tempfile::tempdir().unwrap();
        let pkg = dir
            .path()
            .join("node_modules")
            .join("@anthropic-ai")
            .join("claude-code");
        let bin = pkg.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("claude.exe"), "").unwrap();
        let exe_shim = dir.path().join("claude.cmd");
        std::fs::write(
            &exe_shim,
            "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n:start\r\nSETLOCAL\r\nCALL :find_dp0\r\n\"%dp0%\\node_modules\\@anthropic-ai\\claude-code\\bin\\claude.exe\"   %*\r\n",
        )
        .unwrap();
        assert_eq!(shim_target(&exe_shim), bin.join("claude.exe"));

        // An older install runs cli.js with node, maybe a node.exe beside it
        std::fs::write(pkg.join("cli.js"), "").unwrap();
        std::fs::write(dir.path().join("node.exe"), "").unwrap();
        let js_shim = dir.path().join("old.cmd");
        std::fs::write(
            &js_shim,
            "IF EXIST \"%dp0%\\node.exe\" (\r\n  SET \"_prog=%dp0%\\node.exe\"\r\n) ELSE (\r\n  SET \"_prog=node\"\r\n)\r\n\"%_prog%\"  \"%dp0%\\node_modules\\@anthropic-ai\\claude-code\\cli.js\" %*\r\n",
        )
        .unwrap();
        assert_eq!(shim_target(&js_shim), pkg.join("cli.js"));

        // Not a shim, or a shim pointing at nothing that exists: unchanged
        let exe = bin.join("claude.exe");
        assert_eq!(shim_target(&exe), exe);
        let broken = dir.path().join("broken.cmd");
        std::fs::write(&broken, "\"%dp0%\\missing\\claude.exe\" %*").unwrap();
        assert_eq!(shim_target(&broken), broken);
    }

    #[test]
    fn a_shim_calling_a_shim_resolves_to_the_end() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("npm");
        std::fs::create_dir_all(bin.join("node_modules")).unwrap();
        let exe = bin.join("node_modules").join("claude.exe");
        std::fs::write(&exe, "").unwrap();
        let npm_shim = bin.join("claude.cmd");
        std::fs::write(&npm_shim, "\"%dp0%\\node_modules\\claude.exe\" %*").unwrap();
        // yarn's global shim calls the npm-style one, by a relative path
        let yarn = dir.path().join("yarn");
        std::fs::create_dir_all(&yarn).unwrap();
        let yarn_shim = yarn.join("claude.cmd");
        std::fs::write(&yarn_shim, "@\"%~dp0\\..\\npm\\claude.cmd\" %*\r\n").unwrap();
        assert_eq!(
            shim_target(&yarn_shim).canonicalize().unwrap(),
            exe.canonicalize().unwrap()
        );
        // A shim naming its target by an absolute path
        let absolute = dir.path().join("abs.cmd");
        std::fs::write(&absolute, format!("@\"{}\" %*\r\n", exe.display())).unwrap();
        assert_eq!(shim_target(&absolute), exe);
        assert_eq!(launchable(&absolute).unwrap(), exe);
        // A shim naming itself doesn't loop
        let selfish = dir.path().join("self.cmd");
        std::fs::write(&selfish, format!("@\"{}\" %*\r\n", selfish.display())).unwrap();
        assert_eq!(shim_target(&selfish), selfish);
        // A shim that runs some other program is not resolved to it
        let cmd_exe = dir.path().join("cmd.exe");
        std::fs::write(&cmd_exe, "").unwrap();
        let wrapper = dir.path().join("wrapper.cmd");
        std::fs::write(
            &wrapper,
            format!("@\"{}\" /c claude %*\r\n", cmd_exe.display()),
        )
        .unwrap();
        assert_eq!(shim_target(&wrapper), wrapper);
        assert!(launchable(&wrapper).is_err());
        // Nor to another package's cli.js
        let other_pkg = dir.path().join("some-other-package");
        std::fs::create_dir_all(&other_pkg).unwrap();
        std::fs::write(other_pkg.join("cli.js"), "").unwrap();
        let other_shim = dir.path().join("other.cmd");
        std::fs::write(&other_shim, "\"%dp0%\\some-other-package\\cli.js\" %*\r\n").unwrap();
        assert_eq!(shim_target(&other_shim), other_shim);
    }

    #[test]
    fn a_shim_nandi_cannot_resolve_is_named_not_spawned() {
        let dir = tempfile::tempdir().unwrap();
        let shim = dir.path().join("claude.cmd");
        std::fs::write(&shim, "@call %SOME_TOOL% claude %*\r\n").unwrap();
        let error = launchable(&shim).unwrap_err().to_string();
        assert!(
            error.contains("claude.cmd") && error.contains("native installer"),
            "{error}"
        );
        let readiness = Readiness {
            claude: Some(shim),
            node: Some("node".into()),
            signed_in: true,
            bedrock: None,
        };
        assert!(!readiness.usable());
        assert!(matches!(readiness.problem(), Some(HarnessError::Other(_))));
    }

    #[test]
    fn bridge_lines_parse_into_updates() {
        assert_eq!(
            parse_line(r#"{"kind":"ready"}"#).unwrap(),
            BridgeLine::Ready
        );
        assert_eq!(
            parse_line(r#"{"kind":"sessionInfo","sessionId":"s"}"#).unwrap(),
            BridgeLine::Other
        );
        assert_eq!(
            parse_line(r#"{"kind":"messageDelta","text":"hi"}"#).unwrap(),
            BridgeLine::Update(AcpSessionUpdate::MessageDelta { text: "hi".into() })
        );
        assert_eq!(
            parse_line(
                r#"{"kind":"turnFinished","stopReason":"end_turn","usage":{"inputTokens":3,"outputTokens":2,"cachedInputTokens":1,"costUsd":null}}"#
            )
            .unwrap(),
            BridgeLine::Update(AcpSessionUpdate::TurnFinished {
                stop_reason: "end_turn".into(),
                usage: Some(AcpUsage {
                    input_tokens: 3,
                    output_tokens: 2,
                    cached_input_tokens: 1,
                    cost_usd: None,
                }),
            })
        );
        assert!(matches!(
            parse_line(
                r#"{"kind":"toolCallStarted","toolCallId":"t1","title":"Bash: ls","toolKind":"execute","input":{"command":"ls"}}"#
            )
            .unwrap(),
            BridgeLine::Update(AcpSessionUpdate::ToolCallStarted { tool_kind: Some(k), .. }) if k == "execute"
        ));
        assert!(parse_line("not json").is_err());
    }

    #[test]
    fn readiness_says_what_is_missing() {
        let home = tempfile::tempdir().unwrap();
        let env = DetectEnv {
            home: home.path().to_path_buf(),
            path: Some(home.path().as_os_str().to_owned()),
            vars: Default::default(),
        };
        let readiness = Readiness::check(&env);
        assert!(!readiness.usable());
        assert!(matches!(
            readiness.problem(),
            Some(HarnessError::NotInstalled(what)) if what == "Claude Code"
        ));
        let no_node = Readiness {
            claude: Some("claude".into()),
            node: None,
            signed_in: true,
            bedrock: None,
        };
        assert!(matches!(
            no_node.problem(),
            Some(HarnessError::NotInstalled(what)) if what.contains("Node.js")
        ));
        let signed_out = Readiness {
            node: Some("node".into()),
            signed_in: false,
            ..no_node.clone()
        };
        assert!(matches!(signed_out.problem(), Some(HarnessError::Auth(_))));
        let ready = Readiness {
            signed_in: true,
            ..signed_out.clone()
        };
        assert!(ready.usable() && ready.problem().is_none());
        assert!(ready.sign_in_env().is_empty(), "Claude Code's own sign-in");
        // The team's Bedrock choice is enough without a Claude login
        let bedrock = Readiness {
            bedrock: Some(BedrockRoute {
                aws_profile: Some("acme-dev".into()),
                aws_region: Some("us-east-1".into()),
            }),
            ..signed_out
        };
        assert!(bedrock.usable() && bedrock.problem().is_none());
        assert_eq!(
            bedrock.sign_in_env(),
            vec![
                ("CLAUDE_CODE_USE_BEDROCK".to_string(), "1".to_string()),
                ("AWS_PROFILE".to_string(), "acme-dev".to_string()),
                ("AWS_REGION".to_string(), "us-east-1".to_string()),
            ]
        );
    }

    #[test]
    fn the_embedded_package_pins_the_sdk_version() {
        let package: Value = serde_json::from_str(PACKAGE_JSON).unwrap();
        assert_eq!(package["dependencies"][SDK_PACKAGE], SDK_VERSION);
        assert!(BRIDGE_JS.contains(SDK_PACKAGE));
    }

    /// Live, on a machine where `claude` is signed in (installs the SDK):
    /// `NANDI_HOME=<tmp> cargo test live_completion -- --ignored`
    #[tokio::test]
    #[ignore]
    async fn live_completion_on_this_machine() {
        let (tx, mut rx) = mpsc::channel(64);
        let completion = complete(
            "Answer in one word.",
            "What is the capital of France?",
            Some("haiku"),
            Some(tx),
        )
        .await
        .unwrap();
        assert!(completion.text.contains("Paris"), "{completion:?}");
        assert_eq!(completion.stop_reason, "end_turn");
        assert!(completion.usage.output_tokens > 0);
        let mut streamed = String::new();
        while let Ok(delta) = rx.try_recv() {
            streamed.push_str(&delta);
        }
        assert_eq!(streamed, completion.text);
    }

    #[test]
    fn the_bridge_gets_the_quiet_switches_after_the_sign_in() {
        let env = bridge_env(&[("AWS_PROFILE".to_string(), "team".to_string())]);
        assert_eq!(env[0], ("AWS_PROFILE".to_string(), "team".to_string()));
        for name in [
            "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC",
            "DISABLE_AUTOUPDATER",
        ] {
            assert!(
                env.contains(&(name.to_string(), "1".to_string())),
                "{name} missing"
            );
        }
        assert!(!env.iter().any(|(k, _)| k == "DISABLE_UPDATES"));
    }

    #[tokio::test]
    async fn no_more_than_the_slots_run_at_once_and_the_rest_wait_in_order() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        let slots = Arc::new(tokio::sync::Semaphore::new(2));
        let running = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let started = Arc::new(Mutex::new(Vec::new()));
        let mut tasks = Vec::new();
        for id in 0..5 {
            // Each waits in line before the next is spawned
            let (slots, running, peak, started) = (
                slots.clone(),
                running.clone(),
                peak.clone(),
                started.clone(),
            );
            tasks.push(tokio::spawn(async move {
                let _slot = call_slot(&slots).await;
                started.lock().unwrap().push(id);
                let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(20)).await;
                running.fetch_sub(1, Ordering::SeqCst);
            }));
            tokio::task::yield_now().await;
        }
        for task in tasks {
            task.await.unwrap();
        }
        assert_eq!(peak.load(Ordering::SeqCst), 2);
        assert_eq!(*started.lock().unwrap(), vec![0, 1, 2, 3, 4]);
    }

    #[test]
    fn usable_is_off_in_tests_unless_a_test_turns_it_on() {
        assert!(!usable());
        set_usable_for_tests(true);
        assert!(usable());
        set_usable_for_tests(false);
    }
}
