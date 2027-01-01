//! The containers Nandi made on this computer: which is which, listing and
//! stopping them (Settings > This computer > Running containers), and the
//! startup sweep of leftovers from a session that did not exit cleanly.
//!
//! Only containers carrying one of Nandi's labels and **this home's**
//! instance tag are ever listed, stopped or swept ([`reset::is_nandi_container`]).
//! The shared network relay and the LiteLLM gateway are never swept.

use std::collections::HashMap;

use bollard::models::ContainerSummary;
use bollard::query_parameters::{ListContainersOptionsBuilder, RemoveContainerOptions};
use bollard::Docker;
use serde::Serialize;
use specta::Type;

use crate::model::RunStatus;
use crate::services::agent_ports::FOR_LABEL;
use crate::services::agents::AGENT_ID_LABEL;
use crate::services::egress::reset::{self, is_nandi_container};
use crate::services::pilots::browser;
use crate::services::AppState;

/// What a Nandi container is for
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ContainerKind {
    /// An agent's sandbox (where its tools run)
    Sandbox,
    /// An agent's headless browser
    Browser,
    /// A relay that opens an agent's port on this computer
    Port,
    /// The shared relay every agent's internet access goes through
    NetworkRelay,
    /// A one-off tools install
    ToolsInstall,
    /// The LiteLLM gateway the coding agents reach their models through
    Gateway,
    /// A connector or harness container
    Other,
}

impl ContainerKind {
    /// Shown for information only: the relay, the gateway, harness sessions
    /// and connectors are in use by something else, so they are
    /// never stopped from here (a run or a connector would break)
    pub fn protected(self) -> bool {
        matches!(self, Self::NetworkRelay | Self::Gateway | Self::Other)
    }

    /// Whether a leftover of this kind is removed at startup. Never the
    /// network relay (shared) or others (connectors, harness, gateway).
    pub fn sweepable(self) -> bool {
        matches!(
            self,
            Self::Sandbox | Self::Browser | Self::Port | Self::ToolsInstall
        )
    }
}

/// One Nandi container, for the Settings list
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ContainerRow {
    pub id: String,
    pub name: String,
    pub kind: ContainerKind,
    pub agent_id: Option<String>,
    /// The agent's name, or its ID when it has none
    pub agent_name: Option<String>,
    /// Information only: no Stop
    pub protected: bool,
    /// The agent's port a [`ContainerKind::Port`] relay opens
    pub port: Option<u16>,
    /// Which pilot a browser belongs to (`browser-headless`)
    pub pilot: Option<String>,
    /// When it was created, seconds since the Unix epoch
    #[specta(type = f64)]
    pub started_at: i64,
    /// How long its agent's sandbox has had no call, when known
    #[specta(type = Option<f64>)]
    pub idle_for_secs: Option<u64>,
}

/// What a container's name and labels say it is
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Classified {
    pub kind: ContainerKind,
    pub agent_id: Option<String>,
    pub port: Option<u16>,
    pub pilot: Option<String>,
}

/// `Some` only for this home's own Nandi containers
pub(crate) fn classify(
    name: &str,
    labels: &HashMap<String, String>,
    instance: &str,
) -> Option<Classified> {
    if !is_nandi_container(labels, instance) {
        return None;
    }
    let plain = |kind| Classified {
        kind,
        agent_id: None,
        port: None,
        pilot: None,
    };
    // A port relay's name starts like its agent's: `<agent container>-port-<n>`
    if labels.contains_key(FOR_LABEL) {
        let prefix = format!("nandi-agent-{instance}-");
        let (agent, port) = name
            .strip_prefix(&prefix)
            .and_then(|rest| rest.rsplit_once("-port-"))
            .map(|(agent, port)| (Some(agent.to_string()), port.parse().ok()))
            .unwrap_or((None, None));
        return Some(Classified {
            agent_id: agent,
            port,
            ..plain(ContainerKind::Port)
        });
    }
    if labels.contains_key("nandi.egress") {
        return Some(plain(ContainerKind::NetworkRelay));
    }
    if let Some(pilot) = labels.get("nandi.pilot") {
        return Some(Classified {
            agent_id: labels.get("nandi.agent").cloned(),
            pilot: Some(pilot.clone()),
            ..plain(ContainerKind::Browser)
        });
    }
    if let Some(agent) = labels.get(AGENT_ID_LABEL) {
        return Some(Classified {
            agent_id: Some(agent.clone()),
            ..plain(ContainerKind::Sandbox)
        });
    }
    if labels.contains_key("nandi.gateway.model") {
        return Some(plain(ContainerKind::Gateway));
    }
    if labels.contains_key("nandi.tools-install") {
        return Some(plain(ContainerKind::ToolsInstall));
    }
    Some(plain(ContainerKind::Other))
}

/// Containers younger than this are never swept: something just started them
pub(crate) const SWEEP_MIN_AGE_SECS: i64 = 120;

/// The leftovers to remove at startup: this home's sweepable kinds, except
/// those of agents `in_use` (a runtime, a window) and any created in the
/// last [`SWEEP_MIN_AGE_SECS`], so nothing live or just started is touched
pub(crate) fn sweep_selection(
    rows: &[ContainerRow],
    now_secs: i64,
    in_use: impl Fn(&str) -> bool,
) -> Vec<&ContainerRow> {
    rows.iter()
        .filter(|row| row.kind.sweepable())
        .filter(|row| now_secs - row.started_at >= SWEEP_MIN_AGE_SECS)
        .filter(|row| !row.agent_id.as_deref().is_some_and(&in_use))
        .collect()
}

/// What the startup sweep makes of the live runs
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct SweepRuns {
    /// Runs working now: the sweep waits while any is
    pub running: usize,
    /// Agents with a run waiting on an approval: their containers are
    /// kept, the rest of the home is swept
    pub waiting: Vec<String>,
}

/// Sorts the live runs (`status`, agent) for the startup sweep. A run
/// waiting on an approval doesn't hold the whole sweep back, only its
/// agent's containers.
pub(crate) fn sweep_runs<'a>(runs: impl IntoIterator<Item = (RunStatus, &'a str)>) -> SweepRuns {
    let mut sorted = SweepRuns::default();
    for (status, agent) in runs {
        match status {
            RunStatus::AwaitingApproval => {
                if !sorted.waiting.iter().any(|a| a == agent) {
                    sorted.waiting.push(agent.to_string());
                }
            }
            _ => sorted.running += 1,
        }
    }
    sorted
}

fn rows(all: Vec<ContainerSummary>, instance: &str) -> Vec<ContainerRow> {
    let mut rows: Vec<ContainerRow> = all
        .into_iter()
        .filter_map(|c| {
            let name = c
                .names
                .and_then(|n| n.into_iter().next())
                .unwrap_or_default()
                .trim_start_matches('/')
                .to_string();
            let found = classify(&name, &c.labels.clone().unwrap_or_default(), instance)?;
            Some(ContainerRow {
                id: c.id?,
                name,
                kind: found.kind,
                agent_id: found.agent_id,
                agent_name: None,
                protected: found.kind.protected(),
                port: found.port,
                pilot: found.pilot,
                started_at: c.created.unwrap_or_default(),
                idle_for_secs: None,
            })
        })
        .collect();
    rows.sort_by(|a, b| a.name.cmp(&b.name));
    rows
}

fn connect() -> Result<Docker, String> {
    Docker::connect_with_local_defaults().map_err(|e| format!("Docker is not available: {e}"))
}

async fn list_rows(docker: &Docker) -> Result<Vec<ContainerRow>, String> {
    let options = ListContainersOptionsBuilder::default().all(true).build();
    let all = docker
        .list_containers(Some(options))
        .await
        .map_err(|e| format!("Could not list Docker's containers: {e}"))?;
    Ok(rows(all, crate::utils::nandi_config::instance_tag()))
}

/// Why the relay, gateway, harness sessions and connectors have no Stop
const PROTECTED_REASON: &str =
    "Something is using this (the network relay, the model gateway, a coding-agent session or a connector). It stops when that finishes or you quit Nandi.";

/// This home's Nandi containers, for the Settings list
pub async fn list(state: &AppState) -> Result<Vec<ContainerRow>, String> {
    let mut rows = list_rows(&connect()?).await?;
    let names: HashMap<String, String> = state
        .store()
        .agent_infos()
        .into_iter()
        .map(|a| (a.id, a.name))
        .collect();
    for row in &mut rows {
        row.agent_name = row
            .agent_id
            .as_ref()
            .map(|id| names.get(id).cloned().unwrap_or_else(|| id.clone()));
        if row.kind == ContainerKind::Sandbox {
            row.idle_for_secs = row
                .agent_id
                .as_deref()
                .and_then(|agent| state.runtimes().idle_for(agent))
                .map(|idle| idle.as_secs());
        }
    }
    Ok(rows)
}

/// Stops one container by ID. Refuses anything that is not this home's.
pub async fn stop(state: &AppState, id: &str) -> Result<(), String> {
    let docker = connect()?;
    let row = list_rows(&docker)
        .await?
        .into_iter()
        .find(|row| row.id == id)
        .ok_or("That container is not one of Nandi's.")?;
    if row.kind.protected() {
        return Err(PROTECTED_REASON.to_string());
    }
    match (&row.kind, &row.agent_id) {
        // Through the runtimes, so the agent shows as stopped and its
        // session and port relays go with it
        (ContainerKind::Sandbox, Some(agent)) => state.runtimes().stop(agent).await,
        (ContainerKind::Browser, Some(agent)) => {
            browser::stop(agent, row.pilot.as_deref().unwrap_or(browser::HEADLESS)).await
        }
        _ => {
            if let (ContainerKind::Port, Some(agent), Some(port)) =
                (&row.kind, &row.agent_id, row.port)
            {
                crate::services::agent_ports::forget_port(agent, port);
            }
            remove(&docker, &row.id).await?;
        }
    }
    Ok(())
}

/// Stops what sits idle: agents' sandboxes with no run, open port or
/// window, and browsers without a window open.
pub async fn stop_idle(state: &AppState) -> Result<(), String> {
    let busy = state.runtimes().busy_agents().await?;
    state.runtimes().stop_unused().await?;
    browser::stop_without_window(&busy).await;
    Ok(())
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

async fn remove(docker: &Docker, id: &str) -> Result<(), String> {
    let options = RemoveContainerOptions {
        force: true,
        ..Default::default()
    };
    match docker.remove_container(id, Some(options)).await {
        Ok(()) => Ok(()),
        Err(bollard::errors::Error::DockerResponseServerError {
            status_code: 404, ..
        }) => Ok(()),
        Err(e) => Err(format!("Could not stop the container: {e}")),
    }
}

/// At startup: removes this home's sandboxes, browsers, port relays and
/// tools installs a session that did not exit cleanly left behind. Careful:
/// it does nothing when Docker cannot be asked, or a run or harness session
/// is working, and it skips every agent that has a runtime, an open window
/// or a run waiting on an approval ([`sweep_runs`]).
/// Never the network relay, the gateway or connectors.
pub async fn sweep_leftovers(state: &AppState) {
    // Holds back new starts while it looks and removes
    let _exclusive = reset::exclusive().await;
    let Ok(active) = state.db().call(|conn| crate::db::active_runs(conn)).await else {
        return;
    };
    let Ok(sessions) = state.harnesses().sessions(None, Some(1_000)).await else {
        return;
    };
    let live_sessions = sessions.iter().filter(|s| s.status.is_live()).count();
    let runs = sweep_runs(active.iter().map(|run| (run.status, run.agent_id.as_str())));
    if reset::refusal(runs.running, live_sessions).is_some() {
        return;
    }
    let Ok(docker) = connect() else {
        return;
    };
    let Ok(rows) = list_rows(&docker).await else {
        return;
    };
    let running = state.runtimes().running_agents();
    let in_use = |agent: &str| {
        running.iter().any(|a| a == agent)
            || browser::has_open_pages(agent)
            || runs.waiting.iter().any(|a| a == agent)
    };
    let mut removed = 0;
    for row in sweep_selection(&rows, now_secs(), in_use) {
        if remove(&docker, &row.id).await.is_ok() {
            removed += 1;
        }
    }
    if removed > 0 {
        log::info!("Startup sweep: removed {removed} leftover containers");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn row(name: &str, kind: ContainerKind, agent: Option<&str>) -> ContainerRow {
        ContainerRow {
            id: name.to_string(),
            name: name.to_string(),
            kind,
            agent_id: agent.map(str::to_string),
            agent_name: None,
            protected: kind.protected(),
            port: None,
            pilot: None,
            started_at: 0,
            idle_for_secs: None,
        }
    }

    #[test]
    fn each_kind_is_told_from_its_labels() {
        let kind = |name: &str, pairs: &[(&str, &str)]| {
            let mut all = pairs.to_vec();
            all.push(("nandi.instance", "me"));
            classify(name, &labels(&all), "me")
        };
        let sandbox = kind("nandi-agent-me-writer", &[(AGENT_ID_LABEL, "writer")]).unwrap();
        assert_eq!(sandbox.kind, ContainerKind::Sandbox);
        assert_eq!(sandbox.agent_id.as_deref(), Some("writer"));

        let port = kind("nandi-agent-me-writer-port-3000", &[(FOR_LABEL, "abc")]).unwrap();
        assert_eq!(port.kind, ContainerKind::Port);
        assert_eq!(port.agent_id.as_deref(), Some("writer"));
        assert_eq!(port.port, Some(3000));

        let browser = kind(
            "nandi-browser-me-writer",
            &[
                ("nandi.pilot", "browser-headless"),
                ("nandi.agent", "writer"),
            ],
        )
        .unwrap();
        assert_eq!(browser.kind, ContainerKind::Browser);
        assert_eq!(browser.pilot.as_deref(), Some("browser-headless"));

        assert_eq!(
            kind("nandi-egress-me", &[("nandi.egress", "1")])
                .unwrap()
                .kind,
            ContainerKind::NetworkRelay
        );
        assert_eq!(
            kind("nandi-tools-install-x", &[("nandi.tools-install", "1")])
                .unwrap()
                .kind,
            ContainerKind::ToolsInstall
        );
        assert_eq!(
            kind("gw", &[("nandi.harness", "1")]).unwrap().kind,
            ContainerKind::Other
        );
    }

    #[test]
    fn other_homes_and_other_software_are_never_classified() {
        let theirs = labels(&[(AGENT_ID_LABEL, "writer"), ("nandi.instance", "them")]);
        assert!(classify("nandi-agent-them-writer", &theirs, "me").is_none());
        // No instance label: left alone
        assert!(classify("x", &labels(&[(AGENT_ID_LABEL, "writer")]), "me").is_none());
        assert!(classify("postgres", &labels(&[]), "me").is_none());
    }

    #[test]
    fn the_sweep_keeps_shared_services_and_agents_in_use() {
        let rows = [
            row("sandbox-a", ContainerKind::Sandbox, Some("a")),
            row("sandbox-b", ContainerKind::Sandbox, Some("b")),
            row("browser-b", ContainerKind::Browser, Some("b")),
            row("port-a", ContainerKind::Port, Some("a")),
            row("install", ContainerKind::ToolsInstall, None),
            row("relay", ContainerKind::NetworkRelay, None),
            row("gateway", ContainerKind::Other, None),
        ];
        let names: Vec<&str> = sweep_selection(&rows, 1_000, |agent| agent == "b")
            .iter()
            .map(|r| r.name.as_str())
            .collect();
        assert_eq!(names, ["sandbox-a", "port-a", "install"]);
    }

    /// A run waiting on an approval keeps its agent's containers but no
    /// longer holds the whole sweep back; a working run still does
    #[test]
    fn only_working_runs_hold_the_sweep_back() {
        let runs = sweep_runs([
            (RunStatus::AwaitingApproval, "a"),
            (RunStatus::AwaitingApproval, "a"),
            (RunStatus::AwaitingApproval, "b"),
        ]);
        assert_eq!(
            runs,
            SweepRuns {
                running: 0,
                waiting: vec!["a".to_string(), "b".to_string()],
            }
        );
        assert!(reset::refusal(runs.running, 0).is_none());
        let rows = [
            row("sandbox-a", ContainerKind::Sandbox, Some("a")),
            row("sandbox-c", ContainerKind::Sandbox, Some("c")),
        ];
        let names: Vec<&str> = sweep_selection(&rows, 1_000, |agent| {
            runs.waiting.iter().any(|a| a == agent)
        })
        .iter()
        .map(|r| r.name.as_str())
        .collect();
        assert_eq!(names, ["sandbox-c"]);

        let busy = sweep_runs([
            (RunStatus::Running, "c"),
            (RunStatus::AwaitingApproval, "a"),
        ]);
        assert_eq!(busy.running, 1);
        assert!(reset::refusal(busy.running, 0).is_some());
        assert_eq!(sweep_runs(Vec::<(RunStatus, &str)>::new()).running, 0);
    }

    #[test]
    fn a_container_just_created_is_not_swept() {
        let mut fresh = row("fresh", ContainerKind::Sandbox, Some("a"));
        fresh.started_at = 950;
        let mut old = row("old", ContainerKind::Sandbox, Some("a"));
        old.started_at = 1_000 - SWEEP_MIN_AGE_SECS;
        let rows = [fresh, old];
        let names: Vec<&str> = sweep_selection(&rows, 1_000, |_| false)
            .iter()
            .map(|r| r.name.as_str())
            .collect();
        assert_eq!(names, ["old"]);
    }

    #[test]
    fn the_relay_and_the_gateway_are_information_only() {
        let gateway = classify(
            "nandi-litellm",
            &labels(&[
                ("nandi.harness", "1"),
                ("nandi.gateway.model", "m"),
                ("nandi.instance", "me"),
            ]),
            "me",
        )
        .unwrap();
        assert_eq!(gateway.kind, ContainerKind::Gateway);
        assert!(gateway.kind.protected());
        assert!(ContainerKind::NetworkRelay.protected());
        // Harness sessions and connectors too
        assert!(ContainerKind::Other.protected());
        assert!(!ContainerKind::Sandbox.protected());
        assert!(!ContainerKind::Gateway.sweepable());
    }
}
