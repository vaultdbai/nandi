//! Run a finished run again from one of its steps ("Run again from here"
//! on Run detail), to see what a changed instruction or another model does
//! from there.
//!
//! - **The record:** a new run in a new chat with the same agent. It starts
//!   with a copy of the first run's record up to the step
//!   ([`store::copy_until`]): the person's message, the steps before and
//!   their tool calls with the results recorded then. Those calls are done:
//!   the run never makes them again.
//! - **Then live:** the step and everything after it run as any run does,
//!   through the same approvals, sandbox and allowed sites. A call that
//!   writes or sends after the step asks again; nothing is repeated
//!   silently.
//! - **What can change:** an instruction, added as the person's message
//!   after the copy, and the model for every step of the new run
//!   ([`model_for`], read by the run's model call).
//! - **The definition:** the agent as it is today. If its agent.md changed
//!   after the first run, the link says so (`new_definition`).
//! - **The link:** `run_replays` (migration 019), written before the run
//!   starts. Run detail shows it both ways: "Replayed from …" and
//!   "Replays: …" ([`replay_links`]).
//!
//! Not replayed: Ask's chats, runs on a harness (Claude Code, Codex), runs
//! that compaction continued, and runs that haven't finished.

pub mod store;

#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};
use specta::Type;

use self::store::{Replay, ReplayLinks};
use crate::db::{self, Db};
use crate::model::{RunStatus, RunSummary, STUDIO_AGENT_ID};
use crate::services::events::truncate;
use crate::services::orchestrator::{OrchestratorCommand, Orchestrators, RunSource, TurnRequest};
use crate::services::AppState;

/// The longest changed instruction, as for any message
const MAX_INSTRUCTION_CHARS: usize = 100_000;
/// The new chat's title: the first run's ask, this long at most
const MAX_TITLE_CHARS: usize = 60;
/// What the person's message says when they changed nothing
pub const GO_ON: &str = "Go on from here.";

/// "Run again from here": the run, the step (one of its assistant
/// messages), and what to change
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ReplayRequest {
    pub run_id: String,
    /// The assistant message of the step to run again
    pub from_message_id: String,
    /// Added as the person's message after the copied record
    #[serde(default)]
    pub instruction: Option<String>,
    /// `provider:model`, for every step of the new run; the agent's own
    /// when empty
    #[serde(default)]
    pub model: Option<String>,
}

/// Starts the replay; returns the new run's ID
pub async fn replay_run(state: &AppState, request: ReplayRequest) -> Result<String, String> {
    start(state.orchestrators(), request).await
}

/// The run `run_id` replays, and the runs that replay it
pub async fn replay_links(db: &Db, run_id: String) -> Result<ReplayLinks, String> {
    db.call(move |conn| store::links(conn, &run_id)).await
}

/// The model chosen for `run_id`, when it is a replay with one. A run's
/// model call reads it each step.
pub async fn model_for(db: &Db, run_id: &str) -> Option<String> {
    let id = run_id.to_string();
    db.call(move |conn| store::model_for(conn, &id))
        .await
        .unwrap_or_else(|e| {
            log::warn!("Replay model of run {run_id} not read: {e}");
            None
        })
}

fn non_empty(text: Option<String>) -> Option<String> {
    text.map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}

/// Why `run` can't be run again from a step, if it can't
fn refusal(run: &RunSummary) -> Option<&'static str> {
    if run.agent_id == STUDIO_AGENT_ID {
        return Some("Ask's chats can't be run again from a step yet");
    }
    if !matches!(
        run.status,
        RunStatus::Completed | RunStatus::Failed | RunStatus::Cancelled
    ) {
        return Some("Only a finished run can be run again from a step");
    }
    if run.parent_run_id.is_some() {
        return Some("This run continues a compacted one, so it can't be run again from a step");
    }
    None
}

/// The person's message that follows the copy: from the first step, the
/// first run's ask again (with the instruction after it); later, the
/// instruction or [`GO_ON`]
fn message_text(step: u32, input: &str, instruction: Option<&str>) -> String {
    match (step, instruction) {
        (0, Some(instruction)) => format!("{input}\n\n{instruction}"),
        (0, None) => input.to_string(),
        (_, Some(instruction)) => instruction.to_string(),
        (_, None) => GO_ON.to_string(),
    }
}

pub(crate) async fn start(
    orchestrators: &Orchestrators,
    request: ReplayRequest,
) -> Result<String, String> {
    let instruction = non_empty(request.instruction);
    if instruction
        .as_ref()
        .is_some_and(|i| i.chars().count() > MAX_INSTRUCTION_CHARS)
    {
        return Err(format!(
            "The instruction is longer than {MAX_INSTRUCTION_CHARS} characters"
        ));
    }
    let model = non_empty(request.model);
    if let Some(model) = &model {
        crate::llm::parse_model(model)?;
    }

    let db = orchestrators.bus().db.clone();
    let id = request.run_id.clone();
    let run = db
        .call(move |conn| db::get_run(conn, &id))
        .await?
        .ok_or("That run was not found")?;
    if let Some(reason) = refusal(&run) {
        return Err(reason.to_string());
    }
    let store = orchestrators.store();
    let agent = store
        .agent(&run.agent_id)
        .map_err(|_| "This run's agent no longer exists".to_string())?;
    if !agent.runtime().is_native() {
        return Err(format!(
            "{} runs on {}: only agents on Nandi's own engine can be run again from a step",
            agent.name(),
            agent.runtime().as_str()
        ));
    }
    crate::services::marketplace::consent::check(store, &run.agent_id)?;
    let updated_ms = agent
        .updated_at()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as f64)
        .unwrap_or_default();
    let new_definition = updated_ms > run.started_at;

    let new_run_id = uuid::Uuid::new_v4().to_string();
    let conversation_id = db::chat_conversation_id(&uuid::Uuid::new_v4().to_string());
    let title = format!(
        "↻ {}",
        truncate(
            run.input.lines().next().unwrap_or_default(),
            MAX_TITLE_CHARS
        )
    );
    let (replayed, agent_id, from) = (
        run.id.clone(),
        run.agent_id.clone(),
        request.from_message_id,
    );
    let (run_id, conversation, chosen, added) = (
        new_run_id.clone(),
        conversation_id.clone(),
        model.clone(),
        instruction.clone(),
    );
    let step = db
        .call(move |conn| {
            let messages = db::list_run_messages(conn, &replayed)?;
            let run = db::get_run(conn, &replayed)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
            let approvals = db::approvals_by_call(conn, &run.conversation_id)?;
            let start =
                match store::copy_until(&messages, &approvals, &from, &run_id, &conversation) {
                    Ok(start) => start,
                    Err(reason) => return Ok(Err(reason)),
                };
            let tx = conn.transaction()?;
            db::insert_chat_conversation(&tx, &agent_id, &conversation)?;
            db::set_title_if_untitled(&tx, &conversation, &title)?;
            for copy in &start.copies {
                db::insert_message(&tx, copy)?;
            }
            store::record(
                &tx,
                &Replay {
                    run_id: run_id.clone(),
                    replay_of: replayed.clone(),
                    from_step: start.step,
                    model: chosen,
                    instruction: added,
                    new_definition,
                },
            )?;
            tx.commit()?;
            Ok(Ok(start.step))
        })
        .await??;

    let request = TurnRequest {
        run_id: new_run_id.clone(),
        conversation_id: conversation_id.clone(),
        message_id: uuid::Uuid::new_v4().to_string(),
        text: message_text(step, &run.input, instruction.as_deref()),
        input: run.input.clone(),
        attachments: Vec::new(),
        source: RunSource::user(),
    };
    let sent = orchestrators
        .request(&run.agent_id, |reply| OrchestratorCommand::SendMessage {
            request: Box::new(request),
            reply,
        })
        .await;
    if let Err(e) = sent {
        let (id, conversation) = (new_run_id.clone(), conversation_id.clone());
        if let Err(forget) = db
            .call(move |conn| store::forget(conn, &id, &conversation))
            .await
        {
            log::warn!("Replay {new_run_id} not cleaned up: {forget}");
        }
        return Err(e);
    }
    log::info!(
        "Run {} of '{}' runs again from step {step} as run {new_run_id}{}",
        run.id,
        run.agent_id,
        model.map(|m| format!(" on {m}")).unwrap_or_default()
    );
    Ok(new_run_id)
}
