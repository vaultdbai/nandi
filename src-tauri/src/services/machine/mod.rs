//! "Get your computer ready": is this computer ready for agents to act?
//!
//! Agents act only inside containers, so Docker is what lets them use
//! tools. Without it Nandi still works as a chat assistant; nothing here
//! blocks anything. This module checks, read-only, what's there:
//!
//! | Check            | Windows                        | macOS                          | Linux                                   |
//! | ---------------- | ------------------------------ | ------------------------------ | --------------------------------------- |
//! | `dockerInstalled`| Docker Desktop (registry/path) | `Docker.app`, the chip's build | Docker Engine or Desktop; Podman/rootless noted |
//! | `dockerRunning`  | API ping, then `docker version`, `docker desktop status`, the Desktop process | same | API ping, `systemctl is-active docker`, socket permission |
//! | `wsl`            | `wsl --version`, `wsl --status`| —                              | —                                       |
//! | `virtualization` | Hypervisor / firmware flag     | Apple silicon, or `kern.hv_support` | —                                  |
//! | `disk`           | free space where Docker keeps images (about 15 GB) | same       | same                                    |
//! | `images`         | Nandi's runtime image here, or its manifest reachable on ghcr.io | same | same                    |
//!
//! [`probe`] runs the commands (fixed arguments, no shell, short timeouts,
//! never elevated) and [`assess`] turns what they printed into
//! [`MachineCheck`]s: pure, with a fixture test for every state. The only
//! network call is the image check.
//!
//! Each check's actions are [`MachineAction::StartDocker`] (launches
//! Docker Desktop; no admin), links to official pages, and check again.
//! Phase 2 (Windows and macOS): [`ready::plan`] is the report's `plan`,
//! the steps that get the computer ready (`wsl --update` or `wsl
//! --install`, install Docker Desktop, start it). The user approves them
//! once; [`install`] runs them. Linux stays phase 1.

pub mod assess;
pub mod install;
pub mod parse;
mod probe;
pub mod ready;

use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use specta::Type;

pub use parse::LinuxDistro;
pub use ready::ReadyStep;

use crate::services::problems::{self, ProblemCode, Report};
use crate::services::AppState;

/// About this much free space is needed for Nandi's images
pub const DISK_NEEDED_BYTES: u64 = 15 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum MachineOs {
    Windows,
    Macos,
    Linux,
    #[default]
    Other,
}

impl MachineOs {
    pub fn current() -> Self {
        match std::env::consts::OS {
            "windows" => Self::Windows,
            "macos" => Self::Macos,
            "linux" => Self::Linux,
            _ => Self::Other,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum CheckId {
    DockerInstalled,
    DockerRunning,
    Wsl,
    Virtualization,
    Disk,
    Images,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum CheckState {
    Ok,
    Missing,
    Stopped,
    NeedsUpdate,
    /// By policy, permissions, a proxy, the firmware or a failed engine
    Blocked,
    Unknown,
}

/// Why a check is in its state: the UI picks its sentence and steps by it
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum CheckReason {
    Ready,
    NotInstalled,
    /// macOS: the Intel build of Docker Desktop on Apple silicon
    WrongBuild,
    /// Linux: the `docker` command is Podman's
    Podman,
    /// Linux: only rootless Docker was found
    Rootless,
    /// Docker isn't installed, so it can't run
    NeedsDocker,
    NotRunning,
    Starting,
    /// "Docker Desktop is unable to start": the app is there, its engine failed
    DesktopFailed,
    /// Linux: permission denied on `/var/run/docker.sock`
    SocketPermission,
    /// The WSL built into Windows, or older than Docker needs
    OldWsl,
    KernelUpdate,
    VirtualizationOff,
    LowDisk,
    /// The runtime image is on this computer already
    Downloaded,
    Reachable,
    /// No answer from ghcr.io (offline, firewall, proxy)
    Unreachable,
    /// A certificate Nandi doesn't trust (often a company proxy)
    Certificate,
    /// The proxy wants a sign-in
    ProxyAuth,
    /// The registry refused (a company policy)
    Refused,
    /// Nandi couldn't tell
    NotChecked,
}

/// What the user can do about a check, in phase 1. Phase 2 adds the
/// approved installs and fixes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum MachineAction {
    /// Launches Docker Desktop (no admin rights)
    StartDocker,
    /// An official download or docs page
    OpenLink {
        url: String,
    },
    /// A corporate install portal or approved path from the signed managed policy
    OpenOrgInstall {
        dependency: String,
        url: String,
    },
    CheckAgain,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct MachineCheck {
    pub id: CheckId,
    pub state: CheckState,
    pub reason: CheckReason,
    /// What Nandi saw: a path, a version, the error line
    pub detail: String,
    pub actions: Vec<MachineAction>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct MachineReport {
    pub os: MachineOs,
    /// `x86_64`, `aarch64`
    pub arch: String,
    /// macOS on an M-series chip (even when Nandi runs under Rosetta)
    pub apple_silicon: bool,
    /// Linux: from `/etc/os-release`
    pub distro: Option<LinuxDistro>,
    pub checks: Vec<MachineCheck>,
    /// Docker answers: agents can act
    pub docker_ready: bool,
    /// Every check is `ok`
    pub ready: bool,
    /// RFC 3339
    pub checked_at: String,
    /// What "Get your computer ready" would run, in order (Windows, macOS)
    pub plan: Vec<ReadyStep>,
}

/// The slow, rarely-changing observations (WSL, virtualization, disk, the
/// registry) are reused for this long; Docker itself is asked every time
const SLOW_TTL: Duration = Duration::from_secs(60);

static SLOW: LazyLock<Mutex<Option<(Instant, probe::Slow)>>> = LazyLock::new(Mutex::default);

/// Checks this computer. `fresh` re-runs the slow checks too (the user
/// pressed Check again); otherwise they come from the last minute.
pub async fn check(fresh: bool) -> MachineReport {
    let os = MachineOs::current();
    let fast = probe::fast(os).await;
    let cached = SLOW
        .lock()
        .ok()
        .and_then(|guard| guard.clone())
        .filter(|(at, _)| !fresh && at.elapsed() < SLOW_TTL)
        .map(|(_, slow)| slow);
    let slow = match cached {
        Some(slow) => slow,
        None => {
            let slow = probe::slow(os, fast.engine_version.is_some()).await;
            if let Ok(mut guard) = SLOW.lock() {
                *guard = Some((Instant::now(), slow.clone()));
            }
            slow
        }
    };
    let observations = probe::combine(os, fast, slow);
    let mut report = assess::report(&observations, chrono::Utc::now().to_rfc3339());
    apply_org_installs(&mut report, &crate::services::managed_policy::current());
    report
}

fn os_key(os: MachineOs) -> &'static str {
    match os {
        MachineOs::Windows => "windows",
        MachineOs::Macos => "macos",
        MachineOs::Linux => "linux",
        MachineOs::Other => "other",
    }
}

/// Replaces public Docker/WSL install links and automatic install steps with
/// the organization's corporate install locations when set in the managed policy.
pub fn apply_org_installs(
    report: &mut MachineReport,
    policy: &crate::services::managed_policy::LoadedPolicy,
) {
    let os = os_key(report.os);
    for (dependency, check_id, blocked_steps) in [
        (
            "docker",
            CheckId::DockerInstalled,
            [ReadyStep::InstallDocker].as_slice(),
        ),
        (
            "wsl",
            CheckId::Wsl,
            [ReadyStep::WslInstall, ReadyStep::WslUpdate].as_slice(),
        ),
    ] {
        let Some(location) = policy.dependency_install(dependency, os) else {
            continue;
        };
        if let Some(check) = report
            .checks
            .iter_mut()
            .find(|c| c.id == check_id && c.state != CheckState::Ok)
        {
            let has_check_again = check
                .actions
                .iter()
                .any(|a| matches!(a, MachineAction::CheckAgain));
            check
                .actions
                .retain(|a| !matches!(a, MachineAction::OpenLink { .. }));
            check.actions.insert(
                0,
                MachineAction::OpenOrgInstall {
                    dependency: dependency.to_string(),
                    url: location,
                },
            );
            if !has_check_again {
                check.actions.push(MachineAction::CheckAgain);
            }
        }
        report.plan.retain(|step| !blocked_steps.contains(step));
    }
}

/// Looks up the corporate install location for `dependency` on this OS
pub fn org_install_location(dependency: &str) -> Option<String> {
    crate::services::managed_policy::dependency_install(dependency, os_key(MachineOs::current()))
}

/// Looks up and audits opening a corporate install location from the signed
/// managed policy. Refuses anything not explicitly configured by IT.
pub async fn record_org_install(state: &AppState, dependency: &str) -> Result<String, String> {
    let location = org_install_location(dependency)
        .ok_or_else(|| format!("No corporate install location is configured for '{dependency}'"))?;
    crate::services::inbox::audit::record(
        state,
        crate::services::inbox::audit::Decided::new(
            "computerSetup",
            dependency.to_string(),
            "opened org install",
        )
        .subject(format!("Install {dependency} from {location}")),
    );
    Ok(location)
}

/// Starts Docker Desktop: no admin rights, nothing installed. Linux Docker
/// Engine needs `sudo systemctl start docker`, which Nandi shows rather
/// than runs.
pub async fn start_docker() -> Result<(), String> {
    probe::start_docker(MachineOs::current()).await
}

/// `local_settings` key: start Docker when Nandi opens (absent: not asked)
pub const START_DOCKER_ON_OPEN_KEY: &str = "machine.start_docker_on_open";

/// This computer's own settings (`local_settings` in `state.db`): Docker
/// is installed per computer, so they never go in the gold copy
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct MachineSettings {
    /// Start Docker when Nandi opens; `None`: not asked yet
    pub start_docker_on_open: Option<bool>,
}

pub async fn settings(state: &AppState) -> Result<MachineSettings, String> {
    settings_in(state.db()).await
}

async fn settings_in(db: &crate::db::Db) -> Result<MachineSettings, String> {
    db.call(|conn| {
        Ok(MachineSettings {
            start_docker_on_open: crate::db::get_setting(conn, START_DOCKER_ON_OPEN_KEY)?
                .and_then(|v| v.as_bool()),
        })
    })
    .await
}

/// The answer to "Start Docker automatically when Nandi opens?",
/// remembered on this computer
pub async fn set_start_docker_on_open(state: &AppState, start: bool) -> Result<(), String> {
    state
        .db()
        .call(move |conn| {
            crate::db::set_setting(conn, START_DOCKER_ON_OPEN_KEY, &serde_json::json!(start))
        })
        .await
}

/// Whether Nandi starts Docker now, as it opens
fn starts_on_open(setting: Option<bool>, report: &MachineReport) -> bool {
    setting == Some(true)
        && report
            .checks
            .iter()
            .any(|c| c.id == CheckId::DockerRunning && c.reason == CheckReason::NotRunning)
}

/// The problems record's source for Docker not starting as Nandi opened
const DOCKER_START_PROBLEM: &str = "docker:start";

/// At launch, when the user said yes: starts Docker Desktop in the
/// background if it's stopped. Nothing waits for it.
pub fn start_docker_on_open(state: &AppState) {
    let db = state.db().clone();
    tauri::async_runtime::spawn(async move {
        let setting = match settings_in(&db).await {
            Ok(settings) => settings.start_docker_on_open,
            Err(e) => return log::warn!("Couldn't read start Docker on open: {e}"),
        };
        if setting != Some(true) {
            return;
        }
        let report = check(false).await;
        if !starts_on_open(setting, &report) {
            return;
        }
        match start_docker().await {
            Ok(()) => {
                log::info!("Started Docker, as Nandi opened");
                problems::clear_source(DOCKER_START_PROBLEM);
            }
            Err(e) => {
                log::warn!("Docker didn't start as Nandi opened: {e}");
                problems::report(Report::new(
                    DOCKER_START_PROBLEM,
                    ProblemCode::DockerStartFailed,
                    format!("Docker didn't start when Nandi opened: {e}"),
                ));
            }
        }
    });
}

#[cfg(test)]
pub(crate) use probe::use_registry_for_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn running(reason: CheckReason) -> MachineReport {
        MachineReport {
            os: MachineOs::Windows,
            arch: "x86_64".into(),
            apple_silicon: false,
            distro: None,
            checks: vec![MachineCheck {
                id: CheckId::DockerRunning,
                state: CheckState::Stopped,
                reason,
                detail: String::new(),
                actions: vec![],
            }],
            docker_ready: false,
            ready: false,
            checked_at: String::new(),
            plan: vec![],
        }
    }

    #[test]
    fn docker_starts_on_open_only_when_asked_and_stopped() {
        let stopped = running(CheckReason::NotRunning);
        assert!(starts_on_open(Some(true), &stopped));
        assert!(!starts_on_open(Some(false), &stopped));
        assert!(!starts_on_open(None, &stopped));
        // Starting, failed or not installed: nothing to start
        for reason in [
            CheckReason::Starting,
            CheckReason::DesktopFailed,
            CheckReason::NeedsDocker,
            CheckReason::Ready,
        ] {
            assert!(!starts_on_open(Some(true), &running(reason)), "{reason:?}");
        }
    }

    #[tokio::test]
    async fn the_start_docker_answer_is_remembered_on_this_computer() {
        let state = AppState::for_tests(vec![]);
        let asked =
            |state: AppState| async move { settings(&state).await.unwrap().start_docker_on_open };
        assert_eq!(asked(state.clone()).await, None);
        set_start_docker_on_open(&state, true).await.unwrap();
        assert_eq!(asked(state.clone()).await, Some(true));
        // This computer's, never the gold copy's
        let yaml =
            std::fs::read_to_string(state.store().layout().settings_path()).unwrap_or_default();
        assert!(!yaml.contains("docker"), "{yaml}");
        set_start_docker_on_open(&state, false).await.unwrap();
        assert_eq!(asked(state.clone()).await, Some(false));
        state.shutdown();
    }

    #[test]
    fn org_install_locations_replace_public_links_and_automatic_install_steps() {
        let yaml = r#"
version: 1
dependencies:
  install:
    docker:
      windows: https://portal.acme.example/docker
    wsl:
      windows: https://portal.acme.example/wsl
"#;
        let doc = crate::services::domain::managed_policy::ManagedPolicyDoc::parse(
            yaml,
            chrono::Utc::now(),
        )
        .unwrap();
        let policy = crate::services::managed_policy::LoadedPolicy::Active {
            doc: Box::new(doc),
            signed: true,
            path: std::path::PathBuf::from("managed-policy.yaml"),
        };
        let mut report = MachineReport {
            os: MachineOs::Windows,
            arch: "x86_64".into(),
            apple_silicon: false,
            distro: None,
            checks: vec![
                MachineCheck {
                    id: CheckId::DockerInstalled,
                    state: CheckState::Missing,
                    reason: CheckReason::NotInstalled,
                    detail: "missing".into(),
                    actions: vec![
                        MachineAction::OpenLink {
                            url: "https://docs.docker.com/desktop/setup/install/windows-install/"
                                .into(),
                        },
                        MachineAction::CheckAgain,
                    ],
                },
                MachineCheck {
                    id: CheckId::Wsl,
                    state: CheckState::Missing,
                    reason: CheckReason::NotInstalled,
                    detail: "missing".into(),
                    actions: vec![MachineAction::OpenLink {
                        url: "https://learn.microsoft.com/windows/wsl/install".into(),
                    }],
                },
            ],
            docker_ready: false,
            ready: false,
            checked_at: "2026-12-27T00:00:00Z".into(),
            plan: vec![
                ReadyStep::WslInstall,
                ReadyStep::InstallDocker,
                ReadyStep::Restart,
            ],
        };
        apply_org_installs(&mut report, &policy);
        assert_eq!(report.plan, vec![ReadyStep::Restart]);
        assert_eq!(
            report.checks[0].actions[0],
            MachineAction::OpenOrgInstall {
                dependency: "docker".into(),
                url: "https://portal.acme.example/docker".into(),
            }
        );
        assert_eq!(
            report.checks[1].actions[0],
            MachineAction::OpenOrgInstall {
                dependency: "wsl".into(),
                url: "https://portal.acme.example/wsl".into(),
            }
        );
    }

    /// `cargo test --lib live_machine_report -- --ignored --nocapture`:
    /// what this computer reports, for manual checks
    #[tokio::test]
    #[ignore]
    async fn live_machine_report() {
        let started = std::time::Instant::now();
        let report = super::check(true).await;
        println!("{}", serde_json::to_string_pretty(&report).unwrap());
        println!("took {:?}", started.elapsed());
        let started = std::time::Instant::now();
        let _ = super::check(false).await;
        println!("cached took {:?}", started.elapsed());
    }
}
