//! Which pilots an agent lists (agent.md `pilots:`). Only the person
//! changes it: in Settings › Pilots ([`set_agent_pilot`]), or by approving
//! the agent's `request_pilot` card ([`super::request`]). Both write
//! agent.md through the agents repository and commit (the gold copy), and
//! grant (or, removing, revoke) every capability of the pilot with it, so
//! one decision is the whole permission. Agents installed from a pack name
//! their own pilots and can't be changed here.

use serde::{Deserialize, Serialize};
use specta::Type;

use super::detect::InstallProbe;
use super::{catalog, PilotDefinition};
use crate::db::Db;
use crate::services::agents::validate_agent_id;
use crate::services::domain::EntityKind;
use crate::services::repo_store::RepoStore;
use crate::services::repos::Repository;
use crate::services::AppState;

/// One pilot of this computer's catalog, as an agent's Settings › Pilots
/// shows it
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AgentPilotChoice {
    pub pilot_id: String,
    pub name: String,
    pub description: String,
    /// Installed on this computer (through Nandi, or found)
    pub installed: bool,
    /// The agent's agent.md lists it
    pub listed: bool,
}

/// Why a pack's agent can't be changed here
const PACK_AGENT: &str =
    "This agent came with a pack: it lists its own pilots, and you can grant them in Permissions";

/// Whether the person may change `agent_id`'s pilots: an agent made on
/// this computer (Nandi too), not one installed from a pack
pub fn editable(store: &RepoStore, agent_id: &str) -> bool {
    store
        .repos()
        .agents
        .locate(agent_id)
        .is_some_and(|place| !place.origin.is_vendored())
}

/// Every pilot of this computer's catalog, whether it's installed, and
/// whether `agent_id` lists it
pub async fn agent_pilot_choices(
    state: &AppState,
    agent_id: &str,
) -> Result<Vec<AgentPilotChoice>, String> {
    choices_with(state, agent_id, &super::detect::SystemProbe).await
}

/// [`agent_pilot_choices`], looking for installs with `probe`
pub(crate) async fn choices_with(
    state: &AppState,
    agent_id: &str,
    probe: &impl InstallProbe,
) -> Result<Vec<AgentPilotChoice>, String> {
    validate_agent_id(agent_id)?;
    let agent = state.store().agent(agent_id)?;
    let listed = super::tools::declared(&agent);
    let mut choices = Vec::new();
    for pilot in catalog::for_platform(catalog::current_platform()) {
        let installed = super::installed(state.bus(), probe, &pilot)
            .await
            .unwrap_or(false);
        choices.push(AgentPilotChoice {
            listed: listed.contains(&pilot.id),
            pilot_id: pilot.id,
            name: pilot.name,
            description: pilot.description,
            installed,
        });
    }
    Ok(choices)
}

/// Settings › Pilots: lists `pilot_id` for `agent_id` and grants it, or
/// (`listed: false`) takes it out and revokes its grants. A pilot that
/// isn't installed may be listed: the agent then offers its setup card.
pub async fn set_agent_pilot(
    state: &AppState,
    agent_id: &str,
    pilot_id: &str,
    listed: bool,
) -> Result<(), String> {
    validate_agent_id(agent_id)?;
    let pilot = catalog::find(pilot_id)?;
    if listed {
        add(state.store(), state.db(), agent_id, &pilot).await?;
    } else {
        remove(state.store(), state.db(), agent_id, &pilot).await?;
    }
    for capability in &pilot.capabilities {
        super::record_grant(
            state,
            agent_id,
            &pilot,
            capability,
            if listed { "granted" } else { "removed" },
        );
    }
    Ok(())
}

/// Lists `pilot` in `agent_id`'s agent.md (repository, then commit) and
/// grants each of its capabilities. `false`: it was listed already (the
/// grants are made anyway)
pub(crate) async fn add(
    store: &RepoStore,
    db: &Db,
    agent_id: &str,
    pilot: &PilotDefinition,
) -> Result<bool, String> {
    if !editable(store, agent_id) {
        return Err(PACK_AGENT.to_string());
    }
    let mut agent = store.agent(agent_id)?;
    let added = agent.add_pilot(&pilot.id).map_err(|e| e.to_string())?;
    if added {
        store
            .repos()
            .agents
            .save(&agent)
            .map_err(|e| e.to_string())?;
        store.commit(EntityKind::Agent, agent_id)?;
    }
    for capability in &pilot.capabilities {
        super::grant(db, agent_id, pilot, capability).await?;
    }
    log::info!("'{agent_id}' may use pilot '{}'", pilot.id);
    Ok(added)
}

/// Takes `pilot` out of `agent_id`'s agent.md and revokes its grants. Its
/// tools go from the agent's next step (every call checks again).
pub(crate) async fn remove(
    store: &RepoStore,
    db: &Db,
    agent_id: &str,
    pilot: &PilotDefinition,
) -> Result<bool, String> {
    if !editable(store, agent_id) {
        return Err(PACK_AGENT.to_string());
    }
    let mut agent = store.agent(agent_id)?;
    let removed = agent.remove_pilot(&pilot.id);
    if removed {
        store
            .repos()
            .agents
            .save(&agent)
            .map_err(|e| e.to_string())?;
        store.commit(EntityKind::Agent, agent_id)?;
    }
    for capability in &pilot.capabilities {
        super::revoke(db, agent_id, pilot, capability).await?;
    }
    log::info!("'{agent_id}' no longer uses pilot '{}'", pilot.id);
    Ok(removed)
}
