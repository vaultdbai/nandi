//! Child chats on one instance, with no relay: fan-out, delegating to
//! yourself, the depth limit, a restart mid-wait, stopping either side,
//! and a child's approval leaving the parent's agent free.

use serde_json::{json, Value};

use super::child_control;
use super::children::{self, ChatChoice};
use super::history;
use super::tests::{eventually, save_agent, wait_until};
use super::*;
use crate::db;
use crate::engine::CANNED_SCRIPT_KEY;
use crate::model::{RunStatus, RunSummary};
use crate::services::builtin_agents::DEFAULT_AGENT;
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

/// The budget's tree cap: a parent and its child chats count together
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_tree_cap_counts_the_child_chats() {
    use crate::services::orchestrator::budget::{self, TokenBudgetMiddleware};
    use crate::services::orchestrator::middleware::{
        MiddlewareDecision, TurnContext, TurnMiddleware,
    };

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
    let (lead_id, child_id) = (lead.clone(), child.id.clone());
    let (lead_usage, child_usage) = state
        .db()
        .call(move |conn| {
            db::add_run_usage(conn, &lead_id, "deepseek:x", 60, 40, None)?;
            db::add_run_usage(conn, &child_id, "deepseek:x", 500, 100, Some(0.5))?;
            Ok((
                budget::usage(conn, &lead_id)?,
                budget::usage(conn, &child_id)?,
            ))
        })
        .await
        .unwrap();
    // Each run counts itself; the tree counts both, from either end
    assert_eq!((lead_usage.run_used, lead_usage.tree_used), (100, 700));
    assert_eq!((child_usage.run_used, child_usage.tree_used), (600, 700));
    assert_eq!(child_usage.tree_cost, Some(0.5));

    // Under its own cap, over the tree's: the child waits on the tree
    let caps = TokenBudgetMiddleware {
        run_tokens: 1_000,
        tree_tokens: 650,
    };
    let mut turn = TurnContext {
        budget: child_usage,
        ..TurnContext::default()
    };
    let decision = caps.pre_turn(&mut turn).await.unwrap();
    let MiddlewareDecision::PauseForApproval(reason) = decision else {
        panic!("expected a wait, got {decision:?}");
    };
    assert!(
        reason.contains("its child chats used 700 tokens of 650"),
        "{reason}"
    );
    assert_eq!(caps.pause_details(&turn)["scope"], "tree");
    state.shutdown();
}

/// What a trigger or a check read is untrusted: handing work on from
/// such a run asks first, even for an agent whose agent.md lets it
/// delegate without asking, and no child starts before the yes
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_delegate_call_from_a_trigger_run_waits_for_approval_and_starts_no_child() {
    use crate::model::SourceType;
    use crate::services::orchestrator::{RunSource, PRIORITY_SCHEDULED};

    let state = AppState::for_tests(vec![]);
    scripts(
        &state,
        json!({ "lead": delegating(vec![delegate("summarize", "the paper", None)]) }),
    )
    .await;
    save_agent(&state, "lead", LEAD);
    save_agent(&state, "papers", &provider("summarize"));

    for source_type in [SourceType::Cron, SourceType::Email] {
        let conversation = state
            .db()
            .call(|conn| db::ensure_agent_conversation(conn, "lead"))
            .await
            .unwrap();
        let sent = chat::submit(
            state.orchestrators(),
            "lead",
            conversation.clone(),
            format!("Mail check ({source_type:?})"),
            vec![],
            None,
            RunSource {
                source_type,
                source_id: Some("mail-check".into()),
                source_label: Some("Mail check".into()),
                priority: PRIORITY_SCHEDULED,
            },
        )
        .await
        .unwrap();
        until_status(&state, &sent.run_id, RunStatus::AwaitingApproval).await;

        let pending = state
            .db()
            .call(|conn| db::pending_approvals(conn, None))
            .await
            .unwrap();
        assert_eq!(pending.len(), 1, "{source_type:?}");
        assert_eq!(pending[0].tool, "delegate_to_agent");
        assert!(child_chats(&state, &conversation).await.is_empty());
        assert!(history::list(state.db(), 10).await.unwrap().is_empty());

        state
            .orchestrators()
            .send(
                "lead",
                OrchestratorCommand::Cancel {
                    run_id: sent.run_id.clone(),
                },
            )
            .await
            .unwrap();
        until_status(&state, &sent.run_id, RunStatus::Cancelled).await;
    }
    state.shutdown();
}

/// "Hand to <agent>" on a to-do: the person's click is the approval. The
/// agent works in a child chat of the to-do's Ask chat, and the to-do
/// follows that run
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn handing_a_todo_to_an_agent_starts_a_child_chat_linked_to_it() {
    use crate::services::domain::todo::{NewTodo, TodoKind, TodoRefs, TodoSource};
    use crate::services::gateway::todos;
    use crate::services::inbox::item::InboxItemRef;

    let state = AppState::for_tests(vec![]);
    scripts(&state, json!({})).await;
    save_agent(&state, "writer", &provider("write"));
    let todo = NewTodo::new(
        "Reply to Lena about the Q3 evidence",
        TodoKind::Do,
        None,
        TodoSource::Email,
        TodoRefs {
            source: Some("m1#1"),
            related: None,
        },
        db::now_ms(),
        &chrono::Utc,
    )
    .unwrap();
    let added = todos::add(&state, todo, todos::Actor::User).await.unwrap();
    let id = added.todo.task_id.clone();

    let handed = todos::hand_off(&state, id.clone(), "writer".into())
        .await
        .unwrap();
    assert_eq!(handed.conversation_id, todos::child_chat_id(&id));
    assert_eq!(handed.conversation_id, format!("child:{id}"));
    let thread = InboxItemRef::Assignment {
        task_id: id.clone(),
    }
    .conversation_id();
    assert_eq!(
        child_chats(&state, &thread).await,
        std::slice::from_ref(&handed.conversation_id)
    );
    let child = child_run(&state, &handed.conversation_id).await;
    assert_eq!(child.agent_id, "writer");
    assert_eq!(
        handed.todo.run_id.as_deref(),
        Some(child.id.as_str()),
        "the to-do follows the child's run"
    );
    assert_eq!(handed.todo.assigned_agent.as_deref(), Some("writer"));
    // Watch-only, like every child chat
    assert!(
        chat::send_chat_message(&state, handed.conversation_id, "hi".into(), vec![], None)
            .await
            .is_err()
    );
    state.shutdown();
}

const NANDI: &str = "delegation_outbound: true\naccepts_delegation: true\nrequires_approval: [delegate_to_agent, write_file]\nmiddlewares: []\n";

/// An email-started run of Nandi's that ran `steps`, once it ended
async fn email_run(state: &AppState, text: &str) -> RunSummary {
    use crate::model::SourceType;
    use crate::services::orchestrator::{RunSource, PRIORITY_SCHEDULED};
    let conversation = state
        .db()
        .call(|conn| db::ensure_agent_conversation(conn, DEFAULT_AGENT))
        .await
        .unwrap();
    let sent = chat::submit(
        state.orchestrators(),
        DEFAULT_AGENT,
        conversation,
        text.to_string(),
        vec![],
        None,
        RunSource {
            source_type: SourceType::Email,
            source_id: Some("email".into()),
            source_label: Some("New mail".into()),
            priority: PRIORITY_SCHEDULED,
        },
    )
    .await
    .unwrap();
    until_status(state, &sent.run_id, RunStatus::Completed).await;
    run(state, &sent.run_id).await
}

/// No automation: what mail asks for becomes the person's to-do, and
/// nothing is handed on
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mail_with_no_automation_becomes_a_todo_and_no_child() {
    use crate::services::gateway::todos;
    let state = AppState::for_tests(vec![]);
    scripts(
        &state,
        json!({ DEFAULT_AGENT: [
            { "text": "Noting it.", "toolCalls": [{ "tool": "todo_add", "result": "unused", "args": {
                "text": "Pay the Acme invoice", "kind": "do", "source": "email", "source_ref": "m1#1"
            } }] },
            { "text": "One to-do." }
        ] }),
    )
    .await;
    save_agent(&state, DEFAULT_AGENT, NANDI);
    save_agent(&state, "bookkeeper", &provider("pay"));

    email_run(&state, "New mail: Acme invoice 42").await;
    let listed = todos::list(&state).await.unwrap();
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0].request, "Pay the Acme invoice");
    assert!(
        child_chats(&state, &db::agent_conversation_id(DEFAULT_AGENT))
            .await
            .is_empty()
    );
    assert!(history::list(state.db(), 10).await.unwrap().is_empty());
    state.shutdown();
}

/// A rule the person set: Nandi hands matching mail on without asking,
/// and the child is told which rule and which email
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mail_matching_an_automation_is_handed_on_without_asking() {
    let state = AppState::for_tests(vec![]);
    save_agent(&state, DEFAULT_AGENT, NANDI);
    save_agent(&state, "bookkeeper", &provider("pay"));
    let rule = automations::add(
        &state,
        "Supplier invoices to pay".into(),
        "bookkeeper".into(),
    )
    .await
    .unwrap();
    let call = json!({ "tool": "delegate_to_agent", "result": "unused", "args": {
        "capability": "pay", "target": "bookkeeper", "automation": rule.id,
        "source": "Acme billing, 2026-12-03, 'Invoice 42'",
        "input": { "text": "Pay Acme invoice 42 by Friday" }
    } });
    scripts(&state, json!({ DEFAULT_AGENT: delegating(vec![call]) })).await;

    let parent = email_run(&state, "New mail: Acme invoice 42").await;
    let pending = state
        .db()
        .call(|conn| db::pending_approvals(conn, None))
        .await
        .unwrap();
    assert!(pending.is_empty(), "no approval: {pending:?}");
    let chats = child_chats(&state, &db::agent_conversation_id(DEFAULT_AGENT)).await;
    assert_eq!(chats.len(), 1);
    let child = child_run(&state, &chats[0]).await;
    assert_eq!(child.agent_id, "bookkeeper");
    // The child is told the rule and the email; the call keeps the rule
    assert!(
        child.input.contains(&format!("[{}]", rule.id)) && child.input.contains("Invoice 42"),
        "{}",
        child.input
    );
    let results = delegate_results(&state, &parent.id).await;
    assert!(!results[0].1, "{results:?}");
    state.shutdown();
}

/// Only the person's command adds a rule: no tool a model can call does
#[test]
fn no_tool_a_model_calls_writes_an_automation() {
    let mut names: Vec<String> = crate::services::tools::builtin::builtin_tools()
        .into_iter()
        .map(|t| t.name)
        .collect();
    names.extend(
        crate::services::requests::tool::offered(DEFAULT_AGENT)
            .into_iter()
            .map(|t| t.name),
    );
    names.push(tool::spec().name);
    names.push(tool::ask_requester_spec().name);
    assert!(
        names.iter().all(|name| !name.contains("automation")),
        "{names:?}"
    );
    // The delegate tool only names a rule; it can't make one
    let schema = tool::spec().input_schema.to_string();
    assert!(schema.contains("automation"));
}

// --- Steer and stop (L) ---------------------------------------------------

/// The lead waits on one child chat, which waits on an approval
async fn lead_with_a_waiting_child(state: &AppState) -> (String, String, RunSummary) {
    scripts(
        state,
        json!({
            "lead": delegating(vec![delegate("summarize", "the paper", None)]),
            "papers": needs_approval(),
        }),
    )
    .await;
    save_agent(state, "lead", LEAD);
    save_agent(state, "papers", &provider("summarize"));
    let lead = lead_waits(state, "Go").await;
    let chat = child_chats(state, &db::agent_conversation_id("lead"))
        .await
        .remove(0);
    let child = child_run(state, &chat).await;
    until_status(state, &child.id, RunStatus::AwaitingApproval).await;
    (lead, chat, child)
}

/// The kinds of `run_id`'s run events
async fn event_kinds(state: &AppState, run_id: &str) -> Vec<String> {
    let id = run_id.to_string();
    state
        .db()
        .call(move |conn| {
            let mut stmt = conn.prepare("SELECT kind FROM run_events WHERE run_id = ?1")?;
            let rows = stmt.query_map([id], |row| row.get(0))?;
            rows.collect()
        })
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_person_stopping_a_child_gives_the_parent_stopped_and_it_goes_on() {
    let state = AppState::for_tests(vec![]);
    let (lead, chat, child) = lead_with_a_waiting_child(&state).await;

    let outcome = child_control::stop_child_chat(&state, chat.clone(), "Dev".into())
        .await
        .unwrap();
    assert_eq!(outcome.stopped, std::slice::from_ref(&child.id));
    until_status(&state, &lead, RunStatus::Completed).await;
    until_status(&state, &child.id, RunStatus::Cancelled).await;
    let results = delegate_results(&state, &lead).await;
    assert!(
        results[0].1 && results[0].0.contains("Stopped by the person"),
        "{results:?}"
    );
    // The child's approval closed with its run, as after any cancel
    let pending = state
        .db()
        .call(|conn| db::pending_approvals(conn, None))
        .await
        .unwrap();
    assert!(pending.is_empty());
    // Kept in both runs' events
    assert!(event_kinds(&state, &lead)
        .await
        .iter()
        .any(|k| k == "agent://child_stopped"));
    assert!(event_kinds(&state, &child.id)
        .await
        .iter()
        .any(|k| k == "agent://child_stopped"));
    state.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_stop_button_in_a_child_chat_is_a_stop_by_the_person() {
    let state = AppState::for_tests(vec![]);
    let (lead, _chat, child) = lead_with_a_waiting_child(&state).await;

    crate::services::stop::stop_run(&state, child.id.clone(), "Dev".into())
        .await
        .unwrap();
    until_status(&state, &lead, RunStatus::Completed).await;
    let results = delegate_results(&state, &lead).await;
    assert!(
        results[0].0.contains("Stopped by the person"),
        "{results:?}"
    );
    state.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stop_all_stops_every_child_and_the_parent_goes_on() {
    let state = AppState::for_tests(vec![]);
    scripts(
        &state,
        json!({
            "lead": delegating(vec![
                delegate("summarize", "the paper", None),
                delegate("translate", "the abstract", None),
            ]),
            "papers": needs_approval(),
            "linguist": needs_approval(),
        }),
    )
    .await;
    save_agent(&state, "lead", LEAD);
    save_agent(&state, "papers", &provider("summarize"));
    save_agent(&state, "linguist", &provider("translate"));
    let lead = lead_waits(&state, "Go").await;
    let chats = child_chats(&state, &db::agent_conversation_id("lead")).await;
    assert_eq!(chats.len(), 2);
    for chat in &chats {
        let child = child_run(&state, chat).await;
        until_status(&state, &child.id, RunStatus::AwaitingApproval).await;
    }

    let outcome = child_control::stop_child_chats(&state, lead.clone(), "Dev".into())
        .await
        .unwrap();
    assert_eq!(outcome.stopped.len(), 2);
    until_status(&state, &lead, RunStatus::Completed).await;
    let results = delegate_results(&state, &lead).await;
    assert_eq!(results.len(), 2);
    assert!(
        results
            .iter()
            .all(|(text, _)| text.contains("Stopped by the person")),
        "{results:?}"
    );
    // Nothing left to stop
    assert!(child_control::stop_child_chats(&state, lead, "Dev".into())
        .await
        .is_err());
    state.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_persons_message_reaches_the_child_at_its_next_step_marked_as_theirs() {
    let state = AppState::for_tests(vec![]);
    let (lead, chat, child) = lead_with_a_waiting_child(&state).await;

    let id = child_control::message_child(
        &state,
        chat.clone(),
        "Only the abstract, please".into(),
        child_control::MessageFrom::Person,
        "Dev".into(),
    )
    .await
    .unwrap();
    // In the child chat, linked to the child's run, marked as the person's
    let (chat_id, run_id) = (chat.clone(), child.id.clone());
    let (rows, history) = state
        .db()
        .call(move |conn| {
            let rows = db::list_run_messages(conn, &run_id)?;
            let history = crate::services::orchestrator::history_for_step(conn, &chat_id, &run_id)?;
            Ok((rows, history))
        })
        .await
        .unwrap();
    let row = rows.iter().find(|m| m.id == id).expect("the message");
    assert_eq!(row.role, db::role::USER);
    assert_eq!(row.metadata["from"], "person");
    // What the model reads at the child's next step
    let last_user = history
        .iter()
        .rev()
        .find_map(|m| match m {
            crate::llm::Message::User { content } => Some(content.clone()),
            _ => None,
        })
        .unwrap();
    assert!(last_user.contains("Only the abstract, please"));
    assert!(last_user.contains("from the person, not from the agent that asked you"));
    assert!(event_kinds(&state, &child.id)
        .await
        .iter()
        .any(|k| k == "agent://child_messaged"));
    assert!(event_kinds(&state, &lead)
        .await
        .iter()
        .any(|k| k == "agent://child_messaged"));

    // Approved, the child goes on and still reads it; then a message to the
    // ended chat is refused
    let pending = state
        .db()
        .call(|conn| db::pending_approvals(conn, None))
        .await
        .unwrap();
    chat::approve_action(
        &state,
        None,
        pending[0].id.clone(),
        crate::model::ApprovalDecision::Approved,
    )
    .await
    .unwrap();
    until_status(&state, &lead, RunStatus::Completed).await;
    assert!(child_control::message_child(
        &state,
        chat,
        "more".into(),
        child_control::MessageFrom::Person,
        "Dev".into()
    )
    .await
    .is_err());
    state.shutdown();
}

// --- Nandi supervises its child chats (O) ----------------------------------

async fn supervise_call(
    state: &AppState,
    agent: &str,
    chat: &str,
    tool: &str,
    args: Value,
) -> crate::engine::ToolOutcome {
    super::supervise::call(state, agent, chat, tool, &args).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_supervise_tools_reach_only_this_chats_children() {
    let state = AppState::for_tests(vec![]);
    let (_lead, chat, _child) = lead_with_a_waiting_child(&state).await;
    let lead_chat = db::agent_conversation_id("lead");

    // From the lead's chat: its child is listed, waiting on the approval
    let status = supervise_call(&state, "lead", &lead_chat, "children_status", json!({})).await;
    assert!(!status.is_error, "{}", status.result);
    let status: Value = serde_json::from_str(&status.result).unwrap();
    let children = status["children"].as_array().unwrap();
    assert_eq!(children.len(), 1);
    assert_eq!(children[0]["chat"], chat.as_str());
    assert_eq!(children[0]["agent"], "papers");
    assert_eq!(children[0]["state"], "waiting_for_approval");
    assert_eq!(children[0]["waiting_on"], json!(["shell"]));

    // From another chat: nothing listed, and its child is refused
    let other = chat::create_chat(&state, "lead".into()).await.unwrap();
    let status = supervise_call(&state, "lead", &other.id, "children_status", json!({})).await;
    assert_eq!(
        serde_json::from_str::<Value>(&status.result).unwrap()["children"],
        json!([])
    );
    for (tool, args) in [
        ("message_child", json!({ "chat": chat, "text": "hi" })),
        ("stop_child", json!({ "chat": chat })),
    ] {
        let refused = supervise_call(&state, "lead", &other.id, tool, args).await;
        assert!(
            refused.is_error
                && refused
                    .result
                    .contains("not one of this chat's child chats")
        );
    }
    state.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn message_child_reaches_the_child_marked_as_from_the_parent() {
    let state = AppState::for_tests(vec![]);
    let (_lead, chat, child) = lead_with_a_waiting_child(&state).await;
    let lead_chat = db::agent_conversation_id("lead");

    let sent = supervise_call(
        &state,
        "lead",
        &lead_chat,
        "message_child",
        json!({ "chat": chat, "text": "Shorter, please" }),
    )
    .await;
    assert!(!sent.is_error, "{}", sent.result);
    let (chat_id, run_id) = (chat.clone(), child.id.clone());
    let (rows, history) = state
        .db()
        .call(move |conn| {
            Ok((
                db::list_run_messages(conn, &run_id)?,
                crate::services::orchestrator::history_for_step(conn, &chat_id, &run_id)?,
            ))
        })
        .await
        .unwrap();
    assert!(rows
        .iter()
        .any(|m| m.content == "Shorter, please" && m.metadata["from"] == "parentAgent"));
    let told = history.iter().any(|m| {
        matches!(m, crate::llm::Message::User { content }
            if content.contains("Shorter, please")
                && content.contains("from the agent that asked you"))
    });
    assert!(told, "{history:?}");
    state.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stop_child_gives_the_parent_stopped() {
    let state = AppState::for_tests(vec![]);
    let (lead, chat, child) = lead_with_a_waiting_child(&state).await;
    let lead_chat = db::agent_conversation_id("lead");

    let stopped = supervise_call(
        &state,
        "lead",
        &lead_chat,
        "stop_child",
        json!({ "chat": chat }),
    )
    .await;
    assert!(!stopped.is_error, "{}", stopped.result);
    until_status(&state, &lead, RunStatus::Completed).await;
    until_status(&state, &child.id, RunStatus::Cancelled).await;
    let results = delegate_results(&state, &lead).await;
    assert!(
        results[0].0.contains("Stopped from its parent chat"),
        "{results:?}"
    );
    state.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_childs_approval_is_one_record_the_parent_is_told_and_no_tool_approves() {
    let state = AppState::for_tests(vec![]);
    let (lead, chat, child) = lead_with_a_waiting_child(&state).await;
    let lead_chat = db::agent_conversation_id("lead");

    // One pending record, in the child chat (the parent's card reads it)
    let pending = state
        .db()
        .call(|conn| db::pending_approvals(conn, None))
        .await
        .unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].conversation_id, chat);
    // The parent's run is told, in its events and a note it reads later
    wait_until("the parent to be told", || async {
        event_kinds(&state, &lead)
            .await
            .iter()
            .any(|k| k == "agent://child_needs_approval")
    })
    .await;
    // The note is written just after the event, so wait for it too
    wait_until("the parent's note", || async {
        let id = lead.clone();
        state
            .db()
            .call(move |conn| db::list_run_messages(conn, &id))
            .await
            .unwrap()
            .iter()
            .any(|m| m.is_continuation() && m.content.contains("you can't approve it"))
    })
    .await;

    // No supervise tool approves: after each, the approval still waits
    for (tool, args) in [
        ("children_status", json!({})),
        ("message_child", json!({ "chat": chat, "text": "go ahead" })),
        ("approve", json!({ "chat": chat })),
    ] {
        supervise_call(&state, "lead", &lead_chat, tool, args).await;
    }
    let names: Vec<String> = super::supervise::parent_specs()
        .into_iter()
        .map(|s| s.name)
        .collect();
    assert_eq!(names, super::supervise::PARENT_TOOLS);
    let still = state
        .db()
        .call(|conn| db::pending_approvals(conn, None))
        .await
        .unwrap();
    assert_eq!(still.len(), 1, "still the person's to answer");

    // As after a restart: the record is still there; the person answers
    // it (the parent chat's card sends the same call) and both go on
    let delegator = state.a2a_delegator().unwrap().clone();
    children::reconcile(&delegator, false).await;
    assert_eq!(
        run(&state, &child.id).await.status,
        RunStatus::AwaitingApproval
    );
    chat::approve_action(
        &state,
        Some("papers"),
        still[0].id.clone(),
        crate::model::ApprovalDecision::Approved,
    )
    .await
    .unwrap();
    until_status(&state, &lead, RunStatus::Completed).await;
    state.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn runs_list_shows_a_waiting_run_to_nandi_only() {
    let state = AppState::for_tests(vec![]);
    let (lead, _chat, child) = lead_with_a_waiting_child(&state).await;

    let listed = supervise_call(&state, DEFAULT_AGENT, "chat:any", "runs_list", json!({})).await;
    assert!(!listed.is_error, "{}", listed.result);
    let runs: Value = serde_json::from_str(&listed.result).unwrap();
    let runs = runs["runs"].as_array().unwrap();
    let of = |id: &str| runs.iter().find(|r| r["run"] == id).cloned().unwrap();
    assert_eq!(of(&child.id)["state"], "waiting_for_approval");
    assert_eq!(of(&child.id)["waiting_on"], json!(["shell"]));
    assert_eq!(of(&lead)["state"], "waiting_for_children");

    let refused = supervise_call(&state, "lead", "chat:any", "runs_list", json!({})).await;
    assert!(refused.is_error);
    state.shutdown();
}

// ---------------------------------------------------------------------------
// Follow-ups continue the same child chat
// ---------------------------------------------------------------------------

/// `lead` ends its run at once, so the tests can make calls from its chat
fn quiet_lead() -> Value {
    json!([{ "text": "Ok." }])
}

/// A finished run of `lead` whose chat is the parent of the calls a test makes
async fn lead_parent(state: &AppState) -> children::ParentCall {
    let sent = chat::send_message(state, "lead".into(), "Go".into(), vec![], None)
        .await
        .unwrap();
    until_status(state, &sent.run_id, RunStatus::Completed).await;
    children::ParentCall {
        agent_id: "lead".into(),
        run_id: sent.run_id,
        call_id: String::new(),
        conversation_id: db::agent_conversation_id("lead"),
    }
}

/// `lead`'s call `call_id` to `target`, or to whoever serves `summarize`
async fn start(
    state: &AppState,
    parent: &children::ParentCall,
    call_id: &str,
    target: Option<&str>,
    choice: ChatChoice,
) -> children::ChildStart {
    let delegator = state.a2a_delegator().unwrap().clone();
    let request = DelegationRequest {
        task_id: None,
        requester_agent: Some("lead".into()),
        capability: "summarize".into(),
        input: json!({ "text": format!("task of {call_id}") }),
        target: target.map(str::to_string),
    };
    let call = children::ParentCall {
        call_id: call_id.into(),
        ..parent.clone()
    };
    delegator
        .start_child(request, call, choice)
        .await
        .unwrap()
        .expect("a local agent takes it")
}

/// The chat a call started or continued
fn started_chat(started: &children::ChildStart) -> String {
    match started {
        children::ChildStart::Started {
            conversation_id, ..
        } => conversation_id.clone(),
        other => panic!("expected a started child chat, got {other:?}"),
    }
}

/// Waits for the task `started` names to end
async fn until_task_ends(state: &AppState, started: &children::ChildStart) {
    let children::ChildStart::Started { task_id, .. } = started else {
        panic!("not started: {started:?}");
    };
    wait_until(&format!("task {task_id} ended"), || async {
        history::get(state.db(), task_id)
            .await
            .unwrap()
            .is_some_and(|row| row.status != TaskStatus::Running)
    })
    .await;
}

/// The history rows of child chat `chat`, oldest first: (status, started_at)
async fn tasks_of(state: &AppState, chat: &str) -> Vec<(String, i64)> {
    let chat = chat.to_string();
    state
        .db()
        .call(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT status, started_at FROM delegations
                  WHERE child_conversation_id = ?1 ORDER BY started_at, rowid",
            )?;
            let rows = stmt.query_map([chat], |row| Ok((row.get(0)?, row.get(1)?)))?;
            rows.collect()
        })
        .await
        .unwrap()
}

fn refusal(started: &children::ChildStart) -> &str {
    match started {
        children::ChildStart::Refused(reason) => reason,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_follow_up_continues_the_targets_finished_chat() {
    let state = AppState::for_tests(vec![]);
    scripts(
        &state,
        json!({
            "lead": delegating(vec![delegate("summarize", "the paper", None)]),
        }),
    )
    .await;
    save_agent(&state, "lead", LEAD);
    save_agent(&state, "papers", &provider("summarize"));

    // Two runs of the lead's chat each hand `papers` a task
    let first = chat::send_message(&state, "lead".into(), "Go".into(), vec![], None)
        .await
        .unwrap();
    until_status(&state, &first.run_id, RunStatus::Completed).await;
    let second = chat::send_message(&state, "lead".into(), "Again".into(), vec![], None)
        .await
        .unwrap();
    until_status(&state, &second.run_id, RunStatus::Completed).await;

    let chats = child_chats(&state, &db::agent_conversation_id("lead")).await;
    assert_eq!(chats.len(), 1, "the follow-up reused the chat: {chats:?}");
    let tasks = tasks_of(&state, &chats[0]).await;
    assert_eq!(tasks.len(), 2, "{tasks:?}");
    assert!(tasks.iter().all(|(status, _)| status == "completed"));
    assert!(tasks[1].1 > tasks[0].1, "the follow-up started later");
    // Both tasks ran in that chat
    let chat_runs = {
        let chat = chats[0].clone();
        state
            .db()
            .call(move |conn| {
                conn.query_row(
                    "SELECT COUNT(*) FROM runs WHERE conversation_id = ?1",
                    [chat],
                    |row| row.get::<_, u32>(0),
                )
            })
            .await
            .unwrap()
    };
    assert_eq!(chat_runs, 2);
    // Each call's result names the chat it went to: the reused one
    for run in [&first.run_id, &second.run_id] {
        let results = delegate_results(&state, run).await;
        assert_eq!(results.len(), 1);
        assert!(!results[0].1, "{results:?}");
        let answer: Value = serde_json::from_str(&results[0].0).unwrap();
        assert_eq!(answer["chat"], chats[0], "{answer}");
    }
    // The chat lists both calls
    let listed = state.db().call(|conn| db::list_chats(conn)).await.unwrap();
    let listed = listed.iter().find(|c| c.id == chats[0]).unwrap();
    assert_eq!(listed.call_ids.len(), 2, "{:?}", listed.call_ids);
    state.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn chat_new_always_starts_a_fresh_chat() {
    let state = AppState::for_tests(vec![]);
    scripts(&state, json!({ "lead": quiet_lead() })).await;
    save_agent(&state, "lead", LEAD);
    save_agent(&state, "papers", &provider("summarize"));
    let parent = lead_parent(&state).await;

    let one = start(&state, &parent, "c1", None, ChatChoice::Latest).await;
    until_task_ends(&state, &one).await;
    let two = start(&state, &parent, "c2", None, ChatChoice::New).await;
    until_task_ends(&state, &two).await;
    assert_ne!(started_chat(&one), started_chat(&two));
    // Left out then continues the newest chat, not the oldest
    let three = start(&state, &parent, "c3", None, ChatChoice::Latest).await;
    until_task_ends(&state, &three).await;
    assert_eq!(started_chat(&three), started_chat(&two));
    assert_eq!(child_chats(&state, &parent.conversation_id).await.len(), 2);
    state.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn naming_a_chat_continues_it_with_its_agent() {
    let state = AppState::for_tests(vec![]);
    scripts(&state, json!({ "lead": quiet_lead() })).await;
    save_agent(&state, "lead", LEAD);
    save_agent(&state, "papers", &provider("summarize"));
    let parent = lead_parent(&state).await;

    let one = start(&state, &parent, "c1", None, ChatChoice::Latest).await;
    until_task_ends(&state, &one).await;
    let two = start(&state, &parent, "c2", None, ChatChoice::New).await;
    until_task_ends(&state, &two).await;
    // The older chat, named: no target needed, its agent takes it
    let named = start(
        &state,
        &parent,
        "c3",
        None,
        ChatChoice::Chat(started_chat(&one)),
    )
    .await;
    until_task_ends(&state, &named).await;
    assert_eq!(started_chat(&named), started_chat(&one));
    assert_eq!(tasks_of(&state, &started_chat(&one)).await.len(), 2);
    state.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn naming_a_chat_with_a_different_target_is_refused() {
    let state = AppState::for_tests(vec![]);
    scripts(&state, json!({ "lead": quiet_lead() })).await;
    save_agent(&state, "lead", LEAD);
    save_agent(&state, "papers", &provider("summarize"));
    save_agent(&state, "linguist", &provider("summarize"));
    let parent = lead_parent(&state).await;
    let one = start(&state, &parent, "c1", Some("papers"), ChatChoice::Latest).await;
    until_task_ends(&state, &one).await;

    let refused = start(
        &state,
        &parent,
        "c2",
        Some("linguist"),
        ChatChoice::Chat(started_chat(&one)),
    )
    .await;
    assert_eq!(refusal(&refused), children::CHAT_OF_ANOTHER_AGENT);
    // Nothing was switched or started
    assert_eq!(tasks_of(&state, &started_chat(&one)).await.len(), 1);
    assert_eq!(child_chats(&state, &parent.conversation_id).await.len(), 1);
    state.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_chat_from_another_parent_is_refused() {
    let state = AppState::for_tests(vec![]);
    scripts(&state, json!({ "lead": quiet_lead() })).await;
    save_agent(&state, "lead", LEAD);
    save_agent(&state, "papers", &provider("summarize"));
    let parent = lead_parent(&state).await;
    let one = start(&state, &parent, "c1", None, ChatChoice::Latest).await;
    until_task_ends(&state, &one).await;

    // The same chat named from another chat's call, and one that doesn't exist
    let elsewhere = children::ParentCall {
        conversation_id: "chat:somebody-else".into(),
        ..parent.clone()
    };
    let taken = start(
        &state,
        &elsewhere,
        "c2",
        None,
        ChatChoice::Chat(started_chat(&one)),
    )
    .await;
    assert_eq!(refusal(&taken), children::CHAT_NOT_YOURS);
    let unknown = start(
        &state,
        &parent,
        "c3",
        Some("papers"),
        ChatChoice::Chat("child:nope".into()),
    )
    .await;
    assert_eq!(refusal(&unknown), children::CHAT_NOT_YOURS);
    assert_eq!(tasks_of(&state, &started_chat(&one)).await.len(), 1);
    state.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn naming_a_chat_that_is_not_yours_never_picks_its_agent() {
    let state = AppState::for_tests(vec![]);
    scripts(&state, json!({ "lead": quiet_lead() })).await;
    save_agent(&state, "lead", LEAD);
    save_agent(&state, "papers", &provider("summarize"));
    // An agent that takes no delegation: naming it would be refused by name
    save_agent(
        &state,
        "private",
        "middlewares: []
",
    );
    let parent = lead_parent(&state).await;

    // One of the person's own chats, and a child chat of another parent
    let own = db::agent_conversation_id("private");
    let elsewhere = {
        let chat = db::child_conversation_id("other-call");
        let made = chat.clone();
        state
            .db()
            .call(move |conn| {
                db::ensure_child_conversation(conn, &made, "private", "chat:somebody-else", "x")
            })
            .await
            .unwrap();
        chat
    };
    for chat in [own, elsewhere] {
        let refused = start(&state, &parent, "c1", None, ChatChoice::Chat(chat)).await;
        // Not the agent's own refusal: the chat is not this chat's child
        assert_eq!(refusal(&refused), children::CHAT_NOT_YOURS);
    }
    assert!(history::list(state.db(), 10).await.unwrap().is_empty());
    state.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repeated_call_id_never_reaches_another_parents_chat() {
    let state = AppState::for_tests(vec![]);
    scripts(&state, json!({ "lead": quiet_lead() })).await;
    save_agent(&state, "lead", LEAD);
    save_agent(&state, "papers", &provider("summarize"));
    let parent = lead_parent(&state).await;
    let one = start(&state, &parent, "same-id", None, ChatChoice::New).await;
    until_task_ends(&state, &one).await;

    // Another chat's call with the same ID opens no chat and joins none
    let elsewhere = children::ParentCall {
        conversation_id: "chat:somebody-else".into(),
        ..parent.clone()
    };
    let again = start(&state, &elsewhere, "same-id", None, ChatChoice::New).await;
    assert_eq!(refusal(&again), children::CHAT_ID_TAKEN);
    assert_eq!(tasks_of(&state, &started_chat(&one)).await.len(), 1);
    state.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_working_chat_named_explicitly_is_refused() {
    let state = AppState::for_tests(vec![]);
    scripts(
        &state,
        json!({ "lead": quiet_lead(), "papers": needs_approval() }),
    )
    .await;
    save_agent(&state, "lead", LEAD);
    save_agent(&state, "papers", &provider("summarize"));
    let parent = lead_parent(&state).await;
    let one = start(&state, &parent, "c1", None, ChatChoice::Latest).await;
    let chat = started_chat(&one);
    let child = child_run(&state, &chat).await;
    until_status(&state, &child.id, RunStatus::AwaitingApproval).await;

    let busy = start(&state, &parent, "c2", None, ChatChoice::Chat(chat.clone())).await;
    assert_eq!(refusal(&busy), children::CHAT_BUSY);
    // Left out, it opens a new chat instead of piling onto the working one
    let other = start(&state, &parent, "c3", None, ChatChoice::Latest).await;
    assert_ne!(started_chat(&other), chat);
    assert_eq!(tasks_of(&state, &chat).await.len(), 1);
    state.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_parallel_calls_to_one_agent_get_two_chats() {
    let state = AppState::for_tests(vec![]);
    scripts(&state, json!({ "lead": quiet_lead() })).await;
    save_agent(&state, "lead", LEAD);
    save_agent(&state, "papers", &provider("summarize"));
    let parent = lead_parent(&state).await;
    // `papers` has one finished chat all the calls could continue
    let first = start(&state, &parent, "c0", None, ChatChoice::Latest).await;
    until_task_ends(&state, &first).await;
    let finished = started_chat(&first);

    // Six calls at once, each on its own pooled connection: one claims the
    // finished chat, the rest see its `running` row and open their own
    let calls = ["a", "b", "c", "d", "e", "f"].map(|id| {
        let (state, parent) = (state.clone(), parent.clone());
        async move { start(&state, &parent, id, None, ChatChoice::Latest).await }
    });
    let started = futures_util::future::join_all(calls).await;
    let mut chats: Vec<String> = started.iter().map(started_chat).collect();
    assert_eq!(
        chats.iter().filter(|chat| **chat == finished).count(),
        1,
        "only one call continues the finished chat: {chats:?}"
    );
    chats.sort();
    chats.dedup();
    assert_eq!(chats.len(), 6, "every call has a chat of its own");
    for started in &started {
        until_task_ends(&state, started).await;
    }
    // Each chat holds only its own tasks
    for chat in &chats {
        let tasks = tasks_of(&state, chat).await.len();
        assert_eq!(tasks, if *chat == finished { 2 } else { 1 }, "{chat}");
    }
    state.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_old_runs_late_end_never_closes_the_new_task() {
    let state = AppState::for_tests(vec![]);
    scripts(&state, json!({ "lead": quiet_lead() })).await;
    save_agent(&state, "lead", LEAD);
    save_agent(&state, "papers", &provider("summarize"));
    let parent = lead_parent(&state).await;
    let one = start(&state, &parent, "c1", None, ChatChoice::Latest).await;
    until_task_ends(&state, &one).await;
    let chat = started_chat(&one);
    let old = child_run(&state, &chat).await;
    // The parent is still working: its calls are what the rows wait for
    let run = parent.run_id.clone();
    state
        .db()
        .call(move |conn| conn.execute("UPDATE runs SET status = 'running' WHERE id = ?1", [run]))
        .await
        .unwrap();

    // A follow-up claimed the chat; its run has not started yet
    let task_id = "follow-up".to_string();
    let mut row = history::placeholder(&task_id, "summarize", &json!({}), Some("papers"));
    row.started_at = old.started_at + 1.0;
    {
        let (row, chat, run) = (row.clone(), chat.clone(), parent.run_id.clone());
        state
            .db()
            .call(move |conn| {
                history::insert_row(conn, &row)?;
                conn.execute(
                    "UPDATE delegations SET child_conversation_id = ?2, parent_run_id = ?3,
                            parent_call_id = 'c2' WHERE id = ?1",
                    [row.task_id.clone(), chat, run],
                )
            })
            .await
            .unwrap();
    }
    let status_of = |id: String| {
        let state = state.clone();
        async move { history::get(state.db(), &id).await.unwrap().unwrap().status }
    };

    // The old run's turn_done arriving late, or the events lagging: the old
    // run's answer is not the follow-up's
    let delegator = state.a2a_delegator().unwrap().clone();
    children::settle(&delegator, &old.id).await;
    children::reconcile(&delegator, false).await;
    assert_eq!(
        status_of(task_id.clone()).await,
        TaskStatus::Running,
        "the follow-up is still open"
    );

    // Its own run starts and ends: that closes it
    let id = format!("run-of-{task_id}");
    {
        let (id, chat, old) = (id.clone(), chat.clone(), old.clone());
        let started = row.started_at + 5.0;
        state
            .db()
            .call(move |conn| {
                let mut run = old;
                run.id = id.clone();
                run.conversation_id = chat;
                run.status = RunStatus::Running;
                run.started_at = started;
                db::insert_run(conn, &run)?;
                db::set_run_status(conn, &id, RunStatus::Completed, Some("done"))?;
                Ok(())
            })
            .await
            .unwrap();
    }
    children::settle(&delegator, &id).await;
    assert_eq!(status_of(task_id).await, TaskStatus::Completed);
    state.shutdown();
}
