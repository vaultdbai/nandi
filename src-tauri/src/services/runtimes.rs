//! Agent async fn stop_idle(&self) {
        let _ = self.stop_idle_pass(false).await;
    }

    /// [`Self::stop_idle`] for every agent not busy right now, whatever its
    /// idle time (Settings > Stop idle)
    pub async fn stop_unused(&self) -> Result<(), String> {
        self.stop_idle_pass(true).await
    }

    /// Agents with a run going or waiting on an approval
    pub async fn busy_agents(&self) -> Result<HashSet<String>, String> {
        match &self.db {
            Some(db) => {
                let runs = db.call(|conn| crate::db::active_runs(conn)).await?;
                Ok(runs.into_iter().map(|run| run.agent_id).collect())
            }
            None => Ok(HashSet::new()),
        }
    }

    /// How long the agent's container has had no tool call
    pub fn idle_for(&self, agent_id: &str) -> Option<Duration> {
        self.used
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(agent_id)
            .map(Instant::elapsed)
    }

    async fn stop_idle_pass(&self, force: bool) -> Result<(), String> {
        // Can't tell what is going: stop nothing
        let busy = self.busy_agents().await?;
times: each agent's sandboxed container and the MCP session to
//! its tool server. Started on first use (or by `start_agent`), shared by
//! the orchestrator and the lifecycle commands.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use specta::Type;

use crate::db::Db;
use crate::llm::ToolSpec;
use crate::mcp_client::McpSession;
use crate::runtime::{self, AgentContainer, ProxyTokens};
use crate::services::agents::SkillConfig;
use crate::services::egress::EgressState;
use crate::services::events::{self, AgentsChanged, EventBus};

/// How often running containers are checked against Docker
const RECONCILE_INTERVAL: Duration = if cfg!(test) {
    Duration::from_millis(10)
} else {
    Duration::from_secs(15)
};

/// How long an agent's container may sit with no tool call before it stops
const RUNTIME_IDLE_LIMIT: Duration = Duration::from_secs(30 * 60);

/// Whether an agent's container stops for being left alone: idle past the
/// limit, with no open port for the person to use and no run, chat or call
/// in progress. The next tool call starts it again.
pub fn should_stop_runtime(idle_for: Duration, has_ports: bool, live: bool) -> bool {
    idle_for >= RUNTIME_IDLE_LIMIT && !has_ports && !live
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ContainerStatus {
    /// No container (never started, or stopped)
    Idle,
    Starting,
    Running,
    /// The last start failed
    Error,
}

/// An agent's container as last seen by Nandi. A container stopped outside
/// Nandi is noticed by the reconciler (see [`AgentRuntimes::reconcile`]).
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ContainerState {
    pub status: ContainerStatus,
    /// Why the last start failed
    pub error: Option<String>,
}

impl ContainerState {
    const IDLE: Self = Self {
        status: ContainerStatus::Idle,
        error: None,
    };
}

pub struct ToolRuntime {
    pub container: AgentContainer,
    pub mcp: McpSession,
    /// Tools the container's MCP server offers
    pub tools: Vec<ToolSpec>,
    /// The shared folders the container was created with
    pub mounts: Vec<runtime::FolderMount>,
}

/// Per-agent slot: an async lock so one agent's slow container start
/// doesn't block others, and concurrent callers don't start two.
type Slot = Arc<tokio::sync::Mutex<Option<Arc<ToolRuntime>>>>;

#[derive(Clone)]
pub struct AgentRuntimes {
    slots: Arc<Mutex<HashMap<String, Slot>>>,
    states: Arc<Mutex<HashMap<String, ContainerState>>>,
    /// When each agent's container last served a tool call
    used: Arc<Mutex<HashMap<String, Instant>>>,
    /// Tells which agents have a run going (none in tests)
    db: Option<Db>,
    proxy_tokens: ProxyTokens,
    egress: Arc<EgressState>,
    /// Announces status changes as `agent://agents_changed`
    bus: Option<EventBus>,
    /// Whether the background reconciler is running
    reconciling: Arc<AtomicBool>,
    /// Tests: every start fails with this error
    #[cfg(test)]
    fail_start: Option<String>,
}

impl AgentRuntimes {
    pub fn new(proxy_tokens: ProxyTokens, egress: Arc<EgressState>) -> Self {
        Self {
            slots: Arc::default(),
            states: Arc::default(),
            used: Arc::default(),
            db: None,
            proxy_tokens,
            egress,
            bus: None,
            reconciling: Arc::default(),
            #[cfg(test)]
            fail_start: None,
        }
    }

    pub fn with_events(mut self, bus: EventBus) -> Self {
        self.bus = Some(bus);
        self
    }

    /// Lets the idle check see which agents have a run going
    pub fn with_db(mut self, db: Db) -> Self {
        self.db = Some(db);
        self
    }

    fn touch(&self, agent_id: &str) {
        self.used
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(agent_id.to_string(), Instant::now());
    }

    /// A runtime whose containers never start (no Docker needed).
    #[cfg(test)]
    pub fn failing(error: &str) -> Self {
        Self {
            fail_start: Some(error.to_string()),
            ..Self::new(
                ProxyTokens::default(),
                Arc::new(EgressState::new(
                    crate::services::secrets::Secrets::in_memory(),
                )),
            )
        }
    }

    pub fn state(&self, agent_id: &str) -> ContainerState {
        self.states
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(agent_id)
            .cloned()
            .unwrap_or(ContainerState::IDLE)
    }

    fn set_state(&self, agent_id: &str, status: ContainerStatus, error: Option<String>) {
        let state = ContainerState { status, error };
        let changed = self
            .states
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(agent_id.to_string(), state.clone())
            .is_none_or(|old| old != state);
        if status == ContainerStatus::Running {
            self.ensure_reconciler();
        }
        if let (true, Some(bus)) = (changed, &self.bus) {
            events::emit(
                bus,
                &AgentsChanged {
                    agent_id: agent_id.to_string(),
                },
            );
        }
    }

    /// Starts a runtime, tracking its status.
    async fn launch(&self, skill: &SkillConfig) -> Result<Arc<ToolRuntime>, String> {
        self.set_state(&skill.id, ContainerStatus::Starting, None);
        #[cfg(test)]
        if let Some(error) = &self.fail_start {
            self.set_state(&skill.id, ContainerStatus::Error, Some(error.clone()));
            return Err(error.clone());
        }
        match start(skill, &self.proxy_tokens, &self.egress).await {
            Ok(runtime) => {
                self.set_state(&skill.id, ContainerStatus::Running, None);
                Ok(Arc::new(runtime))
            }
            Err(e) => {
                self.set_state(&skill.id, ContainerStatus::Error, Some(e.clone()));
                Err(e)
            }
        }
    }

    fn slot(&self, agent_id: &str) -> Slot {
        self.slots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(agent_id.to_string())
            .or_default()
            .clone()
    }

    /// The running runtime, starting it if needed.
    pub async fn get_or_start(&self, skill: &SkillConfig) -> Result<Arc<ToolRuntime>, String> {
        let slot = self.slot(&skill.id);
        let mut current = slot.lock().await;
        self.touch(&skill.id);
        if let Some(runtime) = current.as_ref() {
            return Ok(runtime.clone());
        }
        self.replace(&mut current, skill).await
    }

    /// Before a run starts: drops the agent's container if it was made
    /// without the folders the agent has now (mounts are fixed at creation),
    /// so the first tool call starts one with them. `other_run_live`: the
    /// agent has another run going, which keeps its container as it is.
    pub async fn refresh_folders(&self, skill: &SkillConfig, other_run_live: bool) {
        let slot = self.slot(&skill.id);
        let mut current = slot.lock().await;
        let stale = current
            .as_ref()
            .is_some_and(|r| container_is_stale(&r.mounts, &skill.folders, other_run_live));
        if !stale {
            return;
        }
        log::info!(
            "Agent '{}' shared folders changed; replacing its container",
            skill.id
        );
        let old = current.take();
        drop(current);
        self.teardown(&skill.id, old).await;
    }

    /// Replaces any running runtime with a fresh one.
    pub async fn restart(&self, skill: &SkillConfig) -> Result<Arc<ToolRuntime>, String> {
        let slot = self.slot(&skill.id);
        let mut current = slot.lock().await;
        self.replace(&mut current, skill).await
    }

    async fn replace(
        &self,
        current: &mut Option<Arc<ToolRuntime>>,
        skill: &SkillConfig,
    ) -> Result<Arc<ToolRuntime>, String> {
        if let Some(old) = current.take() {
            runtime::stop_container(&old.container.container_id).await;
        }
        let runtime = self.launch(skill).await?;
        self.touch(&skill.id);
        *current = Some(runtime.clone());
        Ok(runtime)
    }

    /// Stops every agent's container and forgets its session (a sandbox
    /// reset removes the containers under them)
    pub async fn stop_all(&self) {
        let ids: Vec<String> = self
            .slots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .cloned()
            .collect();
        for id in ids {
            self.stop(&id).await;
        }
    }

    /// Stops the agent's container and forgets its session.
    pub async fn stop(&self, agent_id: &str) {
        let slot = self.slot(agent_id);
        let old = slot.lock().await.take();
        self.teardown(agent_id, old).await;
    }

    async fn teardown(&self, agent_id: &str, old: Option<Arc<ToolRuntime>>) {
        if let Some(old) = old {
            runtime::stop_container(&old.container.container_id).await;
            // Close the session if no step is still using it
            if let Ok(old) = Arc::try_unwrap(old) {
                old.mcp.close().await;
            }
        }
        self.proxy_tokens.revoke(agent_id);
        self.set_state(agent_id, ContainerStatus::Idle, None);
    }

    /// Forgets a broken session (e.g. the container died) so the next
    /// call starts a fresh one.
    pub async fn invalidate(&self, agent_id: &str) {
        self.stop(agent_id).await;
    }

    /// Checks a `running` container against Docker. If it stopped outside
    /// Nandi (`docker stop`, a crash), forgets the session and marks it idle,
    /// so the UI updates and the next tool call starts a fresh one.
    pub async fn reconcile(&self, agent_id: &str) {
        if self.state(agent_id).status != ContainerStatus::Running {
            return;
        }
        let slot = self.slot(agent_id);
        // Busy: a start, restart, or stop is in progress and sets the state
        let Ok(mut current) = slot.try_lock() else {
            return;
        };
        let Some(container_id) = current
            .as_ref()
            .map(|runtime| runtime.container.container_id.clone())
        else {
            return;
        };
        match runtime::container_running(&container_id).await {
            Ok(true) => {}
            Ok(false) => {
                log::warn!("Agent '{agent_id}' container stopped outside Nandi");
                let old = current.take();
                drop(current);
                self.teardown(agent_id, old).await;
            }
            // Docker unreachable: keep the last known state
            Err(e) => log::debug!("Skipped container check for '{agent_id}': {e}"),
        }
    }

    /// Stops the containers of agents left alone ([`should_stop_runtime`]).
    /// A container with a call in flight (its session is held by a step) or
    /// a run going stays; so does one that opens ports.
    async fn stop_idle(&self) {
        let _ = self.stop_idle_pass(false).await;
    }

    /// The same for every agent not busy right now, however short its idle
    /// time (Settings > Stop idle)
    pub async fn stop_unused(&self) -> Result<(), String> {
        self.stop_idle_pass(true).await
    }

    /// Agents with a run going or waiting on an approval
    pub async fn busy_agents(&self) -> Result<HashSet<String>, String> {
        match &self.db {
            Some(db) => {
                let runs = db.call(|conn| crate::db::active_runs(conn)).await?;
                Ok(runs.into_iter().map(|run| run.agent_id).collect())
            }
            None => Ok(HashSet::new()),
        }
    }

    /// How long the agent's container has had no tool call
    pub fn idle_for(&self, agent_id: &str) -> Option<Duration> {
        self.used
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(agent_id)
            .map(Instant::elapsed)
    }

    async fn stop_idle_pass(&self, force: bool) -> Result<(), String> {
        // Can't tell what is going: stop nothing
        let busy = self.busy_agents().await?;
        for agent_id in self.running_agents() {
            let idle_for = self.idle_for(&agent_id).unwrap_or_default();
            // Settings' Stop idle: whatever the idle time
            let idle_for = if force { RUNTIME_IDLE_LIMIT } else { idle_for };
            let live = busy.contains(&agent_id)
                || crate::services::pilots::browser::has_open_pages(&agent_id);
            let has_ports = !crate::services::agent_ports::mappings(&agent_id).is_empty();
            if !should_stop_runtime(idle_for, has_ports, live) {
                continue;
            }
            let slot = self.slot(&agent_id);
            let Ok(mut current) = slot.try_lock() else {
                continue;
            };
            // A step holds a clone while it calls a tool
            if current.as_ref().is_none_or(|r| Arc::strong_count(r) > 1) {
                continue;
            }
            log::info!("Stopping the idle container of agent '{agent_id}'");
            let old = current.take();
            drop(current);
            self.teardown(&agent_id, old).await;
        }
        Ok(())
    }

    pub(crate) fn running_agents(&self) -> Vec<String> {
        self.states
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|(_, state)| state.status == ContainerStatus::Running)
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Starts the background reconciler unless it's already running. It
    /// polls every [`RECONCILE_INTERVAL`] and exits once no container is
    /// running, so an idle app does no polling.
    fn ensure_reconciler(&self) {
        if self.reconciling.swap(true, Ordering::SeqCst) {
            return;
        }
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            self.reconciling.store(false, Ordering::SeqCst);
            return;
        };
        let runtimes = self.clone();
        handle.spawn(async move {
            loop {
                tokio::time::sleep(RECONCILE_INTERVAL).await;
                for agent_id in runtimes.running_agents() {
                    runtimes.reconcile(&agent_id).await;
                }
                runtimes.stop_idle().await;
                if !runtimes.running_agents().is_empty() {
                    continue;
                }
                runtimes.reconciling.store(false, Ordering::SeqCst);
                // A container may have started since the check above; if so,
                // keep going unless that start already spawned a new loop
                if runtimes.running_agents().is_empty()
                    || runtimes.reconciling.swap(true, Ordering::SeqCst)
                {
                    break;
                }
            }
        });
    }
}

/// Whether a container made with `created_with` must be replaced for the
/// agent's current shared folders. Never while another run of the agent
/// is live.
pub(crate) fn container_is_stale(
    created_with: &[runtime::FolderMount],
    folders: &[crate::services::connectors::folders::SharedFolder],
    other_run_live: bool,
) -> bool {
    !other_run_live && runtime::mounts_differ(created_with, &runtime::folder_mounts(folders))
}

async fn start(
    skill: &SkillConfig,
    proxy_tokens: &ProxyTokens,
    egress: &EgressState,
) -> Result<ToolRuntime, String> {
    let proxy_token = proxy_tokens.issue(&skill.id);
    let container = match runtime::start_container(skill, &proxy_token, egress).await {
        Ok(container) => container,
        Err(e) => {
            proxy_tokens.revoke(&skill.id);
            return Err(e);
        }
    };
    let connected = async {
        let call_timeout = crate::mcp_client::call_timeout(skill.shell_timeout_s);
        let mcp = McpSession::connect(&container.container_id, call_timeout).await?;
        let tools = mcp.list_tools().await?;
        Ok::<_, String>((mcp, tools))
    }
    .await;
    match connected {
        Ok((mcp, tools)) => {
            log::info!(
                "Agent '{}' runtime ready with {} tools",
                skill.id,
                tools.len()
            );
            Ok(ToolRuntime {
                container,
                mcp,
                tools,
                mounts: runtime::folder_mounts(&skill.folders),
            })
        }
        Err(e) => {
            runtime::stop_container(&container.container_id).await;
            proxy_tokens.revoke(&skill.id);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::connectors::folders::{Access, SharedFolder};

    fn shared(id: &str, dir: &std::path::Path, access: Access) -> SharedFolder {
        SharedFolder {
            id: id.to_string(),
            path: dir.display().to_string(),
            access,
        }
    }

    #[test]
    fn a_container_is_stale_when_the_shared_folders_changed_and_idle() {
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let docs = shared("docs", a.path(), Access::Read);
        let notes = shared("notes", b.path(), Access::Read);
        let made_with = runtime::folder_mounts(std::slice::from_ref(&docs));

        // Same folders, any order: keep it
        assert!(!container_is_stale(
            &made_with,
            std::slice::from_ref(&docs),
            false
        ));
        // A folder added after it was created: replace it
        let both = [docs.clone(), notes.clone()];
        assert!(container_is_stale(&made_with, &both, false));
        // ...but not while another run of the agent is live
        assert!(!container_is_stale(&made_with, &both, true));
        // A folder removed, or its access changed
        let both_made = runtime::folder_mounts(&both);
        assert!(container_is_stale(
            &both_made,
            std::slice::from_ref(&docs),
            false
        ));
        let writable = shared("docs", a.path(), Access::Write);
        assert!(container_is_stale(&made_with, &[writable], false));
        // Order does not matter
        assert!(!container_is_stale(&both_made, &[notes, docs], false));
    }

    #[test]
    fn a_container_stops_only_when_idle_long_without_ports_or_a_live_run() {
        let minutes = |m| Duration::from_secs(m * 60);
        assert!(!should_stop_runtime(minutes(29), false, false));
        assert!(should_stop_runtime(minutes(30), false, false));
        assert!(!should_stop_runtime(minutes(300), true, false));
        assert!(!should_stop_runtime(minutes(300), false, true));
    }

    #[tokio::test]
    async fn a_fresh_container_is_not_stopped_as_idle() {
        let runtimes = AgentRuntimes::failing("no docker");
        runtimes.set_state("a", ContainerStatus::Running, None);
        runtimes.touch("a");
        runtimes.stop_idle().await;
        assert_eq!(runtimes.state("a").status, ContainerStatus::Running);
        runtimes.set_state("a", ContainerStatus::Idle, None);
    }

    async fn wait_for(condition: impl Fn() -> bool) {
        for _ in 0..200 {
            if condition() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("condition not met");
    }

    #[tokio::test]
    async fn reconciler_runs_only_while_a_container_is_running() {
        let runtimes = AgentRuntimes::failing("no docker");
        let reconciling = || runtimes.reconciling.load(Ordering::SeqCst);
        assert!(!reconciling());

        runtimes.set_state("a", ContainerStatus::Running, None);
        runtimes.set_state("b", ContainerStatus::Running, None);
        assert!(reconciling());

        runtimes.set_state("a", ContainerStatus::Idle, None);
        tokio::time::sleep(RECONCILE_INTERVAL * 3).await;
        assert!(reconciling(), "b is still running");

        runtimes.set_state("b", ContainerStatus::Idle, None);
        wait_for(|| !reconciling()).await;

        runtimes.set_state("a", ContainerStatus::Running, None);
        assert!(reconciling());
        runtimes.set_state("a", ContainerStatus::Idle, None);
        wait_for(|| !reconciling()).await;
    }

    #[tokio::test]
    async fn reconcile_leaves_agents_without_a_session_alone() {
        // No session to check (e.g. mid-start): nothing to reconcile
        let runtimes = AgentRuntimes::failing("no docker");
        runtimes.set_state("a", ContainerStatus::Running, None);
        runtimes.reconcile("a").await;
        assert_eq!(runtimes.state("a").status, ContainerStatus::Running);
        runtimes.reconcile("idle").await;
        assert_eq!(runtimes.state("idle"), ContainerState::IDLE);
        runtimes.set_state("a", ContainerStatus::Idle, None);
    }

    #[tokio::test]
    async fn stopping_all_forgets_every_agent_s_container() {
        let runtimes = AgentRuntimes::failing("no docker");
        for id in ["a", "b"] {
            runtimes.slot(id);
            runtimes.set_state(id, ContainerStatus::Running, None);
        }
        runtimes.stop_all().await;
        assert_eq!(runtimes.state("a"), ContainerState::IDLE);
        assert_eq!(runtimes.state("b"), ContainerState::IDLE);
    }
}
