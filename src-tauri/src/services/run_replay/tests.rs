use std::collections::HashMap;
use std::time::Duration;

use serde_json::json;

use super::store::{self, COPY_KEY};
use super::*;
use crate::db::{role, AssistantMeta, MessageRow, PlannedCall, ToolCallMeta, UserMeta};
use crate::model::{ApprovalStatus, ToolCallStatus};
use crate::services::events::tests::{bus, RecordingSink};
use crate::services::events::EventBus;
use crate::services::history;
use crate::services::orchestrator::RunDeps;
use crate::services::repo_store::RepoStore;
use crate::services::secrets::Secrets;

const ASK: &str = "check the report";

fn call(id: &str, tool: &str, args: serde_json::Value, requires_approval: bool) -> PlannedCall {
    PlannedCall {
        id: id.into(),
        tool: tool.into(),
        args,
        requires_approval,
    }
}

fn row(id: &str, role: &str, content: &str, at: i64, meta: impl Serialize) -> MessageRow {
    let mut row = MessageRow::new(id, "conv-1", Some("r1"), role, content, meta);
    row.created_at = at;
    row
}

fn tool_result(id: &str, tool: &str, args: serde_json::Value, result: &str, at: i64) -> MessageRow {
    row(
        id,
        role::TOOL_CALL,
        "",
        at,
        ToolCallMeta {
            tool: tool.into(),
            args,
            status: ToolCallStatus::Done,
            result: Some(result.into()),
            is_error: false,
        },
    )
}

/// The first run, as the canned script's two steps record it: a listing
/// that ran on its own and a shell call the person approved, then the
/// answer
fn first_run() -> Vec<MessageRow> {
    let list = json!({ "path": "." });
    let shell = json!({ "cmd": "wc -w report.md" });
    vec![
        row("u1", role::USER, ASK, 1_000, UserMeta::default()),
        row(
            "a0",
            role::ASSISTANT,
            "Let me take a look.",
            1_001,
            AssistantMeta {
                step: 0,
                planned_calls: vec![
                    call("c1", "list_dir", list.clone(), false),
                    call("c2", "shell", shell.clone(), true),
                ],
                reasoning: Some("Look first.".into()),
                tools_unavailable: None,
            },
        ),
        tool_result("c1", "list_dir", list, "[\"notes/\", \"report.md\"]", 1_002),
        row("ap", role::APPROVAL, "", 1_003, json!({ "tool": "shell" })),
        tool_result("c2", "shell", shell, "1284 report.md", 1_004),
        row(
            "a1",
            role::ASSISTANT,
            "The report has 1,284 words.",
            1_005,
            AssistantMeta {
                step: 1,
                planned_calls: Vec::new(),
                reasoning: None,
                tools_unavailable: None,
            },
        ),
    ]
}

// --- The copied record ------------------------------------------------------

#[test]
fn the_copy_is_the_record_up_to_the_step_with_every_call_done() {
    let messages = first_run();
    let start =
        store::copy_until(&messages, &HashMap::new(), "a1", "abcd1234-ef", "chat:new").unwrap();
    assert_eq!(start.step, 1);

    // The person's message, the first step and both its results; the
    // approval stays with the first run
    let originals: Vec<&MessageRow> = messages.iter().filter(|m| m.id != "ap").take(4).collect();
    assert_eq!(start.copies.len(), originals.len());
    for (copy, original) in start.copies.iter().zip(&originals) {
        assert_eq!(copy.role, original.role);
        assert_eq!(copy.content, original.content);
        assert_eq!(copy.created_at, original.created_at);
        assert_eq!(copy.run_id.as_deref(), Some("abcd1234-ef"));
        assert_eq!(copy.conversation_id, "chat:new");
        assert_eq!(copy.metadata[COPY_KEY], original.id.as_str());
        assert_ne!(copy.id, original.id);
    }
    let step: AssistantMeta = serde_json::from_value(start.copies[1].metadata.clone()).unwrap();
    let ids: Vec<&str> = step.planned_calls.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, ["c1_rabcd1234", "c2_rabcd1234"]);
    assert_eq!(step.reasoning.as_deref(), Some("Look first."));
    // Each call's result row carries its new ID and the recorded result
    assert_eq!(start.copies[2].id, "c1_rabcd1234");
    assert_eq!(start.copies[3].id, "c2_rabcd1234");
    let result: ToolCallMeta = serde_json::from_value(start.copies[3].metadata.clone()).unwrap();
    assert_eq!(result.status, ToolCallStatus::Done);
    assert_eq!(result.result.as_deref(), Some("1284 report.md"));
}

#[test]
fn a_call_that_never_ran_keeps_what_the_model_was_told() {
    let mut messages = first_run();
    // The shell call was rejected: no result row
    messages.retain(|m| m.id != "c2");
    let approvals = HashMap::from([("c2".to_string(), ApprovalStatus::Rejected)]);
    let start = store::copy_until(&messages, &approvals, "a1", "r2", "chat:new").unwrap();
    let rejected = start.copies.iter().find(|m| m.id == "c2_rr2").unwrap();
    let meta: ToolCallMeta = serde_json::from_value(rejected.metadata.clone()).unwrap();
    assert_eq!(meta.status, ToolCallStatus::Done, "never asked again");
    assert_eq!(meta.result.as_deref(), Some(history::REJECTED_RESULT));
    assert!(meta.is_error);

    // Without an approval: not run
    let start = store::copy_until(&messages, &HashMap::new(), "a1", "r2", "chat:new").unwrap();
    let skipped = start.copies.iter().find(|m| m.id == "c2_rr2").unwrap();
    assert_eq!(skipped.metadata["result"], history::NOT_RUN_RESULT);
}

#[test]
fn from_the_first_step_nothing_is_copied_and_the_ask_is_sent_again() {
    let start = store::copy_until(&first_run(), &HashMap::new(), "a0", "r2", "chat:new").unwrap();
    assert_eq!(start.step, 0);
    assert!(start.copies.is_empty());
    assert_eq!(message_text(0, ASK, None), ASK);
    assert_eq!(
        message_text(0, ASK, Some("Count only notes.")),
        format!("{ASK}\n\nCount only notes.")
    );
    assert_eq!(message_text(1, ASK, None), GO_ON);
    assert_eq!(message_text(1, ASK, Some("Be brief.")), "Be brief.");
}

#[test]
fn only_a_step_of_the_run_can_be_replayed() {
    let messages = first_run();
    for not_a_step in ["nope", "u1", "c1"] {
        assert!(store::copy_until(&messages, &HashMap::new(), not_a_step, "r2", "c").is_err());
    }
}

// --- Replays end to end -------------------------------------------------

const AGENT_MD: &str =
    "---\nname: Writer\nmiddlewares: []\nmemory_disabled: true\n---\nYou write.\n";

fn orchestrators(bus: EventBus, secrets: Secrets) -> Orchestrators {
    let store = RepoStore::for_tests(bus.db.clone());
    let agent_md = store.layout().agent_md_path("writer");
    std::fs::create_dir_all(agent_md.parent().unwrap()).unwrap();
    std::fs::write(&agent_md, AGENT_MD).unwrap();
    Orchestrators::new(
        RunDeps {
            store,
            bus,
            connectors: None,
            harness: Default::default(),
            secrets,
            runtimes: crate::services::runtimes::AgentRuntimes::failing("Docker is not running"),
        },
        tokio::runtime::Handle::current(),
    )
}

/// Steps from the canned script, without the typing delay
fn canned(o: &Orchestrators) {
    let conn = o.bus().db.conn().unwrap();
    db::set_setting(&conn, db::ENGINE_KEY, &json!("canned")).unwrap();
    let mut script = crate::engine::default_script();
    script["tokenDelayMs"] = json!(0);
    db::set_setting(&conn, crate::engine::CANNED_SCRIPT_KEY, &script).unwrap();
}

/// Writes the finished first run `r1` in the writer's conversation
async fn seed(o: &Orchestrators) {
    o.bus()
        .db
        .call(|conn| {
            let conversation = db::tests::start_run(conn, "writer", "r1");
            conn.execute(
                "UPDATE runs SET status = 'completed', started_at = 1000, ended_at = 1006, input = ?1
                  WHERE id = 'r1'",
                [ASK],
            )?;
            for mut message in first_run() {
                message.conversation_id = conversation.clone();
                db::insert_message(conn, &message)?;
            }
            Ok(())
        })
        .await
        .unwrap();
}

fn count(sink: &RecordingSink, name: &str) -> usize {
    sink.names().iter().filter(|n| **n == name).count()
}

async fn wait_for(sink: &RecordingSink, name: &str, n: usize) {
    for _ in 0..500 {
        if count(sink, name) >= n {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for {n}× {name}: {:?}", sink.names());
}

async fn run_of(o: &Orchestrators, run_id: &str) -> (RunSummary, Vec<MessageRow>) {
    let id = run_id.to_string();
    o.bus()
        .db
        .call(move |c| {
            Ok((
                db::get_run(c, &id)?.unwrap(),
                db::list_run_messages(c, &id)?,
            ))
        })
        .await
        .unwrap()
}

fn replay(from: &str, instruction: Option<&str>, model: Option<&str>) -> ReplayRequest {
    ReplayRequest {
        run_id: "r1".into(),
        from_message_id: from.into(),
        instruction: instruction.map(str::to_string),
        model: model.map(str::to_string),
    }
}

#[tokio::test]
async fn a_replay_uses_the_recorded_results_and_runs_no_earlier_tool_again() {
    let (bus, sink) = bus();
    let o = orchestrators(bus, Secrets::in_memory());
    canned(&o);
    seed(&o).await;

    let run_id = start(&o, replay("a1", None, None)).await.unwrap();
    wait_for(&sink, "agent://turn_done", 1).await;

    let (run, messages) = run_of(&o, &run_id).await;
    assert_eq!(run.status, RunStatus::Completed, "{:?}", run.summary);
    assert_eq!(run.input, ASK);
    assert_ne!(run.conversation_id, db::agent_conversation_id("writer"));
    // The copied record, the person's "go on", then the step run again
    let roles: Vec<&str> = messages.iter().map(|m| m.role.as_str()).collect();
    assert_eq!(
        roles,
        [
            "user",
            "assistant",
            "tool_call",
            "tool_call",
            "user",
            "assistant"
        ]
    );
    let copied: Vec<&str> = messages[..4].iter().map(|m| m.content.as_str()).collect();
    assert_eq!(copied, [ASK, "Let me take a look.", "", ""]);
    assert_eq!(messages[4].content, GO_ON);
    // Nothing ran again, nothing asked again
    for event in [
        "agent://tool_call",
        "agent://tool_result",
        "agent://approval_request",
    ] {
        assert_eq!(count(&sink, event), 0, "{event}");
    }
    // The first run is untouched
    let (first, first_messages) = run_of(&o, "r1").await;
    assert_eq!(first.status, RunStatus::Completed);
    assert_eq!(first_messages, {
        let conversation = first.conversation_id.clone();
        let mut rows = first_run();
        for row in &mut rows {
            row.conversation_id = conversation.clone();
        }
        rows
    });
    o.shutdown_all();
}

#[tokio::test]
async fn the_link_is_recorded_both_ways() {
    let (bus, sink) = bus();
    let o = orchestrators(bus, Secrets::in_memory());
    canned(&o);
    seed(&o).await;

    let run_id = start(&o, replay("a1", Some("Be brief."), None))
        .await
        .unwrap();
    wait_for(&sink, "agent://turn_done", 1).await;

    let db = o.bus().db.clone();
    let from = replay_links(&db, run_id.clone()).await.unwrap();
    let link = from.replayed_from.unwrap();
    assert_eq!(link.run_id, "r1");
    assert_eq!(link.from_step, 1);
    assert_eq!(link.instruction.as_deref(), Some("Be brief."));
    assert_eq!(link.model, None);
    assert!(from.replays.is_empty());

    let first = replay_links(&db, "r1".into()).await.unwrap();
    assert_eq!(first.replayed_from, None);
    assert_eq!(first.replays.len(), 1);
    assert_eq!(first.replays[0].run_id, run_id);
    // The agent.md was written after the first run: today's is used
    assert!(first.replays[0].new_definition);

    // A run after the agent's last change: the same definition
    let later = db::now_ms() + 60_000;
    o.bus()
        .db
        .call(move |c| c.execute("UPDATE runs SET started_at = ?1 WHERE id = 'r1'", [later]))
        .await
        .unwrap();
    let again = start(&o, replay("a1", None, None)).await.unwrap();
    wait_for(&sink, "agent://turn_done", 2).await;
    let links = replay_links(&db, again).await.unwrap();
    assert!(!links.replayed_from.unwrap().new_definition);
    assert_eq!(
        replay_links(&db, "r1".into()).await.unwrap().replays.len(),
        2
    );
    o.shutdown_all();
}

#[tokio::test]
async fn a_tool_after_the_step_still_asks_for_approval() {
    let (bus, sink) = bus();
    let o = orchestrators(bus, Secrets::in_memory());
    canned(&o);
    seed(&o).await;

    // From the first step: the shell call needs the person's yes again
    let run_id = start(&o, replay("a0", None, None)).await.unwrap();
    wait_for(&sink, "agent://approval_request", 1).await;

    let (run, messages) = run_of(&o, &run_id).await;
    assert_eq!(run.status, RunStatus::AwaitingApproval);
    assert_eq!(messages[0].role, role::USER);
    assert_eq!(messages[0].content, ASK, "the ask, sent again");
    // The listing ran live; the shell call waits
    assert_eq!(count(&sink, "agent://tool_result"), 1);
    let pending = o
        .bus()
        .db
        .call(|c| db::pending_approvals(c, Some("writer")))
        .await
        .unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].tool, "shell");
    o.shutdown_all();
}

#[tokio::test]
async fn a_changed_instruction_and_another_model_are_used() {
    const ANSWER: &str = concat!(
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Two notes.\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":30,\"completion_tokens\":4}}\n\n",
        "data: [DONE]\n\n",
    );
    let (_mock, requests) = crate::services::chat::tests::mock_deepseek(vec![ANSWER]).await;
    let (bus, sink) = bus();
    let secrets = Secrets::in_memory();
    secrets.set("nandi.llm.deepseek", "sk-test").unwrap();
    let o = orchestrators(bus, secrets);
    seed(&o).await;

    let run_id = start(
        &o,
        replay(
            "a1",
            Some("Count only the notes."),
            Some("deepseek:deepseek-pro"),
        ),
    )
    .await
    .unwrap();
    wait_for(&sink, "agent://turn_done", 1).await;

    let (run, _) = run_of(&o, &run_id).await;
    // With no Docker the agent answers without its tools, which ends Failed
    assert!(
        matches!(run.status, RunStatus::Completed | RunStatus::Failed),
        "{:?}",
        run.summary
    );
    assert_eq!(run.model.as_deref(), Some("deepseek:deepseek-pro"));

    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 1, "one live step");
    assert_eq!(requests[0]["model"], "deepseek-pro");
    let messages = requests[0]["messages"].as_array().unwrap();
    // The recorded results went to the model as they were
    let tools: Vec<&str> = messages
        .iter()
        .filter(|m| m["role"] == "tool")
        .map(|m| m["content"].as_str().unwrap())
        .collect();
    assert_eq!(tools, ["[\"notes/\", \"report.md\"]", "1284 report.md"]);
    let last = messages.last().unwrap();
    assert_eq!(last["role"], "user");
    assert_eq!(last["content"], "Count only the notes.");
    o.shutdown_all();
}

#[tokio::test]
async fn unfinished_runs_unknown_steps_and_bad_models_are_refused() {
    let (bus, _sink) = bus();
    let o = orchestrators(bus, Secrets::in_memory());
    canned(&o);
    seed(&o).await;

    assert!(start(&o, replay("nope", None, None)).await.is_err());
    assert!(start(&o, replay("a1", None, Some("no-provider")))
        .await
        .is_err());
    let mut missing = replay("a1", None, None);
    missing.run_id = "r9".into();
    assert!(start(&o, missing).await.unwrap_err().contains("not found"));

    o.bus()
        .db
        .call(|c| c.execute("UPDATE runs SET status = 'running' WHERE id = 'r1'", []))
        .await
        .unwrap();
    assert!(start(&o, replay("a1", None, None))
        .await
        .unwrap_err()
        .contains("finished"));
    // Nothing was left behind
    let left: i64 = o
        .bus()
        .db
        .call(|c| c.query_row("SELECT COUNT(*) FROM run_replays", [], |r| r.get(0)))
        .await
        .unwrap();
    assert_eq!(left, 0);
    o.shutdown_all();
}
