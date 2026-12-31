//! Steering and stopping child chats while they work.
//!
//! - **Stop** ([`mark_stopped`]): the child's delegation row ends as
//!   cancelled with who stopped it, *before* its run is cancelled, so the
//!   parent's call reads "stopped by the person" (or by the agent that
//!   started it), never the plain cancel the settle step would write. The
//!   parent goes on as soon as it has no open child. The child's run is
//!   then cancelled the normal way (`stop::stop_run` or the delegator), so
//!   its container work, its approvals and its own children end as after
//!   any cancel.
//! - **Message** ([`message_child`]): a user-role message in the child chat,
//!   linked to the child's run. The run reads it at its next step: the
//!   model history marks who it is from ([`MessageFrom`]), so it never
//!   reads as the parent agent's instructions when the person sent it.
//!
//! Both are kept in the run events of the child's run and of the parent's
//! (`agent://child_stopped`, `agent://child_messaged`).

use serde::{Deserialize, Serialize};
use specta::Type;

use super::children;
pub use crate::db::MessageFrom;
use crate::db::{self, role, MessageRow};
use crate::model::{RunStatus, RunSummary};
use crate::services::events::{AgentMessageAdded, NandiEvent};
use crate::services::AppState;

/// What the parent's call reads when the person stopped its child
pub const STOPPED_BY_PERSON: &str =
    "Stopped by the person: they stopped this child chat, so it has no answer. Go on without it.";

/// What the parent's call reads when it stopped the child itself
pub const STOPPED_BY_PARENT: &str =
    "Stopped from its parent chat (stop_child), so it has no answer. Go on without it.";

/// The longest message a child chat takes
pub const MAX_MESSAGE_CHARS: usize = 8_000;

/// What the parent's call reads, by who stopped its child
fn stopped_reason(by: MessageFrom) -> &'static str {
    match by {
        MessageFrom::Person => STOPPED_BY_PERSON,
        MessageFrom::ParentAgent => STOPPED_BY_PARENT,
    }
}

/// `agent://child_stopped`: a child chat was stopped by someone
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChildStopped {
    /// The run this record belongs to (the child's or its parent's)
    pub run_id: String,
    pub conversation_id: String,
    pub parent_run_id: String,
    /// The child's run, when it had one
    pub child_run_id: Option<String>,
    pub by: MessageFrom,
    /// The person's name, or the parent agent
    pub who: String,
}

impl NandiEvent for ChildStopped {
    const NAME: &'static str = "agent://child_stopped";
}

/// `agent://child_messaged`: someone sent a child chat a message
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChildMessaged {
    pub run_id: String,
    pub conversation_id: String,
    pub parent_run_id: String,
    pub child_run_id: String,
    pub message_id: String,
    pub from: MessageFrom,
    pub who: String,
}

impl NandiEvent for ChildMessaged {
    const NAME: &'static str = "agent://child_messaged";
}

fn is_live(run: &RunSummary) -> bool {
    matches!(
        run.status,
        RunStatus::Queued
            | RunStatus::Running
            | RunStatus::AwaitingApproval
            | RunStatus::AwaitingChildren
    )
}

/// The parent run of child chat `conversation_id` and the child's newest
/// run since its open row started, while the row is open
fn open_task(
    conn: &rusqlite::Connection,
    conversation_id: &str,
) -> rusqlite::Result<Option<(String, Option<RunSummary>)>> {
    use rusqlite::OptionalExtension;
    let open: Option<(String, i64)> = conn
        .query_row(
            "SELECT parent_run_id, started_at FROM delegations
              WHERE child_conversation_id = ?1 AND status = 'running'",
            [conversation_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    open.map(|(parent, since)| {
        Ok((
            parent,
            db::newest_conversation_run_since(conn, conversation_id, since)?,
        ))
    })
    .transpose()
}

/// Ends child chat `conversation_id`'s open row as stopped by `by`, and
/// records it on the child's run and the parent's; the parent goes on once
/// it has no open child. Call it before cancelling the child's run.
/// `false` when the chat had no open row (it had ended already).
pub async fn mark_stopped(
    state: &AppState,
    conversation_id: &str,
    by: MessageFrom,
    who: &str,
) -> Result<bool, String> {
    let Some(delegator) = state.a2a_delegator() else {
        return Ok(false);
    };
    let chat = conversation_id.to_string();
    let open = state.db().call(move |conn| open_task(conn, &chat)).await?;
    let (parent, child) = match open {
        Some((parent, child)) => (Some(parent), child),
        None => (None, None),
    };
    let Some(parent_run_id) = parent else {
        return Ok(false);
    };
    let child_run_id = child.as_ref().map(|run| run.id.clone());
    if !children::end_stopped(
        delegator,
        conversation_id,
        stopped_reason(by),
        child.as_ref(),
    )
    .await
    {
        return Ok(false);
    }
    let event = |run_id: &str| ChildStopped {
        run_id: run_id.to_string(),
        conversation_id: conversation_id.to_string(),
        parent_run_id: parent_run_id.clone(),
        child_run_id: child_run_id.clone(),
        by,
        who: who.to_string(),
    };
    let mut runs = vec![parent_run_id.clone()];
    runs.extend(child_run_id.clone());
    for run in runs {
        if let Err(e) = state.bus().record(&run, event(&run)).await {
            log::warn!("Child chat {conversation_id}: couldn't record the stop on {run}: {e}");
        }
    }
    Ok(true)
}

/// Sends `text` into child chat `conversation_id`, from `from`: its run
/// reads it at its next step. Refused when the chat isn't a child chat or
/// its work has ended. Returns the message's ID.
pub async fn message_child(
    state: &AppState,
    conversation_id: String,
    text: String,
    from: MessageFrom,
    who: String,
) -> Result<String, String> {
    if !db::is_child_chat(&conversation_id) {
        return Err("Only a child chat takes a message while it works".to_string());
    }
    let text = text.trim().to_string();
    if text.is_empty() {
        return Err("The message is empty".to_string());
    }
    if text.chars().count() > MAX_MESSAGE_CHARS {
        return Err(format!(
            "The message is longer than {MAX_MESSAGE_CHARS} characters"
        ));
    }
    let chat = conversation_id.clone();
    let open = state.db().call(move |conn| open_task(conn, &chat)).await?;
    let (parent, child) = match open {
        Some((parent, child)) => (Some(parent), child),
        None => (None, None),
    };
    let (Some(parent_run_id), Some(child)) = (parent, child.filter(is_live)) else {
        return Err("This child chat has finished, so nothing would read the message".to_string());
    };
    let message = MessageRow::new(
        uuid::Uuid::new_v4().to_string(),
        &conversation_id,
        Some(&child.id),
        role::USER,
        text,
        serde_json::json!({ "attachments": [], "from": from }),
    );
    let message_id = message.id.clone();
    state
        .bus()
        .add_message(
            &child.id,
            message.clone(),
            AgentMessageAdded {
                agent_id: child.agent_id.clone(),
                conversation_id: conversation_id.clone(),
                message: message.to_chat(),
            },
        )
        .await?;
    for run in [child.id.clone(), parent_run_id.clone()] {
        let event = ChildMessaged {
            run_id: run.clone(),
            conversation_id: conversation_id.clone(),
            parent_run_id: parent_run_id.clone(),
            child_run_id: child.id.clone(),
            message_id: message_id.clone(),
            from,
            who: who.clone(),
        };
        if let Err(e) = state.bus().record(&run, event).await {
            log::warn!("Child chat {conversation_id}: couldn't record the message on {run}: {e}");
        }
    }
    Ok(message_id)
}

/// Stops child chat `conversation_id` for the person: its row first (the
/// parent reads "stopped by the person"), then its run and what it started
pub async fn stop_child_chat(
    state: &AppState,
    conversation_id: String,
    by: String,
) -> Result<crate::services::stop::StopOutcome, String> {
    if !db::is_child_chat(&conversation_id) {
        return Err("That chat isn't a child chat".to_string());
    }
    let chat = conversation_id.clone();
    let child = state
        .db()
        .call(move |conn| db::newest_conversation_run(conn, &chat))
        .await?;
    match child.filter(is_live) {
        // `stop_run` marks the row stopped by the person first
        Some(run) => crate::services::stop::stop_run(state, run.id, by).await,
        None => {
            if mark_stopped(state, &conversation_id, MessageFrom::Person, &by).await? {
                Ok(crate::services::stop::StopOutcome::default())
            } else {
                Err("This child chat has already ended".to_string())
            }
        }
    }
}

/// Stops every open child chat of run `run_id` for the person; the run goes
/// on with "stopped by the person" for each
pub async fn stop_child_chats(
    state: &AppState,
    run_id: String,
    by: String,
) -> Result<crate::services::stop::StopOutcome, String> {
    let id = run_id.clone();
    let open = state
        .db()
        .call(move |conn| children::open_children(conn, &id))
        .await?;
    if open.is_empty() {
        return Err("This run has no child chat working".to_string());
    }
    let mut outcome = crate::services::stop::StopOutcome::default();
    for (_, chat, _) in open {
        match stop_child_chat(state, chat.clone(), by.clone()).await {
            Ok(one) => {
                outcome.stopped.extend(one.stopped);
                outcome.dropped.extend(one.dropped);
                outcome.browser_question = outcome.browser_question.or(one.browser_question);
                outcome.browser_after_error |= one.browser_after_error;
            }
            Err(e) => log::warn!("Stop all: child chat {chat}: {e}"),
        }
    }
    Ok(outcome)
}
