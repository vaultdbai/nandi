//! Child chats: a `delegate_to_agent` call that one of this Nandi's own
//! agents takes runs as a new chat for that agent, its own context, while
//! the calling run waits for it durably instead of blocking its turn.
//!
//! The LangGraph supervisor pattern, kept in `state.db`:
//!
//! | LangGraph                         | Nandi                                              |
//! | --------------------------------- | -------------------------------------------------- |
//! | a sub-agent called as a tool      | `delegate_to_agent`, one child chat per call       |
//! | `interrupt()` + the checkpointer  | the run's `awaiting_children` status + its rows    |
//! | resume with the sub-agent's answer | the child's final reply as the call's tool result |
//!
//! - **Start** (`Delegator::start_child`): the child chat
//!   (`child:<call id>`, `parent_id` the caller's chat), an outbound
//!   `delegations` row linked to the call (`child_conversation_id`,
//!   `parent_run_id`, `parent_call_id`), then the target's turn there.
//! - **Wait**: once a step's calls ran, a run with an open child moves to
//!   `awaiting_children` (`EventBus::await_children`) and frees its agent.
//!   Several calls in one step fan out at once, at most [`MAX_FAN_OUT`].
//! - **Settle** ([`watch`]): every `agent://turn_done` of a child chat's run
//!   ends its row; when a waiting run has no open child left, its agent is
//!   sent `ResumeChildren`, and each call reads its child's answer
//!   ([`outcome_for_call`]). A run that ends with open children stops them.
//! - **Restart** ([`reconcile`]): runs once at start, and whenever the
//!   events lag. A child's run left `running` was failed by
//!   `fail_interrupted_runs`, so its row ends with that failure; a waiting
//!   run with nothing open resumes.
//!
//! Trust: a child runs on its target's orchestrator with the target's own
//! agent.md and grants, never the caller's. Its approvals are its own.

use std::collections::HashSet;
use std::sync::{Arc, Weak};

use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};
use tokio::sync::broadcast::error::RecvError;

use super::delegator::Delegator;
use super::history;
use super::TaskStatus;
use crate::db::{self, PlannedCall};
use crate::engine::ToolOutcome;
use crate::model::{RunStatus, RunSummary};
use crate::services::events::{AgentApprovalRequest, AgentTurnDone, NandiEvent, RunContext};
use crate::services::orchestrator::OrchestratorCommand;
use crate::services::run_waiter;

/// How deep child chats nest: a child of a child of a child at most
pub const MAX_DEPTH: u32 = 3;

/// Child chats one model step may start
pub const MAX_FAN_OUT: usize = 5;

pub const TOO_DEEP: &str = "This chat is already a child chat three levels deep, so it can't \
start another one. Do this part yourself, or answer with what you have.";

pub const TOO_MANY: &str = "At most 5 delegate_to_agent calls run in one step. Wait for these \
answers, then ask for the rest.";

/// The run and tool call that wait for a child chat
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParentCall {
    pub agent_id: String,
    pub run_id: String,
    pub call_id: String,
    pub conversation_id: String,
}

/// How starting a child chat went
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChildStart {
    /// Its turn is submitted: the call waits for it
    Started {
        task_id: String,
        conversation_id: String,
    },
    /// Nobody here could take it; the history row says why
    Refused(String),
}

/// The calls of a step past [`MAX_FAN_OUT`] delegations, refused
pub fn over_fan_out(calls: &[PlannedCall]) -> HashSet<String> {
    calls
        .iter()
        .filter(|call| call.tool == super::tool::NAME)
        .skip(MAX_FAN_OUT)
        .map(|call| call.id.clone())
        .collect()
}

/// A child chat's title: the capability and the start of what it's asked
pub fn title(capability: &str, input: &Value) -> String {
    let text = input
        .as_str()
        .or_else(|| input.get("text").and_then(Value::as_str))
        .or_else(|| input.get("task").and_then(Value::as_str))
        .map(str::trim)
        .unwrap_or_default();
    let mut title = if text.is_empty() {
        capability.to_string()
    } else {
        format!("{capability}: {text}")
    };
    if title.chars().count() > 80 {
        title = title.chars().take(79).collect::<String>() + "…";
    }
    title
}

// ---------------------------------------------------------------------------
// Rows
// ---------------------------------------------------------------------------

/// Links delegation `task_id` to its child chat and the call waiting for it
pub fn link(
    conn: &Connection,
    task_id: &str,
    child_conversation_id: &str,
    parent: &ParentCall,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE delegations
            SET child_conversation_id = ?2, parent_run_id = ?3, parent_call_id = ?4
          WHERE id = ?1",
        params![
            task_id,
            child_conversation_id,
            parent.run_id,
            parent.call_id
        ],
    )?;
    Ok(())
}

/// The child chat delegation of `call_id` in `run_id`, if it started one
pub fn task_for_call(
    conn: &Connection,
    run_id: &str,
    call_id: &str,
) -> rusqlite::Result<Option<String>> {
    conn.query_row(
        "SELECT id FROM delegations
          WHERE parent_run_id = ?1 AND parent_call_id = ?2 AND child_conversation_id IS NOT NULL",
        params![run_id, call_id],
        |row| row.get(0),
    )
    .optional()
}

/// `run_id`'s child chats still open: (task ID, child chat)
pub fn open_children(conn: &Connection, run_id: &str) -> rusqlite::Result<Vec<(String, String)>> {
    let mut stmt = conn.prepare(
        "SELECT id, child_conversation_id FROM delegations
          WHERE parent_run_id = ?1 AND child_conversation_id IS NOT NULL AND status = 'running'
          ORDER BY started_at, rowid",
    )?;
    let rows = stmt.query_map([run_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
    rows.collect()
}

/// Every open child chat: (task ID, child chat, parent run)
fn every_open_child(conn: &Connection) -> rusqlite::Result<Vec<(String, String, String)>> {
    let mut stmt = conn.prepare(
        "SELECT id, child_conversation_id, parent_run_id FROM delegations
          WHERE child_conversation_id IS NOT NULL AND status = 'running'",
    )?;
    let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
    rows.collect()
}

/// A run whose children all ended and that waits for them: (agent, run)
type Ready = Option<(String, String)>;

/// Ends the open row of child chat `conversation_id` as `ended` and says
/// which run may go on: one immediate transaction, so a run deciding to
/// wait (`EventBus::await_children`) sees either the row open or ended,
/// never half of it. `None` when it has no open row.
fn end_child(
    conn: &mut Connection,
    conversation_id: &str,
    ended: &Ended,
) -> rusqlite::Result<Option<(String, Ready)>> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let open: Option<(String, String)> = tx
        .query_row(
            "SELECT id, parent_run_id FROM delegations
              WHERE child_conversation_id = ?1 AND status = 'running'",
            [conversation_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((task_id, parent_run_id)) = open else {
        return Ok(None);
    };
    tx.execute(
        "UPDATE delegations
            SET status = ?2, output = ?3, error = ?4, ended_at = ?5,
                tokens_in = ?6, tokens_out = ?7
          WHERE id = ?1",
        params![
            task_id,
            ended.status.as_str(),
            (!ended.output.is_null()).then(|| ended.output.to_string()),
            ended.error,
            db::now_ms(),
            ended.tokens_in,
            ended.tokens_out,
        ],
    )?;
    let ready = ready_parent(&tx, &parent_run_id)?;
    tx.commit()?;
    Ok(Some((task_id, ready)))
}

/// `run_id` when it waits on children and none is open any more
fn ready_parent(conn: &Connection, run_id: &str) -> rusqlite::Result<Ready> {
    let Some(run) = db::get_run(conn, run_id)? else {
        return Ok(None);
    };
    if run.status != RunStatus::AwaitingChildren || !open_children(conn, run_id)?.is_empty() {
        return Ok(None);
    }
    Ok(Some((run.agent_id, run.id)))
}

/// How a child's run ended, as its row keeps it
struct Ended {
    status: TaskStatus,
    output: Value,
    error: Option<String>,
    tokens_in: u32,
    tokens_out: u32,
}

impl Ended {
    fn of(run: &RunSummary, reply: &str) -> Self {
        let (status, output, error) = match run.status {
            RunStatus::Completed => (
                TaskStatus::Completed,
                super::executor::parse_reply(reply),
                None,
            ),
            RunStatus::Cancelled => (
                TaskStatus::Cancelled,
                Value::Null,
                Some("The child chat was stopped".to_string()),
            ),
            status => (
                TaskStatus::Failed,
                Value::Null,
                Some(
                    run.summary
                        .clone()
                        .unwrap_or_else(|| format!("The turn ended as {}", status.as_str())),
                ),
            ),
        };
        Self {
            status,
            output,
            error,
            tokens_in: run.input_tokens,
            tokens_out: run.output_tokens,
        }
    }

    fn never_started() -> Self {
        Self {
            status: TaskStatus::Failed,
            output: Value::Null,
            error: Some("Nandi closed before the child chat started".to_string()),
            tokens_in: 0,
            tokens_out: 0,
        }
    }
}

// ---------------------------------------------------------------------------
// The calling side
// ---------------------------------------------------------------------------

/// What `call_id` of `run_id` reads from its child chat: `None` when it
/// started none, `Some(None)` while the child is open, else its answer (or
/// why it failed) as the call's result
pub async fn outcome_for_call(
    db: &db::Db,
    run_id: &str,
    call_id: &str,
) -> Result<Option<Option<ToolOutcome>>, String> {
    let (run, call) = (run_id.to_string(), call_id.to_string());
    let Some(task_id) = db
        .call(move |conn| task_for_call(conn, &run, &call))
        .await?
    else {
        return Ok(None);
    };
    let Some(row) = history::get(db, &task_id).await? else {
        return Ok(None);
    };
    if row.status == TaskStatus::Running {
        return Ok(Some(None));
    }
    let mut outcome = super::tool::outcome_of(Ok(row));
    if let Ok(mut result) = serde_json::from_str::<Value>(&outcome.result) {
        if let Some(object) = result.as_object_mut() {
            object.insert("chat".into(), json!(db::child_conversation_id(call_id)));
            outcome.result = result.to_string();
        }
    }
    Ok(Some(Some(outcome)))
}

// ---------------------------------------------------------------------------
// Settling
// ---------------------------------------------------------------------------

/// After run `run_id` ended: a child chat's row ends (and its parent may
/// go on), and a run that ended with open children stops them
pub async fn settle(delegator: &Delegator, run_id: &str) {
    let id = run_id.to_string();
    let run = match delegator
        .deps()
        .db
        .call(move |conn| db::get_run(conn, &id))
        .await
    {
        Ok(Some(run)) => run,
        Ok(None) => return,
        Err(e) => {
            log::warn!("Child chats: couldn't read run {run_id}: {e}");
            return;
        }
    };
    if !run.status.is_finished() || run.status == RunStatus::Compacted {
        return;
    }
    if db::is_child_chat(&run.conversation_id) {
        end_child_of(delegator, &run).await;
    }
    stop_children(delegator, &run.id).await;
}

/// Ends the row of the child chat `run` ran in
async fn end_child_of(delegator: &Delegator, run: &RunSummary) {
    let deps = delegator.deps();
    let id = run.id.clone();
    let reply = deps
        .db
        .call(move |conn| run_waiter::final_reply(conn, &id))
        .await
        .unwrap_or_default();
    end(delegator, &run.conversation_id, Ended::of(run, &reply)).await;
}

/// Ends child chat `conversation_id`'s open row as `ended`, and resumes
/// its parent when that was its last open child; whether a row ended
async fn end(delegator: &Delegator, conversation_id: &str, ended: Ended) -> bool {
    let deps = delegator.deps();
    let chat = conversation_id.to_string();
    let closed = deps
        .db
        .call(move |conn| end_child(conn, &chat, &ended))
        .await;
    let (task_id, ready) = match closed {
        Ok(Some(closed)) => closed,
        Ok(None) => return false,
        Err(e) => {
            log::warn!("Child chat {conversation_id}: couldn't end its delegation: {e}");
            return false;
        }
    };
    if let Ok(Some(row)) = history::get(&deps.db, &task_id).await {
        deps.recorder().finished(&row).await;
    }
    resume(delegator, ready).await;
    true
}

/// Ends child chat `conversation_id`'s open row as stopped, with `reason`
/// for the parent's call (`child_control`): called before its run is
/// cancelled, so the settle step finds no open row and leaves it. Whether
/// a row ended.
pub(crate) async fn end_stopped(
    delegator: &Delegator,
    conversation_id: &str,
    reason: &str,
    run: Option<&RunSummary>,
) -> bool {
    let ended = Ended {
        status: TaskStatus::Cancelled,
        output: Value::Null,
        error: Some(reason.to_string()),
        tokens_in: run.map_or(0, |r| r.input_tokens),
        tokens_out: run.map_or(0, |r| r.output_tokens),
    };
    end(delegator, conversation_id, ended).await
}

async fn resume(delegator: &Delegator, ready: Ready) {
    let Some((agent_id, run_id)) = ready else {
        return;
    };
    log::info!("Run {run_id} of '{agent_id}': its child chats ended, it goes on");
    let sent = delegator
        .deps()
        .orchestrators
        .send(&agent_id, OrchestratorCommand::ResumeChildren { run_id })
        .await;
    if let Err(e) = sent {
        log::warn!("Couldn't resume '{agent_id}' after its child chats: {e}");
    }
}

/// Stops the open child chats of ended run `run_id` (and so theirs)
async fn stop_children(delegator: &Delegator, run_id: &str) {
    let deps = delegator.deps();
    let id = run_id.to_string();
    let open = deps
        .db
        .call(move |conn| open_children(conn, &id))
        .await
        .unwrap_or_default();
    for (_, chat) in open {
        let conversation = chat.clone();
        let child = deps
            .db
            .call(move |conn| db::newest_conversation_run(conn, &conversation))
            .await
            .ok()
            .flatten();
        match child {
            Some(child) if !child.status.is_finished() => {
                log::info!("Run {run_id} ended: stopping its child chat {chat}");
                delegator.executor().stop(&child.agent_id, &child.id).await;
            }
            Some(child) => end_child_of(delegator, &child).await,
            None => {
                let ended = Ended {
                    status: TaskStatus::Cancelled,
                    ..Ended::never_started()
                };
                end(delegator, &chat, ended).await;
            }
        }
    }
}

/// `agent://child_needs_approval`, on the parent's run: one of its child
/// chats waits for the person's approval (the card shows in both chats)
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ChildNeedsApproval {
    pub run_id: String,
    pub conversation_id: String,
    pub child_run_id: String,
    pub approval_id: String,
    pub tool: String,
}

impl NandiEvent for ChildNeedsApproval {
    const NAME: &'static str = "agent://child_needs_approval";
}

/// What the waiting parent reads when it goes on
fn approval_note(chat: &str, tool: &str) -> String {
    format!(
        "[While you waited, child chat {chat} asked the person to approve `{tool}`. Only the person \
answers it, in that chat or this one; you can't approve it. Tell them if it matters.]"
    )
}

/// A child chat's run asked for an approval: its parent's run is told,
/// in its events and in a note it reads when it goes on
async fn note_approval(delegator: &Delegator, payload: &Value) {
    let (Some(chat), Some(child_run), Some(approval_id)) = (
        payload["conversationId"].as_str(),
        payload["runId"].as_str(),
        payload["approvalId"].as_str(),
    ) else {
        return;
    };
    if !db::is_child_chat(chat) {
        return;
    }
    let deps = delegator.deps();
    let conversation = chat.to_string();
    let parent = deps
        .db
        .call(move |conn| {
            let id: Option<String> = conn
                .query_row(
                    "SELECT parent_run_id FROM delegations
                      WHERE child_conversation_id = ?1 AND status = 'running'",
                    [&conversation],
                    |row| row.get(0),
                )
                .optional()?;
            Ok(match id {
                Some(id) => db::get_run(conn, &id)?,
                None => None,
            })
        })
        .await
        .ok()
        .flatten();
    let Some(parent) = parent else {
        return;
    };
    let tool = payload["message"]["tool"]
        .as_str()
        .unwrap_or("a tool")
        .to_string();
    let event = ChildNeedsApproval {
        run_id: parent.id.clone(),
        conversation_id: chat.to_string(),
        child_run_id: child_run.to_string(),
        approval_id: approval_id.to_string(),
        tool: tool.clone(),
    };
    if let Err(e) = deps.bus.record(&parent.id, event).await {
        log::warn!(
            "Child chat {chat}: couldn't tell run {} of its approval: {e}",
            parent.id
        );
    }
    if parent.status.is_finished() {
        return;
    }
    let ctx = RunContext {
        agent_id: parent.agent_id.clone(),
        agent_name: parent.agent_id.clone(),
        conversation_id: parent.conversation_id.clone(),
        run_id: parent.id.clone(),
    };
    let note = db::MessageRow::new(
        uuid::Uuid::new_v4().to_string(),
        &parent.conversation_id,
        Some(&parent.id),
        db::role::USER,
        approval_note(chat, &tool),
        json!({ "attachments": [], "continuation": true }),
    );
    if let Err(e) = deps.bus.add_continuation(&ctx, note).await {
        log::warn!(
            "Child chat {chat}: couldn't leave run {} a note: {e}",
            parent.id
        );
    }
}

/// Brings every child chat and waiting run up to date with the runs, as
/// after a restart (or missed events): rows of ended children end, the
/// children of ended runs stop, and waiting runs with nothing open resume.
/// `at_start`: a row whose chat has no run yet never started (the app
/// closed between the two); later it may be starting right now.
pub async fn reconcile(delegator: &Delegator, at_start: bool) {
    let db = &delegator.deps().db;
    let open = db
        .call(|conn| every_open_child(conn))
        .await
        .unwrap_or_default();
    for (_, chat, parent_run_id) in open {
        let (conversation, parent) = (chat.clone(), parent_run_id.clone());
        let found = db
            .call(move |conn| {
                Ok((
                    db::newest_conversation_run(conn, &conversation)?,
                    db::get_run(conn, &parent)?,
                ))
            })
            .await;
        let Ok((child, parent)) = found else {
            continue;
        };
        match child {
            Some(child) if child.status.is_finished() && child.status != RunStatus::Compacted => {
                end_child_of(delegator, &child).await;
            }
            Some(_) => {}
            None if at_start => {
                end(delegator, &chat, Ended::never_started()).await;
            }
            None => {}
        }
        if parent.is_none_or(|run| run.status.is_finished()) {
            stop_children(delegator, &parent_run_id).await;
        }
    }
    let waiting = db
        .call(|conn| {
            let runs = db::runs_awaiting_children(conn)?;
            runs.iter()
                .map(|run| ready_parent(conn, &run.id))
                .collect::<rusqlite::Result<Vec<_>>>()
        })
        .await
        .unwrap_or_default();
    for ready in waiting {
        resume(delegator, ready).await;
    }
}

/// Settles child chats as runs end, for as long as the delegator lives.
/// Subscribed before the first [`reconcile`], so no end is missed.
pub fn watch(delegator: &Arc<Delegator>, runtime: &tokio::runtime::Handle) {
    let mut events = delegator.deps().broadcast.subscribe();
    let weak: Weak<Delegator> = Arc::downgrade(delegator);
    runtime.spawn(async move {
        if let Some(delegator) = weak.upgrade() {
            reconcile(&delegator, true).await;
        }
        loop {
            let event = events.recv().await;
            let Some(delegator) = weak.upgrade() else {
                break;
            };
            match event {
                Ok(event) if event.event == AgentTurnDone::NAME => {
                    if let Some(run_id) = event.payload["runId"].as_str() {
                        settle(&delegator, run_id).await;
                    }
                }
                Ok(event) if event.event == AgentApprovalRequest::NAME => {
                    note_approval(&delegator, &event.payload).await;
                }
                Ok(_) => {}
                Err(RecvError::Lagged(_)) => reconcile(&delegator, false).await,
                Err(RecvError::Closed) => break,
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn delegate(id: &str) -> PlannedCall {
        PlannedCall {
            id: id.into(),
            tool: super::super::tool::NAME.into(),
            args: json!({}),
            requires_approval: false,
        }
    }

    #[test]
    fn a_step_starts_five_children_at_most() {
        let mut calls: Vec<PlannedCall> = (0..7).map(|i| delegate(&format!("d{i}"))).collect();
        calls.insert(
            2,
            PlannedCall {
                id: "shell".into(),
                tool: "shell".into(),
                args: json!({}),
                requires_approval: false,
            },
        );
        let refused = over_fan_out(&calls);
        assert_eq!(refused, HashSet::from(["d5".to_string(), "d6".to_string()]));
        assert!(over_fan_out(&calls[..4]).is_empty());
    }

    #[test]
    fn a_child_chat_is_titled_by_its_capability_and_ask() {
        assert_eq!(
            title("summarize", &json!({"text": " the paper "})),
            "summarize: the paper"
        );
        assert_eq!(
            title("research", &json!("flights to Pune")),
            "research: flights to Pune"
        );
        assert_eq!(title("general", &json!({"n": 1})), "general");
        let long = title("x", &json!("y".repeat(200)));
        assert_eq!(long.chars().count(), 80);
        assert!(long.ends_with('…'));
    }
}
