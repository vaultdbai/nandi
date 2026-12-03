//! `problems_list`: Nandi reads what went wrong on this computer (the same
//! record Home lists), with the known fix for each, so it can explain and
//! walk the user through it. Read-only, on the host, offered only to Nandi
//! when its `agent.md` lists it in `allowed-tools`.
//!
//! Never in a run for someone else (`SourceType::Agent`): what is wrong on
//! the user's computer is the user's business.

use serde_json::{json, Value};

use super::suggestions::suggestion;
use super::{list, Problem};
use crate::engine::ToolOutcome;
use crate::llm::ToolSpec;
use crate::model::SourceType;
use crate::services::builtin_agents::DEFAULT_AGENT;
use crate::services::repo_store::RepoStore;

pub const PROBLEMS_LIST: &str = "problems_list";

/// What a run for someone else is told when it calls the tool
pub const REFUSED_FOR_OTHERS: &str =
    "The user's problems aren't available while you answer for someone else";

pub fn is_problems_tool(name: &str) -> bool {
    name == PROBLEMS_LIST
}

/// Whether a run started from `source` may read the problems: never one
/// delegated by someone else
pub fn allowed_in(source: Option<SourceType>) -> bool {
    source != Some(SourceType::Agent)
}

/// The tool, when `agent_id` is Nandi and its `agent.md` lists it
pub fn offered(store: &RepoStore, agent_id: &str, source: Option<SourceType>) -> Vec<ToolSpec> {
    if agent_id != DEFAULT_AGENT || !allowed_in(source) {
        return Vec::new();
    }
    let Ok(agent) = store.agent(agent_id) else {
        return Vec::new();
    };
    let allowed = agent.capabilities().tools().allowed().unwrap_or_default();
    if allowed.iter().any(|t| t == PROBLEMS_LIST) {
        vec![spec()]
    } else {
        Vec::new()
    }
}

pub fn spec() -> ToolSpec {
    ToolSpec {
        name: PROBLEMS_LIST.to_string(),
        description: "List what is wrong on this computer right now: a sandbox image that did \
not download, a Docker network that was not created, Docker off, an agent container that did not \
start, a port in use. Each has the real error `message`, a `suggestion` (the known fix, when \
there is one) and whether the user can press Try again on Home (`can_retry`). Call it when the \
user says something is broken or an agent will not run, then explain the cause plainly and walk \
them through the suggestion. Nothing is listed when all is well. An unreachable relay is never a \
problem."
            .to_string(),
        input_schema: json!({ "type": "object", "properties": {} }),
    }
}

/// A problem as the model sees it. Pure, for tests (`now` in epoch ms).
pub fn for_model(problem: &Problem, now: f64) -> Value {
    let fix = problem.help_topic.as_deref().and_then(suggestion);
    json!({
        "id": problem.id,
        "message": problem.message,
        "help_topic": problem.help_topic,
        "suggestion_title": fix.as_ref().map(|s| s.title),
        "suggestion": fix.as_ref().map(|s| s.answer),
        "can_retry": problem.retry.is_some(),
        "minutes_ago": ((now - problem.first_seen) / 60_000.0).max(0.0).round(),
    })
}

/// Runs the tool
pub fn call() -> ToolOutcome {
    let now = crate::db::now_ms() as f64;
    let problems: Vec<Value> = list().iter().map(|p| for_model(p, now)).collect();
    let note = if problems.is_empty() {
        "Nothing is wrong that Nandi knows of."
    } else {
        "The user sees these on Home, with Try again and Dismiss."
    };
    ToolOutcome {
        result: json!({ "problems": problems, "note": note }).to_string(),
        is_error: false,
    }
}
