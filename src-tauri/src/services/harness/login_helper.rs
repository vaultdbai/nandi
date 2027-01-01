//! Runs the AWS login helper (`domain::login_helper`) on the host, as the
//! person, when the person asks (Settings › Cloud credentials › Renew).
//! Agents never trigger it and never see what it prints.
//!
//! - The definition lives in settings.yaml; the person's approval is its hash,
//!   in the OS keyring ([`APPROVED_ENTRY`]). A definition edited since it was
//!   approved doesn't run.
//! - The program is started directly with an argument array, never through a
//!   shell, with a cleared environment ([`login_env`]) and `AWS_PROFILE` set.
//! - The timeout kills the whole process tree.
//! - Success is the existing AWS whoami (STS `GetCallerIdentity`) on the
//!   profile, never the tool's output.
//! - Every run goes to `~/.nandi/local/logs/aws-login-helper.log` (hash
//!   chained, metadata and a scrubbed output tail only).

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use specta::Type;
use tokio::io::AsyncReadExt;

use super::aws_auth::CredentialStatus;
use crate::db::{now_ms, ts};
use crate::model::Timestamp;
use crate::services::domain::login_helper::{scrubbed_tail, LoginHelper};
use crate::services::secrets::Secrets;
use crate::services::AppState;
use crate::utils::nandi_config;

/// The keyring entry holding the approved definition's hash
pub const APPROVED_ENTRY: &str = "nandi.aws.login_helper.approved";
pub const LOG_FILE: &str = "aws-login-helper.log";

/// The most output kept in memory while the helper runs
const CAPTURE_BYTES: usize = 64 * 1024;

/// Host variables a login tool needs: finding programs, the home and app
/// data folders, temp files, the user's name, the AWS files, the company
/// proxy and CA, and (Linux) opening the browser
const KEPT_VARS: [&str; 21] = [
    "PATH",
    "PATHEXT",
    "SYSTEMROOT",
    "WINDIR",
    "USERPROFILE",
    "HOME",
    "APPDATA",
    "LOCALAPPDATA",
    "TEMP",
    "TMP",
    "USERNAME",
    "USER",
    "AWS_CONFIG_FILE",
    "AWS_SHARED_CREDENTIALS_FILE",
    "AWS_CA_BUNDLE",
    "HTTPS_PROXY",
    "HTTP_PROXY",
    "NO_PROXY",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XDG_RUNTIME_DIR",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum LoginHelperOutcome {
    /// It ran and AWS accepts the profile
    Ok,
    /// It ran, or tried to, and the profile still doesn't work
    Failed,
    /// It didn't run: the definition changed since it was approved
    Refused,
}

/// One run of the helper, as logged and as Settings shows it. No keys, no
/// tool output.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LoginHelperRun {
    pub name: String,
    pub hash: String,
    pub profile: String,
    pub started_at: Timestamp,
    pub finished_at: Timestamp,
    pub exit_code: Option<i32>,
    pub outcome: LoginHelperOutcome,
    pub account_id: Option<String>,
    pub arn: Option<String>,
    /// Why it failed, in plain words
    pub error: Option<String>,
}

/// Settings › Cloud credentials › Login helper
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LoginHelperSettings {
    pub helper: Option<LoginHelper>,
    /// The saved definition matches the hash the person approved
    pub approved: bool,
    pub last_run: Option<LoginHelperRun>,
}

// --- The environment and the program -----------------------------------------

fn same_name(a: &OsStr, b: &str) -> bool {
    if cfg!(windows) {
        a.to_string_lossy().eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

/// The helper's whole environment: the [`KEPT_VARS`] the host has, and
/// `AWS_PROFILE` set to the helper's profile
pub fn login_env(
    host: impl IntoIterator<Item = (OsString, OsString)>,
    profile: &str,
) -> Vec<(OsString, OsString)> {
    let mut env: Vec<(OsString, OsString)> = host
        .into_iter()
        .filter(|(name, _)| KEPT_VARS.iter().any(|kept| same_name(name, kept)))
        .collect();
    env.push(("AWS_PROFILE".into(), profile.into()));
    env
}

/// The program to start: an absolute path as given, or a bare name found
/// on `path`. Never a batch file, which Windows runs through `cmd.exe`.
pub fn resolve_program(program: &str, path: Option<&OsStr>) -> Result<PathBuf, String> {
    let found = if Path::new(program).is_absolute() {
        let path = PathBuf::from(program);
        if !path.is_file() {
            return Err(format!("{program} doesn't exist"));
        }
        path
    } else {
        let cwd = std::env::current_dir().unwrap_or_default();
        which::which_in(program, path, cwd)
            .map_err(|_| format!("{program} isn't on PATH. Use its full path."))?
    };
    let extension = found
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase());
    if matches!(extension.as_deref(), Some("bat" | "cmd")) {
        return Err(format!(
            "{} is a batch file, which Windows runs through cmd.exe. Use the program it starts.",
            found.display()
        ));
    }
    Ok(found)
}

// --- Running -------------------------------------------------------------------

/// What to start
#[derive(Debug, Clone)]
pub struct Launch {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(OsString, OsString)>,
    pub visible: bool,
    pub timeout: Duration,
}

/// How the helper ended
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Exit {
    Code(i32),
    /// Ended without a code (a signal)
    Stopped,
    TimedOut,
    /// It never started
    NotStarted(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ran {
    pub exit: Exit,
    /// Scrubbed; empty for a visible helper, whose output is its window's
    pub tail: String,
}

fn spawn(launch: &Launch) -> std::io::Result<tokio::process::Child> {
    let mut command = tokio::process::Command::new(&launch.program);
    command
        .args(&launch.args)
        .env_clear()
        .envs(launch.env.iter().map(|(k, v)| (k, v)))
        .kill_on_drop(true);
    if let Some(home) = launch
        .env
        .iter()
        .find(|(k, _)| same_name(k, "USERPROFILE") || same_name(k, "HOME"))
    {
        command.current_dir(&home.1);
    }
    #[cfg(windows)]
    {
        const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        if launch.visible {
            // Its own console: the person answers its prompts there
            command.creation_flags(CREATE_NEW_CONSOLE);
        } else {
            command.creation_flags(CREATE_NO_WINDOW);
        }
    }
    #[cfg(unix)]
    {
        // Its own process group, so a timeout kills its children too
        command.process_group(0);
    }
    if cfg!(windows) && launch.visible {
        command
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit());
    } else {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
    }
    crate::services::host_load::record_launch("aws-login-helper");
    command.spawn()
}

/// Kills the helper and everything it started
async fn kill_tree(child: &mut tokio::process::Child) {
    if let Some(pid) = child.id() {
        #[cfg(windows)]
        {
            let taskkill = std::env::var_os("SystemRoot")
                .map(|root| PathBuf::from(root).join("System32").join("taskkill.exe"))
                .unwrap_or_else(|| PathBuf::from("taskkill.exe"));
            let mut command = tokio::process::Command::new(taskkill);
            command
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(0x0800_0000);
            if let Err(e) = command.status().await {
                log::warn!("taskkill {pid} failed: {e}");
            }
        }
        #[cfg(unix)]
        {
            let killed = tokio::process::Command::new("kill")
                .args(["-KILL", "--", &format!("-{pid}")])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await;
            if let Err(e) = killed {
                log::warn!("kill -{pid} failed: {e}");
            }
        }
    }
    if let Err(e) = child.kill().await {
        log::debug!("Login helper already gone: {e}");
    }
}

/// Keeps the newest [`CAPTURE_BYTES`] of a stream
fn capture(
    stream: impl tokio::io::AsyncRead + Send + Unpin + 'static,
    into: Arc<Mutex<Vec<u8>>>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut stream = stream;
        let mut buf = [0u8; 4096];
        while let Ok(n) = stream.read(&mut buf).await {
            if n == 0 {
                break;
            }
            if let Ok(mut out) = into.lock() {
                out.extend_from_slice(&buf[..n]);
                let len = out.len();
                if len > CAPTURE_BYTES {
                    out.drain(..len - CAPTURE_BYTES);
                }
            }
        }
    })
}

/// Starts the helper and waits for it, up to its timeout
pub async fn run(launch: &Launch) -> Ran {
    let mut child = match spawn(launch) {
        Ok(child) => child,
        Err(e) => {
            return Ran {
                exit: Exit::NotStarted(format!(
                    "Could not start {}: {e}",
                    launch.program.display()
                )),
                tail: String::new(),
            }
        }
    };
    let output = Arc::new(Mutex::new(Vec::new()));
    let readers: Vec<_> = [
        child.stdout.take().map(|s| capture(s, output.clone())),
        child.stderr.take().map(|s| capture(s, output.clone())),
    ]
    .into_iter()
    .flatten()
    .collect();

    let exit = match tokio::time::timeout(launch.timeout, child.wait()).await {
        Ok(Ok(status)) => status.code().map_or(Exit::Stopped, Exit::Code),
        Ok(Err(e)) => Exit::NotStarted(e.to_string()),
        Err(_) => {
            kill_tree(&mut child).await;
            Exit::TimedOut
        }
    };
    // A grandchild may still hold the pipes open: don't wait on it
    for mut reader in readers {
        if tokio::time::timeout(Duration::from_secs(2), &mut reader)
            .await
            .is_err()
        {
            log::debug!("Login helper output still open after exit");
            reader.abort();
        }
    }
    let text = output
        .lock()
        .map(|o| String::from_utf8_lossy(&o).into_owned())
        .unwrap_or_default();
    Ran {
        exit,
        tail: scrubbed_tail(&text),
    }
}

// --- The result ------------------------------------------------------------------

/// What a run means: the exit, then (after a clean exit) whoami's answer
pub fn outcome(
    exit: &Exit,
    timeout_secs: u32,
    profile: &str,
    whoami: Option<&CredentialStatus>,
) -> (
    LoginHelperOutcome,
    Option<String>,
    Option<String>,
    Option<String>,
) {
    let failed = |why: String| (LoginHelperOutcome::Failed, None, None, Some(why));
    match exit {
        Exit::NotStarted(why) => failed(why.clone()),
        Exit::TimedOut => failed(format!(
            "The login helper didn't finish within {timeout_secs} seconds, so Nandi stopped it."
        )),
        Exit::Stopped => failed("The login helper was stopped before it finished.".to_string()),
        Exit::Code(code) if *code != 0 => {
            failed(format!("The login helper exited with code {code}."))
        }
        Exit::Code(_) => match whoami {
            Some(status) if status.valid && status.account_id.is_some() => (
                LoginHelperOutcome::Ok,
                status.account_id.clone(),
                status.arn.clone(),
                None,
            ),
            Some(status) => failed(format!(
                "The login helper finished, but AWS still doesn't accept profile '{profile}': {}",
                status.error.as_deref().unwrap_or("no identity came back")
            )),
            None => failed(format!(
                "The login helper finished, but profile '{profile}' couldn't be checked."
            )),
        },
    }
}

/// The hash to run under, or why the helper may not run
pub fn approved_hash(helper: &LoginHelper, approved: Option<&str>) -> Result<String, String> {
    let hash = helper.hash();
    match approved {
        Some(approved) if approved == hash => Ok(hash),
        Some(_) => Err(
            "The login helper changed since you approved it. Check it in Settings › Cloud credentials and save it again."
                .to_string(),
        ),
        None => Err(
            "The login helper isn't approved yet. Check it in Settings › Cloud credentials and save it."
                .to_string(),
        ),
    }
}

// --- The log ----------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LogEntry<'a> {
    timestamp: i64,
    kind: &'static str,
    #[serde(flatten)]
    run: &'a LoginHelperRun,
    /// The helper's last output, scrubbed; local only
    output_tail: &'a str,
}

fn log_path() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    nandi_config::logs_dir().ok().map(|dir| dir.join(LOG_FILE))
}

async fn record(path: Option<PathBuf>, run: &LoginHelperRun, tail: &str) {
    let Some(path) = path else {
        return;
    };
    let entry = LogEntry {
        timestamp: now_ms(),
        kind: "aws_login_helper",
        run,
        output_tail: tail,
    };
    crate::audit::append(path, &entry).await;
}

/// The newest run in the log at `path`
fn last_run_in(path: &Path) -> Option<LoginHelperRun> {
    let text = std::fs::read_to_string(path).ok()?;
    text.lines()
        .rev()
        .find_map(|line| serde_json::from_str::<LoginHelperRun>(line).ok())
}

// --- The service --------------------------------------------------------------------

/// One helper run at a time
static RUNNING: AtomicBool = AtomicBool::new(false);

struct RunningGuard;

impl RunningGuard {
    fn take() -> Result<Self, String> {
        RUNNING
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .map(|_| Self)
            .map_err(|_| "The login helper is already running.".to_string())
    }
}

impl Drop for RunningGuard {
    fn drop(&mut self) {
        RUNNING.store(false, Ordering::SeqCst);
    }
}

fn is_approved(secrets: &Secrets, helper: &LoginHelper) -> bool {
    let approved = secrets.get(APPROVED_ENTRY).ok().flatten();
    approved_hash(helper, approved.as_deref()).is_ok()
}

pub async fn settings(state: &AppState) -> Result<LoginHelperSettings, String> {
    let helper = state
        .store()
        .read(|repo| repo.settings().aws_login_helper().cloned());
    let approved = helper
        .as_ref()
        .is_some_and(|h| is_approved(state.secrets(), h));
    let last_run = match log_path() {
        Some(path) => tokio::task::spawn_blocking(move || last_run_in(&path))
            .await
            .unwrap_or(None),
        None => None,
    };
    Ok(LoginHelperSettings {
        helper,
        approved,
        last_run,
    })
}

/// Saves the definition (settings.yaml) and records the person's approval
/// of it. `None` removes the helper and its approval.
pub async fn save(
    state: &AppState,
    helper: Option<LoginHelper>,
) -> Result<LoginHelperSettings, String> {
    use crate::services::domain::EntityKind;
    use crate::services::repos::SingletonRepository;

    let helper = helper
        .map(LoginHelper::validated)
        .transpose()
        .map_err(|e| e.to_string())?;
    let mut file = state.store().read(|repo| repo.settings().clone());
    file.set_aws_login_helper(helper.clone())
        .map_err(|e| e.to_string())?;
    let store = state.store().clone();
    tokio::task::spawn_blocking(move || {
        store.repos().settings.save(&file)?;
        store.commit(EntityKind::Settings, "settings")?;
        Ok::<_, String>(())
    })
    .await
    .map_err(|e| format!("Settings write failed: {e}"))??;
    match &helper {
        Some(helper) => state.secrets().set(APPROVED_ENTRY, &helper.hash())?,
        None => state.secrets().delete(APPROVED_ENTRY)?,
    }
    settings(state).await
}

/// Renew: runs the approved helper, then checks the profile with whoami.
/// Refused (and logged) when the definition changed since it was approved.
pub async fn renew(state: &AppState) -> Result<LoginHelperRun, String> {
    let helper = state
        .store()
        .read(|repo| repo.settings().aws_login_helper().cloned())
        .ok_or_else(|| "No login helper is set up.".to_string())?;
    let _running = RunningGuard::take()?;
    let started_at = ts(now_ms());
    let approved = state.secrets().get(APPROVED_ENTRY)?;
    let hash = match approved_hash(&helper, approved.as_deref()) {
        Ok(hash) => hash,
        Err(why) => {
            let run = LoginHelperRun {
                name: helper.name.clone(),
                hash: helper.hash(),
                profile: helper.profile.clone(),
                started_at,
                finished_at: ts(now_ms()),
                exit_code: None,
                outcome: LoginHelperOutcome::Refused,
                account_id: None,
                arn: None,
                error: Some(why),
            };
            record(log_path(), &run, "").await;
            return Ok(run);
        }
    };

    let host: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    let env = login_env(host, &helper.profile);
    let path = env
        .iter()
        .find(|(k, _)| same_name(k, "PATH"))
        .map(|(_, v)| v.clone());
    let ran = match (
        resolve_program(&helper.program, path.as_deref()),
        helper.filled_args().map_err(|e| e.to_string()),
    ) {
        (Ok(program), Ok(args)) => {
            run(&Launch {
                program,
                args,
                env,
                visible: helper.visible,
                timeout: Duration::from_secs(u64::from(helper.timeout_secs)),
            })
            .await
        }
        (Err(why), _) | (_, Err(why)) => Ran {
            exit: Exit::NotStarted(why),
            tail: String::new(),
        },
    };
    let whoami = match ran.exit {
        Exit::Code(0) => Some(
            state
                .aws_auth()
                .check(
                    Some(helper.profile.clone()),
                    helper.values.region.clone(),
                    true,
                )
                .await,
        ),
        _ => None,
    };
    let (outcome, account_id, arn, error) = outcome(
        &ran.exit,
        helper.timeout_secs,
        &helper.profile,
        whoami.as_ref(),
    );
    let run = LoginHelperRun {
        name: helper.name.clone(),
        hash,
        profile: helper.profile.clone(),
        started_at,
        finished_at: ts(now_ms()),
        exit_code: match ran.exit {
            Exit::Code(code) => Some(code),
            _ => None,
        },
        outcome,
        account_id,
        arn,
        error,
    };
    record(log_path(), &run, &ran.tail).await;
    Ok(run)
}

#[cfg(test)]
#[path = "login_helper_tests.rs"]
mod tests;
