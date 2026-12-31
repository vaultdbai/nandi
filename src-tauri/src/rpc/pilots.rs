//! Pilot commands (`services::pilots`): install, run, and what each agent may use.

use crate::services::pilots;
use crate::services::pilots::agent_pilots::{self, AgentPilotChoice};
use crate::services::pilots::profiles::BrowserKind;
use crate::services::pilots::{AgentPilotPermission, NandiBrowser, PilotDefinition, PilotStatus};

super::commands! {
    fn list_pilots() -> Vec<PilotDefinition> => Ok(pilots::list_pilots());

    fn install_pilot(state, id: String) -> () => pilots::install_pilot(&state, &id).await;

    /// Returns the pilot's process ID
    fn start_pilot(state, id: String) -> u32 => pilots::start_pilot(&state, &id).await;

    fn stop_pilot(state, id: String) -> () => pilots::stop_pilot(&state, &id).await;

    fn pilot_status(state, id: String) -> PilotStatus => pilots::pilot_status(&state, &id).await;

    fn grant_pilot_capability(state, agent_id: String, pilot_id: String, capability: String) -> () => pilots::grant_pilot_capability(&state, &agent_id, &pilot_id, &capability).await;

    fn revoke_pilot_capability(state, agent_id: String, pilot_id: String, capability: String) -> () => pilots::revoke_pilot_capability(&state, &agent_id, &pilot_id, &capability).await;

    /// Saves (or, empty, removes) a pilot secret the agent's agent.md names
    fn set_pilot_secret(state, agent_id: String, pilot_id: String, name: String, value: String) -> () => pilots::set_pilot_secret(&state, &agent_id, &pilot_id, &name, &value).await;

    /// Adds a site secret to the agent's browser: the name into agent.md, the
    /// value into the keychain
    fn add_pilot_secret(state, agent_id: String, pilot_id: String, name: String, value: String) -> () => pilots::add_pilot_secret(&state, &agent_id, &pilot_id, &name, &value).await;

    /// "Sign out everywhere": clears the agent's browser profile. `false`: it
    /// had none
    fn clear_browser_profile(state, agent_id: String, pilot_id: String) -> bool => pilots::clear_browser_profile(&state, &agent_id, &pilot_id).await;

    /// The pilots the agent's agent.md declares, and what the user granted each
    fn agent_pilot_permissions(state, agent_id: String) -> Vec<AgentPilotPermission> => pilots::agent_pilot_permissions(&state, &agent_id).await;

    /// Every pilot here, whether it's installed, and whether the agent lists it (Settings › Pilots)
    fn agent_pilot_choices(state, agent_id: String) -> Vec<AgentPilotChoice> => agent_pilots::agent_pilot_choices(&state, &agent_id).await;

    /// Lists a pilot in the agent's agent.md and grants it, or (`false`) takes it out and revokes it
    fn set_agent_pilot(state, agent_id: String, pilot_id: String, listed: bool) -> () => agent_pilots::set_agent_pilot(&state, &agent_id, &pilot_id, listed).await;

    /// My Nandi browser for each browser type installed here (Settings › Browser)
    fn nandi_browsers(state) -> Vec<NandiBrowser> => pilots::nandi_browsers(&state).await;

    /// Opens the person's own window on My Nandi browser (no agent attached)
    fn open_nandi_browser(state, browser: BrowserKind) -> () => pilots::open_nandi_browser(&state, browser).await;

    /// Opens one of the agent's own pages or open ports in the agent's
    /// visible browser, never the system browser. An error says what to set up
    fn open_agent_page(state, agent_id: String, url: String) -> () => pilots::open_agent_page(&state, &agent_id, &url).await;

    /// "Sign out everywhere" for My Nandi browser. `false`: it had no profile
    fn sign_out_nandi_browser(state, browser: BrowserKind) -> bool => pilots::sign_out_nandi_browser(&state, browser).await;

    /// Lets the agent's visible browser use My Nandi browser, or (`null`) its own profile again
    fn set_agent_browser_profile(state, agent_id: String, browser: Option<BrowserKind>) -> () => pilots::set_agent_browser_profile(&state, &agent_id, browser).await;
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use crate::services::AppState;

    async fn call(name: &str, args: Value) -> Result<Value, String> {
        let state = AppState::for_tests(vec![]);
        let result = crate::rpc::call(state.clone(), name, args).await.unwrap();
        state.shutdown();
        result
    }

    #[tokio::test]
    async fn lists_this_platforms_pilots() {
        let pilots = call("list_pilots", json!({})).await.unwrap();
        let ids: Vec<&str> = pilots
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["id"].as_str().unwrap())
            .collect();
        assert!(ids.contains(&"opendesk"));
    }

    #[tokio::test]
    async fn errors_carry_the_message() {
        let unknown = call("pilot_status", json!({ "id": "nope" })).await;
        assert!(unknown.unwrap_err().contains("Unknown pilot"));

        let status = call("pilot_status", json!({ "id": "opendesk" })).await;
        assert_eq!(status.unwrap()["installed"], false);

        let grant = json!({ "agentId": "ghost", "pilotId": "opendesk", "capability": "browser" });
        let granted = call("grant_pilot_capability", grant).await;
        assert!(granted.unwrap_err().contains("not found"));

        let revoke = json!({ "agentId": "writer", "pilotId": "opendesk", "capability": "nope" });
        let revoked = call("revoke_pilot_capability", revoke).await;
        assert!(revoked.unwrap_err().contains("no capability"));

        let permissions = call("agent_pilot_permissions", json!({ "agentId": "ghost" })).await;
        assert!(permissions.is_err());
    }
}
