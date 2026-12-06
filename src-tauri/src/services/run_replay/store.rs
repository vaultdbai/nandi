//! The `run_replays` table (migration 019), and the copy of a run's record
//! a replay starts from.

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use specta::Type;

use crate::db::{self, role, AssistantMeta, MessageRow, ToolCallMeta};
use crate::model::{ApprovalStatus, Timestamp, ToolCallStatus};
use crate::services::history;

/// Metadata key on a message a replay copied: the original message's ID
pub const COPY_KEY: &str = "replayCopyOf";

/// One replay: the row written before its run starts
#[derive(Debug, Clone, PartialEq)]
pub struct Replay {
    /// The new run
    pub run_id: String,
    /// The run it replays
    pub replay_of: String,
    /// The step it ran again from (0 for the first)
    pub from_step: u32,
    /// The model the person chose; `None`: the agent's own
    pub model: Option<String>,
    /// The changed instruction the person added
    pub instruction: Option<String>,
    /// The agent's definition changed after the first run: today's is used
    pub new_definition: bool,
}

/// A run on the other side of a replay link
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ReplayLink {
    pub run_id: String,
    /// The step the replay ran again from (0 for the first)
    pub from_step: u32,
    /// The model chosen for the replay; `None`: the agent's own
    pub model: Option<String>,
    /// The changed instruction added to the replay
    pub instruction: Option<String>,
    /// The agent's definition changed after the replayed run: the replay
    /// used today's
    pub new_definition: bool,
    pub created_at: Timestamp,
}

/// Both directions of a run's replay links
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ReplayLinks {
    /// The run this one replays ("Replayed from …"); its `run_id` is the
    /// replayed run's
    pub replayed_from: Option<ReplayLink>,
    /// The runs that replay this one ("Replays: …"), oldest first; each
    /// `run_id` is a replay's
    pub replays: Vec<ReplayLink>,
}

pub fn record(conn: &Connection, replay: &Replay) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO run_replays (run_id, replay_of, from_step, model, instruction,
                                  new_definition, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            replay.run_id,
            replay.replay_of,
            replay.from_step,
            replay.model,
            replay.instruction,
            replay.new_definition,
            db::now_ms(),
        ],
    )?;
    Ok(())
}

/// The model chosen for `run_id`, when it is a replay with one
pub fn model_for(conn: &Connection, run_id: &str) -> rusqlite::Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT model FROM run_replays WHERE run_id = ?1",
            [run_id],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten())
}

fn link(row: &rusqlite::Row, run_id_column: &str) -> rusqlite::Result<ReplayLink> {
    Ok(ReplayLink {
        run_id: row.get(run_id_column)?,
        from_step: row.get("from_step")?,
        model: row.get("model")?,
        instruction: row.get("instruction")?,
        new_definition: row.get("new_definition")?,
        created_at: db::ts(row.get("created_at")?),
    })
}

/// The run `run_id` replays, and the runs that replay it
pub fn links(conn: &Connection, run_id: &str) -> rusqlite::Result<ReplayLinks> {
    let replayed_from = conn
        .query_row(
            "SELECT * FROM run_replays WHERE run_id = ?1",
            [run_id],
            |row| link(row, "replay_of"),
        )
        .optional()?;
    let mut stmt =
        conn.prepare("SELECT * FROM run_replays WHERE replay_of = ?1 ORDER BY created_at, run_id")?;
    let replays = stmt
        .query_map([run_id], |row| link(row, "run_id"))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(ReplayLinks {
        replayed_from,
        replays,
    })
}

/// Removes what a replay wrote when its run couldn't start: its chat (and
/// the copies in it) and its row
pub fn forget(conn: &Connection, run_id: &str, conversation_id: &str) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM messages WHERE conversation_id = ?1",
        [conversation_id],
    )?;
    conn.execute("DELETE FROM conversations WHERE id = ?1", [conversation_id])?;
    conn.execute("DELETE FROM run_replays WHERE run_id = ?1", [run_id])?;
    Ok(())
}

// ---------------------------------------------------------------------------
// The copied record
// ---------------------------------------------------------------------------

/// Where a replay starts: the step, and the record copied up to it
#[derive(Debug, Clone, PartialEq)]
pub struct ReplayStart {
    /// The step run again (0 for the first)
    pub step: u32,
    /// The run's rows before that step, as the new run's, oldest first.
    /// Empty from the first step: the person's message is sent again.
    pub copies: Vec<MessageRow>,
}

/// A copied tool call's ID. The model's call ID is also its result row's
/// ID, so a copy needs its own; letters, digits and `_` only, as every
/// provider takes.
pub fn copied_call_id(call_id: &str, new_run_id: &str) -> String {
    let suffix: String = new_run_id
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(8)
        .collect();
    format!("{call_id}_r{suffix}")
}

/// The record of a run up to the step that `from_message_id` (one of its
/// assistant rows) is, copied for the new run `new_run_id` in
/// `new_conversation_id`.
///
/// Every tool call before the step keeps its recorded result and is marked
/// done, so the run never makes it again. A call that never ran (rejected,
/// expired, interrupted) gets the result the model saw for it then.
/// Approvals and errors are left out: they are the first run's.
/// `approvals` maps the first run's call IDs to their approval status.
pub fn copy_until(
    run_messages: &[MessageRow],
    approvals: &HashMap<String, ApprovalStatus>,
    from_message_id: &str,
    new_run_id: &str,
    new_conversation_id: &str,
) -> Result<ReplayStart, String> {
    let at = run_messages
        .iter()
        .position(|m| m.id == from_message_id && m.role == role::ASSISTANT)
        .ok_or("That step isn't one of this run's")?;
    let before = &run_messages[..at];
    let step = before.iter().filter(|m| m.role == role::ASSISTANT).count() as u32;
    if step == 0 {
        return Ok(ReplayStart {
            step,
            copies: Vec::new(),
        });
    }

    let recorded: HashSet<&str> = before
        .iter()
        .filter(|m| m.role == role::TOOL_CALL)
        .map(|m| m.id.as_str())
        .collect();
    let copy_of = |original: &MessageRow, id: String, metadata: Value| {
        let mut metadata = metadata;
        if let Value::Object(map) = &mut metadata {
            map.insert(COPY_KEY.into(), Value::String(original.id.clone()));
        }
        MessageRow {
            id,
            conversation_id: new_conversation_id.to_string(),
            run_id: Some(new_run_id.to_string()),
            role: original.role.clone(),
            content: original.content.clone(),
            created_at: original.created_at,
            metadata,
        }
    };
    let mut copies = Vec::new();
    for message in before {
        match message.role.as_str() {
            role::USER => {
                let id = uuid::Uuid::new_v4().to_string();
                copies.push(copy_of(message, id, message.metadata.clone()));
            }
            role::ASSISTANT => {
                let mut meta: AssistantMeta =
                    serde_json::from_value(message.metadata.clone()).unwrap_or_default();
                let unanswered: Vec<_> = meta
                    .planned_calls
                    .iter()
                    .filter(|call| !recorded.contains(call.id.as_str()))
                    .cloned()
                    .collect();
                for call in &mut meta.planned_calls {
                    call.id = copied_call_id(&call.id, new_run_id);
                }
                let id = uuid::Uuid::new_v4().to_string();
                let metadata = serde_json::to_value(&meta).unwrap_or(Value::Null);
                copies.push(copy_of(message, id, metadata));
                // What the model was told about each call that never ran
                for call in unanswered {
                    let result = match approvals.get(&call.id) {
                        Some(ApprovalStatus::Rejected) => history::REJECTED_RESULT,
                        Some(ApprovalStatus::Expired) => history::EXPIRED_RESULT,
                        _ => history::NOT_RUN_RESULT,
                    };
                    let meta = ToolCallMeta {
                        tool: call.tool.clone(),
                        args: call.args.clone(),
                        status: ToolCallStatus::Done,
                        result: Some(result.to_string()),
                        is_error: true,
                    };
                    let mut row = copy_of(
                        message,
                        copied_call_id(&call.id, new_run_id),
                        serde_json::to_value(meta).unwrap_or(Value::Null),
                    );
                    row.role = role::TOOL_CALL.to_string();
                    row.content = String::new();
                    copies.push(row);
                }
            }
            role::TOOL_CALL => {
                let mut metadata = message.metadata.clone();
                let meta = serde_json::from_value::<ToolCallMeta>(metadata.clone()).ok();
                if meta.is_some_and(|meta| meta.status != ToolCallStatus::Done) {
                    // Started but never finished in the first run
                    metadata["status"] = serde_json::json!(ToolCallStatus::Done);
                    metadata["result"] = Value::String(history::NOT_RUN_RESULT.to_string());
                    metadata["isError"] = Value::Bool(true);
                }
                let id = copied_call_id(&message.id, new_run_id);
                copies.push(copy_of(message, id, metadata));
            }
            // The first run's approvals and errors stay with it
            _ => {}
        }
    }
    Ok(ReplayStart { step, copies })
}
