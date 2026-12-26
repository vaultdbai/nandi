//! A parent supervises its child chats: `children_status`, `message_child`
//! and `stop_child`, offered with `delegate_to_agent`; and Nandi's
//! read-only `runs_list` of the person's live runs.
//!
//! Scope (trust): a run reaches only the child chats started from its own
//! chat, and their children, all the way down. Any other chat is refused
//! as "not one of this chat's child chats". None of these tools approves
//! anything: a child's approval stays with the person, who answers it from
//! the child chat or the parent's (the same record).

use std::collections::HashSet;

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

use super::child_control::{self, MessageFrom};
use crate::db;
use crate::engine::ToolOutcome;
use crate::llm::ToolSpec;
use crate::model::{RunStatus, RunSummary};
use crate::services::AppState;

pub const CHILDREN_STATUS: &str = "children_status";
pub const MESSAGE_CHILD: &str = "message_child";
pub const STOP_CHILD: &str = "stop_child";
pub const RUNS_LIST: &str = "runs_list";

/// The parent's tools, offered next to `delegate_to_agent`
pub const PARENT_TOOLS: [&str; 3] = [CHILDREN_STATUS, MESSAGE_CHILD, STOP_CHILD];

pub fn is_supervise_tool(name: &str) -> bool {
    PARENT_TOOLS.contains(&name) || name == RUNS_LIST
}

const NOT_YOURS: &str = "That chat is not one of this chat's child chats, so you can't reach it. children_status lists the ones you can.";

pub fn parent_specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec {
            name: CHILDREN_STATUS.into(),
            description:
                "How the child chats started from this chat stand, and theirs: each one's \
chat ID, agent, state (working, waiting for the person's approval and on what, waiting on its own \
children, done, failed, stopped), its last step in one line, and the tokens it used."
                    .into(),
            input_schema: json!({ "type": "object", "properties": {} }),
        },
        ToolSpec {
            name: MESSAGE_CHILD.into(),
            description:
                "Send new direction to one of this chat's child chats while it works. It \
reaches the child at its next step, marked as from you (the agent that asked), not from the person."
                    .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "chat": { "type": "string", "description": "The child chat's ID, from children_status" },
                    "text": { "type": "string", "description": "What to tell it" }
                },
                "required": ["chat", "text"]
            }),
        },
        ToolSpec {
            name: STOP_CHILD.into(),
            description: "Stop one of this chat's child chats (and what it started). Its \
delegate_to_agent call then answers \"stopped\", and the waiting run goes on without it."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "chat": { "type": "string", "description": "The child chat's ID, from children_status" }
                },
                "required": ["chat"]
            }),
        },
    ]
}

pub fn runs_list_spec() -> ToolSpec {
    ToolSpec {
        name: RUNS_LIST.into(),
        description: "The person's live runs, with every agent: run ID, agent, state, what it \
waits on (an approval and its tool, or its child chats) and when it started. Read-only."
            .into(),
        input_schema: json!({ "type": "object", "properties": {} }),
    }
}

fn error(text: impl Into<String>) -> ToolOutcome {
    ToolOutcome {
        result: text.into(),
        is_error: true,
    }
}

fn ok(value: Value) -> ToolOutcome {
    ToolOutcome {
        result: value.to_string(),
        is_error: false,
    }
}

// ---------------------------------------------------------------------------
// Scope and state, from the database
// ---------------------------------------------------------------------------

/// Every child chat under `conversation_id`: the ones its runs started,
/// then theirs, in the order they were found
pub fn descendant_chats(conn: &Connection, conversation_id: &str) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT d.child_conversation_id FROM delegations d
           JOIN runs r ON r.id = d.parent_run_id
          WHERE r.conversation_id = ?1 AND d.child_conversation_id IS NOT NULL
          ORDER BY d.started_at, d.rowid",
    )?;
    let mut seen = HashSet::new();
    let mut order = Vec::new();
    let mut todo = vec![conversation_id.to_string()];
    while let Some(chat) = todo.pop() {
        let found: Vec<String> = stmt
            .query_map([&chat], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for child in found {
            if order.len() < 200 && seen.insert(child.clone()) {
                order.push(child.clone());
                todo.push(child);
            }
        }
    }
    Ok(order)
}

/// The tools of a run's pending approvals: what it waits on
fn pending_tools(conn: &Connection, run_id: &str) -> rusqlite::Result<Vec<String>> {
    let mut stmt =
        conn.prepare("SELECT tool FROM approvals WHERE run_id = ?1 AND status = 'pending'")?;
    let rows = stmt.query_map([run_id], |row| row.get(0))?;
    rows.collect()
}

/// A child's state in a word, and what it waits on
fn state_of(conn: &Connection, run: &RunSummary) -> rusqlite::Result<(&'static str, Vec<String>)> {
    let waiting = pending_tools(conn, &run.id)?;
    let state = match run.status {
        RunStatus::Queued | RunStatus::Running if waiting.is_empty() => "working",
        RunStatus::Queued | RunStatus::Running | RunStatus::AwaitingApproval => {
            "waiting_for_approval"
        }
        RunStatus::AwaitingChildren => "waiting_for_children",
        RunStatus::Completed | RunStatus::Compacted => "done",
        RunStatus::Cancelled => "stopped",
        _ => "failed",
    };
    Ok((state, waiting))
}

/// The run's last step in one line: its last reply text, else its last call
fn last_step(conn: &Connection, run_id: &str) -> rusqlite::Result<String> {
    let messages = db::list_run_messages(conn, run_id)?;
    let line = messages
        .iter()
        .rev()
        .find_map(|m| match m.role.as_str() {
            db::role::ASSISTANT if !m.content.trim().is_empty() => Some(m.content.clone()),
            db::role::TOOL_CALL => m.metadata["tool"].as_str().map(|t| format!("called {t}")),
            _ => None,
        })
        .unwrap_or_default();
    let line = line.lines().next().unwrap_or_default().trim().to_string();
    Ok(if line.chars().count() > 120 {
        line.chars().take(119).collect::<String>() + "…"
    } else {
        line
    })
}

/// `children_status` for the chat `conversation_id`
pub fn children_status(conn: &Connection, conversation_id: &str) -> rusqlite::Result<Value> {
    let mut out = Vec::new();
    for chat in descendant_chats(conn, conversation_id)? {
        // A reused chat has one row per task: report the newest task
        let since: Option<i64> = conn
            .query_row(
                "SELECT started_at FROM delegations WHERE child_conversation_id = ?1
                  ORDER BY started_at DESC, rowid DESC LIMIT 1",
                [&chat],
                |row| row.get(0),
            )
            .optional()?;
        let run = match since {
            Some(since) => db::newest_conversation_run_since(conn, &chat, since)?,
            None => None,
        };
        let Some(run) = run else {
            out.push(json!({ "chat": chat, "state": "starting" }));
            continue;
        };
        let (state, waiting) = state_of(conn, &run)?;
        let parent: Option<String> = conn
            .query_row(
                "SELECT r.conversation_id FROM delegations d JOIN runs r ON r.id = d.parent_run_id
                  WHERE d.child_conversation_id = ?1
                  ORDER BY d.started_at DESC, d.rowid DESC LIMIT 1",
                [&chat],
                |row| row.get(0),
            )
            .ok();
        out.push(json!({
            "chat": chat,
            "agent": run.agent_id,
            "state": state,
            "waiting_on": waiting,
            "last_step": last_step(conn, &run.id)?,
            "tokens": u64::from(run.input_tokens) + u64::from(run.output_tokens),
            "under": parent.filter(|p| p != conversation_id),
        }));
    }
    Ok(json!({ "children": out }))
}

/// `runs_list`: the live runs of every agent, oldest first
pub fn runs_list(conn: &Connection) -> rusqlite::Result<Value> {
    let mut stmt = conn.prepare(
        "SELECT id FROM runs
          WHERE status IN ('queued', 'running', 'awaiting_approval', 'awaiting_children')
          ORDER BY started_at LIMIT 100",
    )?;
    let ids: Vec<String> = stmt
        .query_map(params![], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut out = Vec::new();
    for id in ids {
        let Some(run) = db::get_run(conn, &id)? else {
            continue;
        };
        let (state, waiting) = state_of(conn, &run)?;
        out.push(json!({
            "run": run.id,
            "agent": run.agent_id,
            "chat": run.conversation_id,
            "state": state,
            "waiting_on": waiting,
            "started": chrono::DateTime::from_timestamp_millis(run.started_at as i64)
                .map(|t| t.to_rfc3339()),
        }));
    }
    Ok(json!({ "runs": out }))
}

// ---------------------------------------------------------------------------
// The calls
// ---------------------------------------------------------------------------

/// Runs one supervise tool for the run `run_id` of `agent_id`, in chat
/// `conversation_id`
pub async fn call(
    state: &AppState,
    agent_id: &str,
    conversation_id: &str,
    tool: &str,
    args: &Value,
) -> ToolOutcome {
    let conversation = conversation_id.to_string();
    match tool {
        RUNS_LIST => {
            if agent_id != crate::services::builtin_agents::DEFAULT_AGENT {
                return error("runs_list is Nandi's");
            }
            match state.db().call(|conn| runs_list(conn)).await {
                Ok(value) => ok(value),
                Err(e) => error(e),
            }
        }
        CHILDREN_STATUS => match state
            .db()
            .call(move |conn| children_status(conn, &conversation))
            .await
        {
            Ok(value) => ok(value),
            Err(e) => error(e),
        },
        MESSAGE_CHILD | STOP_CHILD => {
            let Some(chat) = args["chat"].as_str().map(str::to_string) else {
                return error("Name the child chat: `chat`, from children_status");
            };
            let wanted = chat.clone();
            let ours = state
                .db()
                .call(move |conn| Ok(descendant_chats(conn, &conversation)?.contains(&wanted)))
                .await;
            match ours {
                Ok(true) => {}
                Ok(false) => return error(NOT_YOURS),
                Err(e) => return error(e),
            }
            let who = state.store().display_name(agent_id);
            if tool == MESSAGE_CHILD {
                let text = args["text"].as_str().unwrap_or_default().to_string();
                match child_control::message_child(
                    state,
                    chat.clone(),
                    text,
                    MessageFrom::ParentAgent,
                    who,
                )
                .await
                {
                    Ok(id) => ok(json!({ "sent": true, "chat": chat, "message": id })),
                    Err(e) => error(e),
                }
            } else {
                stop(state, &chat, &who).await
            }
        }
        _ => error(format!("Unknown tool '{tool}'")),
    }
}

/// `stop_child`: the row first (the waiting run reads "stopped"), then the
/// child's run the way any stop cancels it
async fn stop(state: &AppState, chat: &str, who: &str) -> ToolOutcome {
    match child_control::mark_stopped(state, chat, MessageFrom::ParentAgent, who).await {
        Ok(true) => {}
        Ok(false) => return error("That child chat has already ended"),
        Err(e) => return error(e),
    }
    let id = chat.to_string();
    let child = state
        .db()
        .call(move |conn| db::newest_conversation_run(conn, &id))
        .await
        .ok()
        .flatten();
    if let Some(run) = child.filter(|run| !run.status.is_finished()) {
        if let Err(e) = crate::services::stop::stop_run(state, run.id, who.to_string()).await {
            log::warn!("stop_child: couldn't stop {chat}'s run: {e}");
        }
    }
    ok(json!({ "stopped": true, "chat": chat }))
}
