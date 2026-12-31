//! `request_pilot`: an agent asks the person for a pilot it doesn't list.
//!
//! Offered in the person's own chats with an agent made on this computer,
//! when this computer has an installed pilot the agent doesn't list. Never
//! in a run something else started (a trigger, the email or calendar
//! check), never in a chat asked from a phone, never to Studio.
//!
//! ```text
//! request_pilot {pilot, reason}
//!   ─▶ check: a pilot the agent may ask for now, else the model reads why
//!   ─▶ gate: always an approval card, "Let <agent> use <pilot>? <reason>"
//!        (the card's agent and pilot name are Nandi's, never the model's)
//!   approve ─▶ apply: agent.md lists it (repository + commit), every
//!              capability granted; its tools come from the next step
//!   deny    ─▶ nothing changes; the model reads the refusal
//! ```
//!
//! The model asks and never grants: only the person's approval runs
//! [`apply`].

use serde_json::{json, Value};

use super::{agent_pilots, catalog, store, PilotDefinition};
use crate::db::{self, Db, PlannedCall};
use crate::engine::ToolOutcome;
use crate::llm::ToolSpec;
use crate::model::{SourceType, STUDIO_AGENT_ID};
use crate::services::domain::Agent;
use crate::services::repo_store::RepoStore;
use crate::services::AppState;

pub const NAME: &str = "request_pilot";
/// The keys Nandi sets on the card, whatever the model sent
pub const AGENT_KEY: &str = "agent";
pub const PILOT_NAME_KEY: &str = "pilotName";

pub fn is_request(tool: &str) -> bool {
    tool == NAME
}

/// Whether a run may offer it: the person's own chat with the agent, not
/// from a phone, and not a run a trigger or a check started (pure)
pub fn offered_in(agent_id: &str, conversation_id: &str, source: Option<SourceType>) -> bool {
    agent_id != STUDIO_AGENT_ID
        && db::is_chat(conversation_id, agent_id)
        && !db::is_phone_chat(conversation_id)
        && !crate::services::requests::tool::unattended(source)
}

/// The installed pilots of `pilots` that `agent` doesn't list (pure)
pub fn requestable(
    agent: &Agent,
    pilots: Vec<PilotDefinition>,
    installed: &[String],
) -> Vec<PilotDefinition> {
    let listed = super::tools::declared(agent);
    pilots
        .into_iter()
        .filter(|p| installed.contains(&p.id) && !listed.contains(&p.id))
        .collect()
}

/// The tool, naming the pilots the agent may ask for
pub fn spec(pilots: &[PilotDefinition]) -> ToolSpec {
    let list = pilots
        .iter()
        .map(|p| format!("`{}` ({}): {}", p.id, p.name, p.description))
        .collect::<Vec<_>>()
        .join("; ");
    ToolSpec {
        name: NAME.to_string(),
        description: format!(
            "Ask the person to let you use a pilot you don't have yet. Pilots on this computer \
you may ask for: {list}. Call it only when the task needs one: the person sees a card and \
decides. If they allow it, its tools are yours from your next step. If they don't, don't ask \
again: say what is left undone."
        ),
        input_schema: json!({
            "type": "object",
            "required": ["pilot", "reason"],
            "properties": {
                "pilot": {
                    "type": "string",
                    "enum": pilots.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
                    "description": "The pilot's ID"
                },
                "reason": {
                    "type": "string",
                    "description": "One line for the person: why the task needs it"
                }
            }
        }),
    }
}

/// The IDs of the catalog's pilots recorded as installed (no probe: this
/// runs every step)
async fn installed_ids(db: &Db) -> Vec<String> {
    let ids: Vec<String> = catalog::for_platform(catalog::current_platform())
        .into_iter()
        .map(|p| p.id)
        .collect();
    db.call(move |conn| {
        Ok(ids
            .into_iter()
            .filter(|id| store::load(conn, id).is_ok_and(|p| p.installed))
            .collect())
    })
    .await
    .unwrap_or_default()
}

/// The tool for this step of `agent_id`'s run, or `None` when the run
/// can't ask ([`offered_in`]), the agent came with a pack, or there is
/// nothing to ask for
pub async fn offered(
    db: &Db,
    store: &RepoStore,
    agent_id: &str,
    conversation_id: &str,
    source: Option<SourceType>,
) -> Option<ToolSpec> {
    if !offered_in(agent_id, conversation_id, source) || !agent_pilots::editable(store, agent_id) {
        return None;
    }
    let agent = store.agent(agent_id).ok()?;
    let pilots = requestable(
        &agent,
        catalog::for_platform(catalog::current_platform()),
        &installed_ids(db).await,
    );
    (!pilots.is_empty()).then(|| spec(&pilots))
}

fn pilot_arg(args: &Value) -> &str {
    args.get("pilot")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
}

/// The pilot a call asks for, or why the agent can't ask for it now:
/// checked before the person sees a card
pub async fn check(
    db: &Db,
    store: &RepoStore,
    agent_id: &str,
    args: &Value,
) -> Result<PilotDefinition, String> {
    if !agent_pilots::editable(store, agent_id) {
        return Err(
            "You came with a pack, so you can't ask for other pilots: tell the person what you \
would need instead."
                .to_string(),
        );
    }
    let agent = store.agent(agent_id)?;
    let pilots = requestable(
        &agent,
        catalog::for_platform(catalog::current_platform()),
        &installed_ids(db).await,
    );
    let id = pilot_arg(args);
    pilots.into_iter().find(|p| p.id == id).ok_or_else(|| {
        format!(
            "'{id}' isn't a pilot you can ask for now: it isn't installed, or you have it already."
        )
    })
}

/// Every `request_pilot` call waits for the person, and its card names the
/// agent and the pilot from Nandi's own records. For both engines, once
/// the step is planned.
pub fn gate(agent_id: &str, calls: &mut [PlannedCall]) {
    for call in calls.iter_mut().filter(|c| is_request(&c.tool)) {
        call.requires_approval = true;
        let pilot_name = catalog::find(pilot_arg(&call.args))
            .map(|p| p.name)
            .unwrap_or_default();
        if !call.args.is_object() {
            call.args = json!({});
        }
        if let Some(args) = call.args.as_object_mut() {
            args.insert(AGENT_KEY.into(), json!(agent_id));
            args.insert(PILOT_NAME_KEY.into(), json!(pilot_name));
        }
    }
}

/// Runs a call the person approved: `agent_id` lists the pilot and is
/// granted it. Records the grants when the app is there.
pub async fn apply(
    store: &RepoStore,
    db: &Db,
    state: Option<&AppState>,
    agent_id: &str,
    args: &Value,
) -> ToolOutcome {
    let pilot = match catalog::find(pilot_arg(args)) {
        Ok(pilot) => pilot,
        Err(e) => {
            return ToolOutcome {
                result: e,
                is_error: true,
            }
        }
    };
    match agent_pilots::add(store, db, agent_id, &pilot).await {
        Ok(_) => {
            if let Some(state) = state {
                for capability in &pilot.capabilities {
                    super::record_grant(state, agent_id, &pilot, capability, "granted");
                }
            }
            ToolOutcome {
                result: format!(
                    "The person let you use {}. Its tools are yours from your next step.",
                    pilot.name
                ),
                is_error: false,
            }
        }
        Err(e) => ToolOutcome {
            result: format!("Couldn't add {}: {e}", pilot.name),
            is_error: true,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::domain::AgentId;

    fn agent(pilots: &str) -> Agent {
        Agent::from_agent_md(
            AgentId::parse("writer").unwrap(),
            &format!("---\nname: Writer\npilots: [{pilots}]\n---\nWrite."),
        )
        .unwrap()
    }

    #[test]
    fn only_installed_pilots_the_agent_lacks_are_requestable() {
        let all = super::super::browser::definitions();
        let ids = |pilots: Vec<PilotDefinition>| -> Vec<String> {
            pilots.into_iter().map(|p| p.id).collect()
        };
        // Nothing installed: nothing to ask for
        assert!(requestable(&agent(""), all.clone(), &[]).is_empty());
        let installed = ["browser".to_string(), "browser-headless".to_string()];
        assert_eq!(
            ids(requestable(&agent(""), all.clone(), &installed)),
            ["browser", "browser-headless"]
        );
        // Listed already: not offered again
        assert_eq!(
            ids(requestable(&agent("browser"), all.clone(), &installed)),
            ["browser-headless"]
        );
        assert!(requestable(&agent("browser, browser-headless"), all, &installed).is_empty());
    }

    #[test]
    fn only_the_person_s_own_chats_offer_it() {
        let chat = "chat:abc";
        assert!(offered_in("writer", chat, Some(SourceType::User)));
        assert!(offered_in(
            "writer",
            &db::agent_conversation_id("writer"),
            None
        ));
        for source in [
            SourceType::Cron,
            SourceType::Webhook,
            SourceType::Email,
            SourceType::CalendarCheck,
            SourceType::Event,
            SourceType::Scheduled,
        ] {
            assert!(!offered_in("writer", chat, Some(source)), "{source:?}");
        }
        // Not Studio, not a phone, not a task's conversation
        assert!(!offered_in(STUDIO_AGENT_ID, chat, None));
        assert!(!offered_in("writer", "phone:dev1:abc", None));
        assert!(!offered_in("writer", "task:123", None));
        // Not an automation's conversation (a trigger's, a workflow step's)
        assert!(!offered_in("writer", "trigger:t1", None));
        assert!(!offered_in("writer", "workflow:r1:writer", None));
    }

    #[test]
    fn the_card_names_the_agent_and_pilot_from_nandi() {
        let mut calls = vec![PlannedCall {
            id: "c1".into(),
            tool: NAME.into(),
            args: json!({"pilot": "browser", "reason": "Read a page", "agent": "other-agent", "pilotName": "Anything"}),
            requires_approval: false,
        }];
        gate("writer", &mut calls);
        assert!(calls[0].requires_approval);
        assert_eq!(calls[0].args["agent"], "writer");
        assert_eq!(calls[0].args["pilotName"], "Browser");
        assert_eq!(calls[0].args["reason"], "Read a page");
    }

    #[test]
    fn the_spec_lists_only_what_may_be_asked_for() {
        let pilots: Vec<PilotDefinition> = super::super::browser::definitions()
            .into_iter()
            .filter(|p| p.id == "browser-headless")
            .collect();
        let spec = spec(&pilots);
        assert_eq!(spec.name, NAME);
        assert_eq!(
            spec.input_schema["properties"]["pilot"]["enum"],
            json!(["browser-headless"])
        );
        assert!(spec.description.contains("Browser (headless)"));
    }
}
