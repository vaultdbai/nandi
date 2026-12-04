//! Child chats on one instance, with no relay: fan-out, delegating to
//! yourself, the depth limit, a restart mid-wait, stopping either side,
//! and a child's approval leaving the parent's agent free.

use serde_json::{json, Value};

use super::children;
use super::history;
use super::tests::{eventually, save_agent, wait_until};
use super::*;
use crate::db;
use crate::engine::CANNED_SCRIPT_KEY;
use crate::model::{RunStatus, RunSummary};
use crate::services::chat;
use crate::services::orchestrator::OrchestratorCommand;

/// An agent that delegates without approval or a run plan
const LEAD: &str = "delegation_outbound: true\nrequires_approval: [shell]\nmiddlewares: []\n";

fn provider(capability: &str) -> String {
    format!("serves: [{{name: {capability}}}]\naccepts_delegation: true\nmiddlewares: []\n")
}

/// Each agent in `agents` replays its own steps; the rest echo
async fn scripts(state: &AppState, agents: Value) {
    state
        .db()
        .call(move |conn| {
            db::set_setting(conn, db::ENGINE_KEY, &json!("canned"))?;
            db::set_setting(
                conn,
                CANNED_SCRIPT_KEY,
                &json!({
                    "agent": [{ "text": "[{{input}}]" }],
                    "studio": [],
                    "agents": agents,
                    "tokenDelayMs": 0
                }),
            )
        })
        .await
        .unwrap();
}

fn delegate(capability: &str, text: &str, target: Option<&str>) -> Value {
    let mut args = json!({ "capability": capability, "input": { "text": text } });
    if let Some(target) = target {
        args["target"] = json!(target);
    }
    json!({ "tool": "delegate_to_agent", "args": args, "result": "unused" })
}

/// A step that delegates, then the final answer
fn delegating(calls: Vec<Value>) -> Value {
    json!([{ "text": "Asking.", "toolCalls": calls }, { "text": "All done." }])
}

/// A step that waits on the person's approval of a shell call
fn needs_approval() -> Value {
    json!([
        { "text": "Checking.", "toolCalls": [{
            "tool": "shell", "args": { "cmd": "ls" }, "result": "ok", "requiresApproval": true
        }] },
        { "text": "[{{input}}]" }
    ])
}

async fn run(state: &AppState, id: &str) -> RunSummary {
    let id = id.to_string();
    state
        .db()
        .call(move |conn| db::get_run(conn, &id))
        .await
        .unwrap()
        .unwrap()
}

async fn until_status(state: &AppState, id: &str, status: RunStatus) {
    wait_until(&format!("run {id} {status:?}"), || async {
        run(state, id).await.status == status
    })
    .await;
}

/// The newest run in child chat `conversation_id`, once it has one
async fn child_run(state: &AppState, conversation_id: &str) -> RunSummary {
    eventually(&format!("a run in {conversation_id}"), || async {
        let id = conversation_id.to_string();
        state
            .db()
            .call(move |conn| db::newest_conversation_run(conn, &id))
            .await
            .unwrap()
    })
    .await
}

/// The child chats of `parent`, oldest first
async fn child_chats(state: &AppState, parent: &str) -> Vec<String> {
    let parent = parent.to_string();
    state
        .db()
        .call(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT id FROM conversations WHERE parent_id = ?1 ORDER BY created_at, rowid",
            )?;
            let rows = stmt.query_map([parent], |row| row.get(0))?;
            rows.collect()
        })
        .await
        .unwrap()
}

/// What run `run_id`'s `delegate_to_agent` calls returned, in order
async fn delegate_results(state: &AppState, run_id: &str) -> Vec<(String, bool)> {
    let id = run_id.to_string();
    let messages = state
        .db()
        .call(move |conn| db::list_run_messages(conn, &id))
        .await
        .unwrap();
    messages
        .iter()
        .filter(|m| m.role == db::role::TOOL_CALL && m.metadata["tool"] == "delegate_to_agent")
        .map(|m| {
            (
                m.metadata["result"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                m.metadata["isError"].as_bool().unwrap_or(false),
            )
        })
        .collect()
}

/// `lead` starts a chat; its run, once it waits on its children
async fn lead_waits(state: &AppState, text: &str) -> String {
    let sent = chat::send_message(state, "lead".into(), text.into(), vec![], None)
        .await
        .unwrap();
    until_status(state, &sent.run_id, RunStatus::AwaitingChildren).await;
    sent.run_id
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_step_fans_out_to_two_agents_and_goes_on_with_both_answers() {
    let state = AppState::for_tests(vec![]);
    scripts(
        &state,
        json!({ "lead": delegating(vec![
            delegate("summarize", "the paper", None),
            delegate("translate", "the abstract", None),
        ]) }),
    )
    .await;
    save_agent(&state, "lead", LEAD);
    save_agent(&state, "papers", &provider("summarize"));
    save_agent(&state, "linguist", &provider("translate"));

    let sent = chat::send_message(&state, "lead".into(), "Go".into(), vec![], None)
        .await
        .unwrap();
    until_status(&state, &sent.run_id, RunStatus::Completed).await;

    // Each call was its own child chat, nested under the lead's chat
    let chats = child_chats(&state, &db::agent_conversation_id("lead")).await;
    assert_eq!(chats.len(), 2, "{chats:?}");
    let agents: Vec<String> = {
        let mut agents = Vec::new();
        for chat in &chats {
            agents.push(child_run(&state, chat).await.agent_id);
        }
        agents
    };
    assert_eq!(agents, ["papers", "linguist"]);
    // The lead got only each child's answer, as that call's result
    let results = delegate_results(&state, &sent.run_id).await;
    assert_eq!(results.len(), 2);
    assert!(
        results[0].0.contains("the paper") && !results[0].1,
        "{results:?}"
    );
    assert!(
        results[1].0.contains("the abstract") && !results[1].1,
        "{results:?}"
    );
    assert!(
        results[0].0.contains(&chats[0]),
        "the result names its chat"
    );
    let rows = history::list(state.db(), 10).await.unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.status == TaskStatus::Completed));
    // Listed under their parent, done
    let listed = state.db().call(|conn| db::list_chats(conn)).await.unwrap();
    let child = listed.iter().find(|c| c.id == chats[0]).unwrap();
    assert_eq!(child.parent_id, Some(db::agent_conversation_id("lead")));
    assert_eq!(child.title, "summarize: the paper");
    state.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_delegates_to_itself_without_a_deadlock_and_three_levels_at_most() {
    let state = AppState::for_tests(vec![]);
    // Every level asks itself again, until the depth limit says no
    scripts(
        &state,
        json!({ "solo": [
            { "text": "Splitting it.", "toolCalls": [delegate("think", "a part", Some("solo"))] },
            { "text": "[{{input}}]" }
        ] }),
    )
    .await;
    save_agent(&state, "solo", LEAD);

    let sent = chat::send_message(&state, "solo".into(), "Plan".into(), vec![], None)
        .await
        .unwrap();
    until_status(&state, &sent.run_id, RunStatus::Completed).await;

    let top = db::agent_conversation_id("solo");
    let first = child_chats(&state, &top).await;
    let second = child_chats(&state, &first[0]).await;
    let third = child_chats(&state, &second[0]).await;
    assert_eq!((first.len(), second.len(), third.len()), (1, 1, 1));
    assert!(child_chats(&state, &third[0]).await.is_empty());
    // The deepest one was told no, and answered itself
    let deepest = child_run(&state, &third[0]).await;
    assert_eq!(deepest.status, RunStatus::Completed);
    let refused = delegate_results(&state, &deepest.id).await;
    assert!(
        refused[0].1 && refused[0].0.contains("three levels deep"),
        "{refused:?}"
    );
    // Every level went on with its child's answer
    let results = delegate_results(&state, &sent.run_id).await;
    assert!(!results[0].1, "{results:?}");
    state.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restart_mid_wait_ends_the_child_and_resumes_the_parent() {
    let state = AppState::for_tests(vec![]);
    scripts(
        &state,
        json!({
            "lead": delegating(vec![delegate("summarize", "the paper", None)]),
            "papers": needs_approval(),
        }),
    )
    .await;
    save_agent(&state, "lead", LEAD);
    save_agent(&state, "papers", &provider("summarize"));
    let lead = lead_waits(&state, "Go").await;
    let chat = child_chats(&state, &db::agent_conversation_id("lead"))
        .await
        .remove(0);
    let child = child_run(&state, &chat).await;
    until_status(&state, &child.id, RunStatus::AwaitingApproval).await;

    // As after a restart: the child's run failed while nobody watched
    let id = child.id.clone();
    state
        .db()
        .call(move |conn| {
            conn.execute(
                "UPDATE runs SET status = 'failed', summary = 'Interrupted', ended_at = 1
                  WHERE id = ?1",
                [id],
            )
        })
        .await
        .unwrap();
    let delegator = state.a2a_delegator().unwrap().clone();
    children::reconcile(&delegator, true).await;

    until_status(&state, &lead, RunStatus::Completed).await;
    let results = delegate_results(&state, &lead).await;
    assert!(
        results[0].1 && results[0].0.contains("Interrupted"),
        "{results:?}"
    );
    state.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stopping_the_parent_stops_its_children() {
    let state = AppState::for_tests(vec![]);
    scripts(
        &state,
        json!({
            "lead": delegating(vec![delegate("summarize", "the paper", None)]),
            "papers": needs_approval(),
        }),
    )
    .await;
    save_agent(&state, "lead", LEAD);
    save_agent(&state, "papers", &provider("summarize"));
    let lead = lead_waits(&state, "Go").await;
    let chat = child_chats(&state, &db::agent_conversation_id("lead"))
        .await
        .remove(0);
    let child = child_run(&state, &chat).await;
    until_status(&state, &child.id, RunStatus::AwaitingApproval).await;

    state
        .orchestrators()
        .send(
            "lead",
            OrchestratorCommand::Cancel {
                run_id: lead.clone(),
            },
        )
        .await
        .unwrap();
    until_status(&state, &lead, RunStatus::Cancelled).await;
    until_status(&state, &child.id, RunStatus::Cancelled).await;
    wait_until("the child's delegation to end as cancelled", || async {
        let rows = history::list(state.db(), 10).await.unwrap();
        rows[0].status == TaskStatus::Cancelled
    })
    .await;
    state.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stopping_a_child_answers_the_parents_call_as_cancelled() {
    let state = AppState::for_tests(vec![]);
    scripts(
        &state,
        json!({
            "lead": delegating(vec![delegate("summarize", "the paper", None)]),
            "papers": needs_approval(),
        }),
    )
    .await;
    save_agent(&state, "lead", LEAD);
    save_agent(&state, "papers", &provider("summarize"));
    let lead = lead_waits(&state, "Go").await;
    let chat = child_chats(&state, &db::agent_conversation_id("lead"))
        .await
        .remove(0);
    let child = child_run(&state, &chat).await;
    until_status(&state, &child.id, RunStatus::AwaitingApproval).await;

    state
        .orchestrators()
        .send("papers", OrchestratorCommand::Cancel { run_id: child.id })
        .await
        .unwrap();
    until_status(&state, &lead, RunStatus::Completed).await;
    let results = delegate_results(&state, &lead).await;
    assert!(
        results[0].1 && results[0].0.contains("cancelled"),
        "{results:?}"
    );
    state.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_childs_approval_is_its_own_and_leaves_the_parents_agent_free() {
    let state = AppState::for_tests(vec![]);
    scripts(
        &state,
        json!({
            "lead": delegating(vec![delegate("summarize", "the paper", None)]),
            "papers": needs_approval(),
        }),
    )
    .await;
    save_agent(&state, "lead", LEAD);
    save_agent(&state, "papers", &provider("summarize"));
    let first = lead_waits(&state, "Go").await;
    let chat = child_chats(&state, &db::agent_conversation_id("lead"))
        .await
        .remove(0);
    let child = child_run(&state, &chat).await;
    until_status(&state, &child.id, RunStatus::AwaitingApproval).await;

    // The approval waits in the child's chat, for the child's agent
    let pending = state
        .db()
        .call(|conn| db::pending_approvals(conn, None))
        .await
        .unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(
        (pending[0].agent_id.as_str(), pending[0].run_id.as_str()),
        ("papers", child.id.as_str())
    );

    // The lead takes another chat meanwhile: it isn't held by the wait
    let other = chat::create_chat(&state, "lead".into()).await.unwrap();
    let sent = chat::send_chat_message(&state, other.id, "Again".into(), vec![], None)
        .await
        .unwrap();
    until_status(&state, &sent.run_id, RunStatus::AwaitingChildren).await;
    assert_eq!(
        run(&state, &first).await.status,
        RunStatus::AwaitingChildren
    );
    // A child chat is watch-only: nobody types into it
    assert!(
        chat::send_chat_message(&state, chat, "hi".into(), vec![], None)
            .await
            .is_err()
    );
    state.shutdown();
}
