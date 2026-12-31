//! Settings from the chat: Nandi reads the person's settings and, with a
//! card they approve, changes a few of them, so "make it dark" or "use
//! Claude by default" needs no trip to Settings.
//!
//! ```text
//! settings_read {section?}
//!   ─▶ the values, and a link `nandi://settings/<section>` to open them
//!      (never a key or a secret reference)
//! settings_change {section, changes, reason}
//!   ─▶ check: valid values, and the managed policies' model ceiling
//!   ─▶ gate: always an approval card; the card's before and after are
//!        Nandi's own, whatever the model sent
//!   approve ─▶ apply: refused if the setting changed since the card was
//!              made, else the same service Settings calls
//!   deny    ─▶ nothing changes; the model reads the refusal
//! ```
//!
//! Both tools are Nandi's (the built-in agent), only when its `agent.md`
//! lists them, and only in the person's own desktop chat: never in a run a
//! trigger or a check started, never from a phone, never to Studio. The
//! model asks and never changes: only the person's approval runs
//! [`change::apply`]. The decision is in the run trail and the change is a
//! commit of `settings.yaml`.

pub mod change;
pub mod read;

use serde_json::{json, Value};

use crate::engine::ToolOutcome;
use crate::llm::ToolSpec;
use crate::model::SourceType;
use crate::services::builtin_agents::DEFAULT_AGENT;
use crate::services::repo_store::RepoStore;
use crate::services::AppState;

pub const SETTINGS_READ: &str = "settings_read";
pub const SETTINGS_CHANGE: &str = "settings_change";

pub fn is_read(tool: &str) -> bool {
    tool == SETTINGS_READ
}

pub fn is_change(tool: &str) -> bool {
    tool == SETTINGS_CHANGE
}

pub fn is_settings_tool(tool: &str) -> bool {
    is_read(tool) || is_change(tool)
}

/// The link that opens a Settings section from a chat message
pub fn link(section: &str) -> String {
    format!("nandi://settings/{section}")
}

/// Whether a run may offer them: Nandi in the person's own desktop chat,
/// not from a phone, not a run a trigger or a check started (pure)
pub fn offered_in(agent_id: &str, conversation_id: &str, source: Option<SourceType>) -> bool {
    agent_id == DEFAULT_AGENT
        && crate::services::pilots::request::offered_in(agent_id, conversation_id, source)
}

/// Whether Nandi's `agent.md` lists `tool` in `allowed-tools`
fn listed(store: &RepoStore, tool: &str) -> bool {
    store.agent(DEFAULT_AGENT).is_ok_and(|agent| {
        agent
            .capabilities()
            .tools()
            .allowed()
            .unwrap_or_default()
            .iter()
            .any(|t| t == tool)
    })
}

/// Whether `tool` may run for `agent_id` in this chat now
pub fn available(
    store: &RepoStore,
    agent_id: &str,
    conversation_id: &str,
    source: Option<SourceType>,
    tool: &str,
) -> bool {
    is_settings_tool(tool) && offered_in(agent_id, conversation_id, source) && listed(store, tool)
}

/// The tools for this step of `agent_id`'s run: the listed ones, when the
/// run may offer them
pub fn offered(
    store: &RepoStore,
    agent_id: &str,
    conversation_id: &str,
    source: Option<SourceType>,
) -> Vec<ToolSpec> {
    [read_spec(), change_spec()]
        .into_iter()
        .filter(|spec| available(store, agent_id, conversation_id, source, &spec.name))
        .collect()
}

fn read_spec() -> ToolSpec {
    ToolSpec {
        name: SETTINGS_READ.to_string(),
        description: "Read the person's settings: appearance (theme, palette, language), models (default model, which providers have a key), budget (token caps) and packages (registries). Keys are never shown. Each section comes with a link `nandi://settings/<section>`: put it in your reply so the person can open that page."
            .to_string(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "section": {
                    "type": "string",
                    "enum": read::SECTIONS,
                    "description": "One section; leave out for all"
                }
            }
        }),
    }
}

fn change_spec() -> ToolSpec {
    ToolSpec {
        name: SETTINGS_CHANGE.to_string(),
        description: "Ask the person to change a setting. The person sees a card with the before and after and decides. Sections and fields: appearance {theme: light|dark|system, palette: id or null, language: code or null}; models {defaultModel: \"provider:model\"}; budget {runTokens, treeTokens: whole numbers}. Read the current values first. If they don't allow it, don't ask again: say what is left unchanged."
            .to_string(),
        input_schema: json!({
            "type": "object",
            "required": ["section", "changes", "reason"],
            "properties": {
                "section": {
                    "type": "string",
                    "enum": change::SECTIONS,
                    "description": "The settings section"
                },
                "changes": {
                    "type": "object",
                    "description": "The fields to set, by name"
                },
                "reason": {
                    "type": "string",
                    "description": "One line for the person: why"
                }
            }
        }),
    }
}

/// Why a call is refused before the person sees a card, or `None`
pub fn refusal(
    store: &RepoStore,
    agent_id: &str,
    conversation_id: &str,
    source: Option<SourceType>,
    tool: &str,
    args: &Value,
) -> Option<String> {
    if !available(store, agent_id, conversation_id, source, tool) {
        return Some(format!("Tool '{tool}' is not available in this turn"));
    }
    if is_change(tool) {
        return change::plan(store, args).err();
    }
    None
}

/// Runs an allowed call: a read, or a change the person approved
pub async fn call(
    store: &RepoStore,
    state: Option<&AppState>,
    agent_id: &str,
    conversation_id: &str,
    source: Option<SourceType>,
    tool: &str,
    args: &Value,
) -> ToolOutcome {
    let refused = |result: String| ToolOutcome {
        result,
        is_error: true,
    };
    if !available(store, agent_id, conversation_id, source, tool) {
        return refused(format!("Tool '{tool}' is not available in this turn"));
    }
    let Some(state) = state else {
        return refused(format!("Tool '{tool}' is not available right now"));
    };
    if is_change(tool) {
        change::apply(state, args).await
    } else {
        read::call(state, args).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    #[test]
    fn only_nandi_in_the_person_s_own_desktop_chat_offers_them() {
        let chat = "chat:abc";
        assert!(offered_in(DEFAULT_AGENT, chat, Some(SourceType::User)));
        assert!(offered_in(
            DEFAULT_AGENT,
            &db::agent_conversation_id(DEFAULT_AGENT),
            None
        ));
        // Not another agent, Studio, a phone, a task, or an unattended run
        assert!(!offered_in("writer", chat, None));
        assert!(!offered_in(crate::model::STUDIO_AGENT_ID, chat, None));
        assert!(!offered_in(DEFAULT_AGENT, "phone:dev1:abc", None));
        assert!(!offered_in(DEFAULT_AGENT, "task:123", None));
        for source in [
            SourceType::Cron,
            SourceType::Webhook,
            SourceType::Email,
            SourceType::CalendarCheck,
            SourceType::Event,
            SourceType::Scheduled,
        ] {
            assert!(!offered_in(DEFAULT_AGENT, chat, Some(source)), "{source:?}");
        }
    }

    #[test]
    fn the_link_names_the_section() {
        assert_eq!(link("appearance"), "nandi://settings/appearance");
    }

    #[test]
    fn the_specs_name_the_sections_they_take() {
        assert_eq!(
            change_spec().input_schema["properties"]["section"]["enum"],
            json!(["appearance", "models", "budget"])
        );
        assert_eq!(
            read_spec().input_schema["properties"]["section"]["enum"],
            json!(["appearance", "models", "budget", "packages"])
        );
    }
}
