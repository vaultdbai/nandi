//! `help_topics`: Nandi reads the built-in help guide itself, so a
//! model-backed Nandi answers "how do I add a folder?" from the same topics
//! the app shows when no model can answer. Read-only, on the host, offered
//! only to Nandi when its `agent.md` lists it in `allowed-tools`. A tool,
//! not prompt text: the topics cost no tokens until Nandi asks.
//!
//! The answers come in English (as `problems_list` does); Nandi replies in
//! the user's language. The question is matched against the guide's keywords
//! in every language, so a question in any of them finds its topic.

use serde_json::{json, Value};

use super::{home_values, ranked, topics_for, Offered, MAX_RELATED};
use crate::engine::ToolOutcome;
use crate::llm::ToolSpec;
use crate::services::builtin_agents::DEFAULT_AGENT;
use crate::services::problems::suggestions::suggestion;
use crate::services::repo_store::RepoStore;

pub const HELP_TOPICS: &str = "help_topics";

pub fn is_help_tool(name: &str) -> bool {
    name == HELP_TOPICS
}

/// The tool, when `agent_id` is Nandi and its `agent.md` lists it
pub fn offered(store: &RepoStore, agent_id: &str) -> Vec<ToolSpec> {
    if agent_id != DEFAULT_AGENT {
        return Vec::new();
    }
    let Ok(agent) = store.agent(agent_id) else {
        return Vec::new();
    };
    let allowed = agent.capabilities().tools().allowed().unwrap_or_default();
    if allowed.iter().any(|t| t == HELP_TOPICS) {
        vec![spec()]
    } else {
        Vec::new()
    }
}

pub fn spec() -> ToolSpec {
    ToolSpec {
        name: HELP_TOPICS.to_string(),
        description: "Read Nandi's built-in help guide: short, accurate answers about how Nandi \
itself works and where things are (installing Docker, connecting a model, agent images, shared \
folders, MCP servers and connectors, AWS, the Lock box, delegation, pilots and the browser, \
playbooks, automations, joining a relay). Call it when the user asks how to do something in Nandi \
or where a setting is, with their question as `question` (any language). With no question it \
lists every topic id and title. Answer from the topic in the user's language, and name where in \
the app to go. Never invent a setting the topic doesn't mention."
            .to_string(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "question": {
                    "type": "string",
                    "description": "What the user asked, in their words"
                }
            }
        }),
    }
}

/// The topic as the model sees it: its English words, with this home's
/// own names filled in. `None` when the locale has no words for it.
fn for_model(id: &str, links: &[super::HelpLink]) -> Option<Value> {
    let words = suggestion(id)?;
    let mut answer = words.answer.to_string();
    for (key, value) in home_values() {
        answer = answer.replace(&format!("{{{{{key}}}}}"), &value);
    }
    Some(json!({
        "id": id,
        "title": words.title,
        "answer": answer,
        "go_to": links.iter().map(|l| l.target.as_str()).collect::<Vec<_>>(),
    }))
}

/// The guide's reply to `question`: the best topics with their answers, or
/// the index of every topic when nothing matches. Pure, for tests.
pub fn lookup(question: &str, offered: Offered) -> Value {
    let found: Vec<Value> = ranked(question, offered)
        .into_iter()
        .take(1 + MAX_RELATED)
        .filter_map(|t| for_model(&t.id, &t.links))
        .collect();
    if !found.is_empty() {
        return json!({ "topics": found });
    }
    let index: Vec<Value> = topics_for(offered)
        .iter()
        .filter_map(|t| suggestion(&t.id).map(|w| json!({ "id": t.id, "title": w.title })))
        .collect();
    json!({
        "topics": [],
        "note": "No topic matched. These are all the topics; ask again with a clearer question, or answer without the guide.",
        "index": index,
    })
}

/// Runs the tool
pub fn call(args: &Value) -> ToolOutcome {
    let question = args["question"].as_str().unwrap_or_default();
    ToolOutcome {
        result: lookup(question, Offered::here()).to_string(),
        is_error: false,
    }
}
