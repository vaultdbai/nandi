//! The built-in `delegate_to_agent` tool: `{capability, input, target?}`.
//!
//! - Offered only to agents that may delegate (`settings::outbound_allowed`).
//! - Needs approval through the orchestrator's usual approval path (the
//!   call is persisted, the user approves or rejects it, the run resumes),
//!   unless agent.md declares `requires_approval` without it, or the user
//!   chose "Always allow" for that target ([`grant_covers`]: only for an
//!   attended run, only a local agent agent.md lists).
//! - Runs on the delegator whatever the engine, so canned runs exercise it.
//! - From a run, work for this Nandi's own agents starts a child chat the
//!   run waits for ([`start`], see `children`); the rest waits in the call.
//!
//! Also `ask_requester`: `{questions: [{question,
//! topic, requires_human?}]}`, offered only during a delegated turn
//! (`SourceType::Agent` with a running delegation). It sends the questions
//! to the requester and blocks the turn until they're answered or the wait
//! ends (see `clarification`). Never needs approval: the requester's side
//! decides who answers.

use std::sync::{Arc, RwLock, Weak};

use serde_json::{json, Value};

use super::children::{self, ChildStart, ParentCall};
use super::clarification::{AskedQuestion, ClarificationService, ASK_REQUESTER_TOOL};
use super::{settings, A2ADelegator, DelegationRequest, TaskResult, TaskStatus};
use crate::db::Db;
use crate::engine::ToolOutcome;
use crate::llm::ToolSpec;
use crate::model::STUDIO_AGENT_ID;
use crate::services::domain::capability::DELEGATION_TOOL;
use crate::services::domain::AgentCard;
use crate::services::gateway::GATEWAY_AGENT_ID;
use crate::services::network::NetworkMember;
use crate::services::repo_store::RepoStore;

pub const NAME: &str = DELEGATION_TOOL;

/// Whether an agent gets the tool, and whether its calls need approval.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ToolGate {
    pub offered: bool,
    pub requires_approval: bool,
}

impl ToolGate {
    pub fn requires_approval_for(&self, tool: &str) -> bool {
        tool == NAME && self.offered && self.requires_approval
    }

    /// Whether a call of `tool` asks the user first. A run started by a
    /// trigger or a check (`unattended`) always asks before it hands work
    /// on, whatever agent.md says: what it read is untrusted. A call one
    /// of the user's automations covers (`automated`,
    /// `automations::automated`) is the one that doesn't, and neither is
    /// one the user always allowed (`allowed`, [`grant_covers`]) in a run
    /// someone is in.
    pub fn asks(&self, tool: &str, unattended: bool, automated: bool, allowed: bool) -> bool {
        if automated && tool == NAME {
            return false;
        }
        if allowed && !unattended && tool == NAME {
            return false;
        }
        self.requires_approval_for(tool) || (unattended && tool == NAME)
    }
}

/// Studio's gate: it may send the user's requests to people on their
/// network (and to local agents), each call approved by the user first
pub const STUDIO_GATE: ToolGate = ToolGate {
    offered: true,
    requires_approval: true,
};

/// What Studio's prompt says about who it can ask: online members whose
/// gateway takes requests, with the target to use
pub fn studio_network_section(members: &[NetworkMember]) -> String {
    let lines: Vec<String> = members
        .iter()
        .filter(|m| m.online && m.gateway.accepts_delegation)
        .map(|m| {
            let mut line = format!(
                "- {} — target `{}`",
                m.display_name,
                AgentCard::card_id(&m.instance_id, GATEWAY_AGENT_ID)
            );
            let description = m.gateway.description.trim();
            if !description.is_empty() {
                line.push_str(&format!(": {description}"));
            }
            if !m.gateway.capabilities.is_empty() {
                line.push_str(&format!(
                    " (can help with: {})",
                    m.gateway.capabilities.join(", ")
                ));
            }
            line
        })
        .collect();
    let people = if lines.is_empty() {
        "Nobody on the user's network is online and taking requests right now.".to_string()
    } else {
        lines.join(
            "
",
        )
    };
    format!(
        "## People on the user's Nandi network

When the user asks you to get something done by someone on their network (\"ask Bob to…\"), call `{NAME}` with that person's target, capability `{GATEWAY_AGENT_ID}`, and input `{{\"text\": \"<the request, self-contained>\"}}`. Their Nandi routes it to the right agent and you get the answer back. The user approves each request before it's sent. Don't invent people or targets.

{people}"
    )
}

/// What a supervisor's prompt says about the user's other agents: each
/// one that takes delegated work, with the `target` to use, what it does
/// and the capabilities it serves. Names and descriptions only: an agent's
/// own instructions load when it runs.
pub fn local_agents_section(store: &RepoStore, own_id: &str) -> String {
    let lines: Vec<String> = store.read(|repo| {
        repo.agents()
            .filter(|a| a.id().as_str() != own_id && a.id().as_str() != STUDIO_AGENT_ID)
            .filter(|a| a.capabilities().accepts_delegation())
            .map(|a| {
                let serves: Vec<&str> = a
                    .capabilities()
                    .serves()
                    .iter()
                    .map(|s| s.name.as_str())
                    .collect();
                let mut line = format!("- {} - target `{}`", a.name(), a.id());
                let description = a.description().trim();
                if !description.is_empty() {
                    line.push_str(&format!(": {description}"));
                }
                if !serves.is_empty() {
                    line.push_str(&format!(" (serves: {})", serves.join(", ")));
                }
                line
            })
            .collect()
    });
    if lines.is_empty() {
        return String::new();
    }
    format!(
        "\n\n## The user's other agents\n\nHand work to one with `{NAME}`: set `target` to its ID and `capability` to one it serves.\n\n{}",
        lines.join("\n")
    )
}

/// The gate for `agent_id` (closed for unknown agents; Studio's is
/// [`STUDIO_GATE`]).
pub fn policy(store: &RepoStore, agent_id: &str) -> ToolGate {
    if agent_id == STUDIO_AGENT_ID {
        return STUDIO_GATE;
    }
    let Ok(agent) = store.agent(agent_id) else {
        return ToolGate::default();
    };
    let requires_approval = agent
        .capabilities()
        .tools()
        .declared_approvals()
        .is_none_or(|tools| tools.iter().any(|t| t == NAME));
    ToolGate {
        offered: settings::outbound_allowed(&agent),
        requires_approval,
    }
}

/// Whether the user always allowed this call: `agent_id` may delegate, the
/// call hands work to a local agent its agent.md lists (by bare ID, or the
/// agent of the chat it names), and that agent exists. Studio and the
/// gateway never. Only in a run the user started (`grants::grant_usable`
/// looks at the root of `run_id`'s tree): a run nobody is in, a child of
/// one, or a task another Nandi sent never uses a grant.
pub async fn grant_covers(
    store: &RepoStore,
    db: &Db,
    agent_id: &str,
    run_id: &str,
    args: &Value,
) -> bool {
    if agent_id == STUDIO_AGENT_ID
        || agent_id == GATEWAY_AGENT_ID
        || !crate::services::managed_policy::standing_approvals_allowed()
    {
        return false;
    }
    let Ok(agent) = store.agent(agent_id) else {
        return false;
    };
    let allowed = settings::allowed_targets(&agent);
    if allowed.is_empty() || !settings::outbound_allowed(&agent) {
        return false;
    }
    let chat_agent = match children::ChatChoice::of(args) {
        children::ChatChoice::Chat(chat) => db
            .call(move |conn| crate::db::conversation_agent(conn, &chat))
            .await
            .ok()
            .flatten(),
        _ => None,
    };
    let covered = settings::covered_target(&allowed, args, chat_agent.as_deref())
        .is_some_and(|target| store.agent(&target).is_ok());
    if !covered {
        return false;
    }
    let run_id = run_id.to_string();
    db.call(move |conn| super::grants::grant_usable(conn, &run_id))
        .await
        .unwrap_or(false)
}

pub fn spec() -> ToolSpec {
    ToolSpec {
        name: NAME.to_string(),
        description: "Ask another agent (yours or a teammate's) to do a task for you. \
Name the capability you need, e.g. `summarize-paper`; Nandi picks an agent that serves it \
and returns that agent's answer. Work for this Nandi's own agents runs as a child chat with its own context: several calls in one step run in parallel (at most 5), and you get each answer when all of them are done. A follow-up to an agent continues your latest finished chat with it; pass `chat: new` for unrelated work. To split a big task into parts, you may name yourself or another of your agents as `target` by its agent ID. The user may have to approve the call first. `assign-me` assigns work to a person, you included (input `{text, due?: YYYY-MM-DD, links?: [{url, name?}]}`, due in 7 days by default; `links` are http(s) links shown on their card, so share a file as a link to where it lives): it returns `status: assigned` at once and stays on their list until they mark it done or decline it; `my_requests` shows how it stands."
            .to_string(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "capability": {
                    "type": "string",
                    "description": "The capability you need, e.g. summarize-paper"
                },
                "input": {
                    "type": "object",
                    "description": "What the other agent needs to do the task"
                },
                "target": {
                    "type": "string",
                    "description": "Optional: a specific agent: a card ID (<instance>/<agent>), or one of this Nandi's agent IDs"
                },
                "chat": {
                    "type": "string",
                    "description": "Omit to continue your latest finished chat with that agent; `new` for a fresh one; or a chat ID from 'Child chats from this chat'"
                },
                "source": {
                    "type": "string",
                    "description": "Where the work came from, when it came from mail, an event or a trigger: sender, date and subject, or the event's title and time. Shown on the approval and told to the agent."
                },
                "automation": {
                    "type": "string",
                    "description": "Only when the work matches one of the user's automations: that rule's ID, with `target` its agent. Then it runs without asking."
                }
            },
            "required": ["capability", "input"]
        }),
    }
}

fn error(message: impl Into<String>) -> ToolOutcome {
    ToolOutcome {
        result: message.into(),
        is_error: true,
    }
}

/// How one call went: answered now, or waiting on the child chat it
/// started (`children`)
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Done(ToolOutcome),
    Waiting,
}

/// The request one call makes for `agent_id`, or why it can't
fn request_of(
    store: &RepoStore,
    agent_id: &str,
    args: &Value,
) -> Result<DelegationRequest, ToolOutcome> {
    // Studio asks on the user's behalf (as the user, `<instance>/_user`)
    let studio = agent_id == STUDIO_AGENT_ID;
    if !studio {
        match store.agent(agent_id) {
            Ok(agent) if settings::outbound_allowed(&agent) => {}
            _ => return Err(error(
                "This agent may not delegate: turn on outbound delegation in its Delegation                  settings",
            )),
        }
    }
    let Some(capability) = args
        .get("capability")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|c| !c.is_empty())
    else {
        return Err(error("'capability' is required"));
    };
    let mut input = args.get("input").cloned().unwrap_or_else(|| json!({}));
    // Which automation sent it and where it came from, for the child
    let rule = super::automations::automated(store, agent_id, args);
    let source = args.get("source").and_then(Value::as_str);
    if let Some(told) = super::automations::provenance(rule.as_ref(), source) {
        with_provenance(&mut input, &told);
    }
    Ok(DelegationRequest {
        task_id: None,
        requester_agent: (!studio).then(|| agent_id.to_string()),
        capability: capability.to_string(),
        input,
        target: args
            .get("target")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string),
    })
}

/// Adds `told` to the task's text (or as `from`, with no text). Pure.
pub fn with_provenance(input: &mut Value, told: &str) {
    match input.get("text").and_then(Value::as_str) {
        Some(text) => input["text"] = json!(format!("{text}\n\n{told}")),
        None if input.is_object() => input["from"] = json!(told),
        None => {}
    }
}

/// Runs one call for `agent_id`, once approved, and waits for its answer.
pub async fn call(
    delegator: Option<Arc<dyn A2ADelegator>>,
    store: &RepoStore,
    agent_id: &str,
    args: &Value,
) -> ToolOutcome {
    let request = match request_of(store, agent_id, args) {
        Ok(request) => request,
        Err(refused) => return refused,
    };
    let Some(delegator) = delegator else {
        return error("Delegation is unavailable right now");
    };
    outcome_of(delegator.delegate_request(request).await)
}

/// Starts one call of the run `parent` names, once approved: work one of
/// this Nandi's own agents takes becomes a child chat the run waits for
/// ([`Step::Waiting`]); anything else (a person, the gateway, a workflow,
/// an assignment, Studio's calls) is delegated and answered as before.
/// A chat [`children::MAX_DEPTH`] deep starts no more children.
pub async fn start(
    delegator: Option<Arc<dyn A2ADelegator>>,
    store: &RepoStore,
    db: &Db,
    parent: &ParentCall,
    args: &Value,
) -> Step {
    if parent.agent_id == STUDIO_AGENT_ID {
        return Step::Done(call(delegator, store, &parent.agent_id, args).await);
    }
    let request = match request_of(store, &parent.agent_id, args) {
        Ok(request) => request,
        Err(refused) => return Step::Done(refused),
    };
    let chat = parent.conversation_id.clone();
    match db
        .call(move |conn| crate::db::chat_depth(conn, &chat))
        .await
    {
        Ok(depth) if depth >= children::MAX_DEPTH => return Step::Done(error(children::TOO_DEEP)),
        Ok(_) => {}
        Err(e) => return Step::Done(error(format!("Delegation failed: {e}"))),
    }
    let Some(delegator) = delegator else {
        return Step::Done(error("Delegation is unavailable right now"));
    };
    let chat = children::ChatChoice::of(args);
    match delegator
        .start_child(request.clone(), parent.clone(), chat)
        .await
    {
        Ok(Some(ChildStart::Started { .. })) => Step::Waiting,
        Ok(Some(ChildStart::Refused(reason))) => {
            Step::Done(error(format!("The delegated task failed: {reason}")))
        }
        Ok(None) => Step::Done(outcome_of(delegator.delegate_request(request).await)),
        Err(e) => Step::Done(error(format!("Delegation failed: {e}"))),
    }
}

/// A delegation's result as the calling model reads it
pub fn outcome_of(delegated: Result<TaskResult, String>) -> ToolOutcome {
    match delegated {
        Ok(result) if result.status == TaskStatus::Completed => ToolOutcome {
            result: json!({
                "provider": result.provider_agent,
                "output": result.output,
            })
            .to_string(),
            is_error: false,
        },
        // No answer yet: it stays open until it's due
        Ok(result)
            if result.status == TaskStatus::Running
                && result.output.get("waiting").and_then(Value::as_bool) == Some(true) =>
        {
            ToolOutcome {
                result: json!({
                    "status": "waiting",
                    "provider": result.provider_agent,
                    "task_id": result.task_id,
                    "state": result.output.get("state"),
                    "due": result.output.get("due"),
                    "note": "No answer yet. The request stays open until it's due: if they're away, it reaches them when they're back. You don't wait for it; my_requests shows how it stands, and the answer arrives on its own.",
                })
                .to_string(),
                is_error: false,
            }
        }
        // An assignment: with its person now, open until they end it
        Ok(result) if result.status == TaskStatus::Running => ToolOutcome {
            result: json!({
                "status": "assigned",
                "provider": result.provider_agent,
                "task_id": result.task_id,
                "state": result.output.get("state"),
                "due": result.output.get("due"),
                "note": "It's on their list (their Inbox) until they mark it done or decline it;                          you don't wait for it. my_requests shows how it stands, and the                          result arrives on its own.",
            })
            .to_string(),
            is_error: false,
        },
        Ok(result) => error(format!(
            "The delegated task {} ({}): {}",
            result.status.as_str(),
            result.provider_agent,
            result.error.unwrap_or_default()
        )),
        Err(e) => error(format!("Delegation failed: {e}")),
    }
}

// ---------------------------------------------------------------------------
// `ask_requester`
// ---------------------------------------------------------------------------

pub const ASK_REQUESTER: &str = ASK_REQUESTER_TOOL;

/// The clarification service `ask_requester` calls, like `DelegationSlot`.
/// Weak: `AppState` owns the service.
#[derive(Clone, Default)]
pub struct ClarificationSlot(Arc<RwLock<Option<Weak<ClarificationService>>>>);

impl ClarificationSlot {
    pub fn set(&self, service: &Arc<ClarificationService>) {
        *self.0.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::downgrade(service));
    }

    pub fn get(&self) -> Option<Arc<ClarificationService>> {
        self.0
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(Weak::upgrade)
    }
}

pub fn ask_requester_spec() -> ToolSpec {
    ToolSpec {
        name: ASK_REQUESTER_TOOL.to_string(),
        description: "Ask the agent (or person) that delegated this task to you a question \
before you go on, when the task is ambiguous or missing something you can't safely guess. Ask \
everything you need at once: you get a few rounds at most, and each waits for the answer. Set \
`requires_human` when only a person can answer (a decision or a preference). Never ask for \
passwords or keys."
            .to_string(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "questions": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": super::clarification::MAX_QUESTIONS,
                    "items": {
                        "type": "object",
                        "properties": {
                            "question": { "type": "string" },
                            "topic": {
                                "type": "string",
                                "description": "A short label, e.g. format, scope, budget, deadline"
                            },
                            "requires_human": { "type": "boolean" }
                        },
                        "required": ["question", "topic"]
                    }
                }
            },
            "required": ["questions"]
        }),
    }
}

/// Whether the turn of `run_id` is delegated, so it gets `ask_requester`
pub async fn ask_requester_offered(
    clarifier: Option<&Arc<ClarificationService>>,
    run_id: &str,
    agent_id: &str,
) -> bool {
    match clarifier {
        Some(service) => matches!(service.delegated_turn(run_id, agent_id).await, Ok(Some(_))),
        None => false,
    }
}

/// Runs one `ask_requester` call of `agent_id`'s run `run_id`.
pub async fn ask_requester(
    clarifier: Option<Arc<ClarificationService>>,
    run_id: &str,
    agent_id: &str,
    args: &Value,
) -> ToolOutcome {
    let Some(service) = clarifier else {
        return error("Clarification is unavailable right now");
    };
    let turn = match service.delegated_turn(run_id, agent_id).await {
        Ok(Some(turn)) => turn,
        Ok(None) => return error("ask_requester only works while doing a delegated task"),
        Err(e) => return error(format!("Couldn't find the delegated task: {e}")),
    };
    let questions: Vec<AskedQuestion> =
        match args.get("questions").cloned().map(serde_json::from_value) {
            Some(Ok(questions)) => questions,
            Some(Err(e)) => return error(format!("Invalid 'questions': {e}")),
            None => return error("'questions' is required"),
        };
    match service.ask(&turn, questions).await {
        Ok((round, answers)) => ToolOutcome {
            result: json!({
                "round": round,
                "answers": answers
                    .into_iter()
                    .map(|(q, answer)| json!({ "question": q.question, "answer": answer }))
                    .collect::<Vec<_>>(),
            })
            .to_string(),
            is_error: false,
        },
        Err(e) => error(e),
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::save_agent;
    use super::*;
    use crate::model::SourceType;
    use crate::services::domain::agent_card::OwnerRef;
    use crate::services::gateway::GatewayCard;
    use crate::services::AppState;

    fn member(name: &str, online: bool, accepting: bool) -> NetworkMember {
        NetworkMember {
            instance_id: format!("{name}-inst"),
            display_name: name.to_string(),
            avatar_url: None,
            online,
            last_seen: None,
            gateway: GatewayCard {
                instance_id: format!("{name}-inst"),
                endpoint: String::new(),
                display_name: name.to_string(),
                description: format!("{name}'s agents"),
                capabilities: vec!["general-help".into()],
                accepts_delegation: accepting,
                max_concurrent: 3,
                current_load: 0,
                owner: OwnerRef::default(),
                federation_enabled: false,
                gateway_version: 1,
                agent_count: 1,
                body: None,
                direct_delegation: None,
                responsibilities: Vec::new(),
                availability: Default::default(),
            },
            handle: None,
        }
    }

    #[test]
    fn studio_lists_who_it_can_ask_with_their_targets() {
        let section = studio_network_section(&[
            member("Bob", true, true),
            member("Carol", false, true),
            member("Dan", true, false),
        ]);
        assert!(section.contains("- Bob — target `Bob-inst/gateway`: Bob's agents"));
        assert!(section.contains("can help with: general-help"));
        assert!(!section.contains("Carol") && !section.contains("Dan"));
        assert!(studio_network_section(&[]).contains("Nobody on the user's network"));
    }

    #[test]
    fn studio_may_delegate_with_approval() {
        let gate = STUDIO_GATE;
        assert!(gate.offered);
        assert!(gate.requires_approval_for(NAME));
    }

    /// A run of `writer` that `source` started
    async fn user_run(state: &AppState, id: &str, source: SourceType) {
        let run = crate::model::RunSummary {
            id: id.into(),
            agent_id: "writer".into(),
            conversation_id: format!("agent:{id}"),
            status: crate::model::RunStatus::Running,
            input: String::new(),
            summary: None,
            started_at: 1.0,
            ended_at: None,
            input_tokens: 0,
            output_tokens: 0,
            cost_usd: None,
            model: None,
            source_type: source,
            source_id: None,
            source_label: None,
            priority: 100,
            queued_at: None,
            parent_run_id: None,
            compaction_summary: None,
        };
        state
            .db()
            .call(move |conn| {
                conn.execute(
                    "INSERT OR IGNORE INTO conversations (id, agent_id, created_at)
                     VALUES (?1, 'writer', 0)",
                    [&run.conversation_id],
                )?;
                crate::db::insert_run(conn, &run)
            })
            .await
            .unwrap();
    }

    fn hand(target: &str) -> Value {
        json!({"capability": "summarize", "input": {"text": "hi"}, "target": target})
    }

    #[tokio::test]
    async fn a_listed_target_skips_the_card() {
        let state = AppState::for_tests(vec![]);
        user_run(&state, "run1", SourceType::User).await;
        save_agent(
            &state,
            "writer",
            "delegation_outbound: true
delegation_allowed_targets: [papers]
",
        );
        save_agent(
            &state,
            "papers",
            "accepts_delegation: true
",
        );
        save_agent(
            &state,
            "linguist",
            "accepts_delegation: true
",
        );
        let gate = policy(state.store(), "writer");
        assert!(gate.requires_approval_for(NAME), "asks by default");

        let covered = |args: Value| {
            let state = &state;
            async move { grant_covers(state.store(), state.db(), "writer", "run1", &args).await }
        };
        let listed = covered(hand("papers")).await;
        assert!(listed);
        assert!(!gate.asks(NAME, false, false, listed), "a listed target");
        assert!(!gate.asks(NAME, false, false, covered(hand(" papers ")).await));
        let mut fresh = hand("papers");
        fresh["chat"] = json!("new");
        assert!(covered(fresh).await);

        // Another agent of the user's, not listed, still asks
        let unlisted = covered(hand("linguist")).await;
        assert!(!unlisted);
        assert!(gate.asks(NAME, false, false, unlisted));
        state.shutdown();
    }

    #[tokio::test]
    async fn a_named_chat_is_covered_by_its_agent() {
        let state = AppState::for_tests(vec![]);
        user_run(&state, "run1", SourceType::User).await;
        save_agent(
            &state,
            "writer",
            "delegation_outbound: true
delegation_allowed_targets: [papers]
",
        );
        save_agent(
            &state,
            "papers",
            "accepts_delegation: true
",
        );
        save_agent(
            &state,
            "linguist",
            "accepts_delegation: true
",
        );
        state
            .db()
            .call(move |conn| {
                let parent = crate::db::ensure_agent_conversation(conn, "writer")?;
                crate::db::ensure_child_conversation(conn, "child:p", "papers", &parent, "p")?;
                crate::db::ensure_child_conversation(conn, "child:l", "linguist", &parent, "l")
            })
            .await
            .unwrap();
        let covered = |args: Value| {
            let state = &state;
            async move { grant_covers(state.store(), state.db(), "writer", "run1", &args).await }
        };
        let in_chat = |chat: &str, target: Option<&str>| {
            let mut args = json!({"capability": "x", "input": {}, "chat": chat});
            if let Some(target) = target {
                args["target"] = json!(target);
            }
            args
        };
        // The chat of a listed agent, with or without its target
        assert!(covered(in_chat("child:p", None)).await);
        assert!(covered(in_chat("child:p", Some("papers"))).await);
        // A chat of an agent that isn't listed, a chat that isn't there, a
        // target that isn't the chat's agent (even a listed one)
        assert!(!covered(in_chat("child:l", None)).await);
        assert!(!covered(in_chat("child:nope", None)).await);
        assert!(!covered(in_chat("child:l", Some("papers"))).await);
        assert!(!covered(in_chat("child:p", Some("linguist"))).await);
        state.shutdown();
    }

    #[test]
    fn unattended_runs_still_ask_for_a_listed_target() {
        let gate = ToolGate {
            offered: true,
            requires_approval: true,
        };
        // Attended and always allowed: no card
        assert!(!gate.asks(NAME, false, false, true));
        // A trigger or a check started the run: its text is untrusted
        assert!(gate.asks(NAME, true, false, true));
        // Only the user's automations skip the card there
        assert!(!gate.asks(NAME, true, true, true));
        // No grant, no skip
        assert!(gate.asks(NAME, false, false, false));
    }

    #[tokio::test]
    async fn a_remote_or_unknown_target_still_asks() {
        let state = AppState::for_tests(vec![]);
        user_run(&state, "run1", SourceType::User).await;
        // A hand-edited agent.md may list anything
        save_agent(
            &state,
            "writer",
            "delegation_outbound: true
delegation_allowed_targets: [\"other/papers\", ghost, gateway, studio, papers]
",
        );
        save_agent(
            &state,
            "papers",
            "accepts_delegation: true
",
        );
        let covered = |caller: &'static str, args: Value| {
            let state = &state;
            async move { grant_covers(state.store(), state.db(), caller, "run1", &args).await }
        };
        // The card of someone else's agent, even listed
        assert!(!covered("writer", hand("other/papers")).await);
        // Listed but no such agent
        assert!(!covered("writer", hand("ghost")).await);
        // The gateway and Studio are never covered
        assert!(!covered("writer", hand("gateway")).await);
        assert!(!covered("writer", hand("studio")).await);
        // No target: the router picks, so no listed agent was named
        assert!(!covered("writer", json!({"capability": "x", "input": {}})).await);
        // Studio and an unknown caller never use a grant
        assert!(!covered("studio", hand("papers")).await);
        assert!(!covered("ghost", hand("papers")).await);
        // The one valid entry does work
        assert!(covered("writer", hand("papers")).await);
        state.shutdown();
    }

    #[tokio::test]
    async fn a_run_a_trigger_started_never_uses_a_grant() {
        let state = AppState::for_tests(vec![]);
        save_agent(
            &state,
            "writer",
            "delegation_outbound: true
delegation_allowed_targets: [papers]
",
        );
        save_agent(
            &state,
            "papers",
            "accepts_delegation: true
",
        );
        for (id, source) in [
            ("cron1", SourceType::Cron),
            ("mail1", SourceType::Email),
            ("remote1", SourceType::Agent),
        ] {
            user_run(&state, id, source).await;
            assert!(
                !grant_covers(state.store(), state.db(), "writer", id, &hand("papers")).await,
                "{source:?}"
            );
        }
        user_run(&state, "mine", SourceType::User).await;
        assert!(grant_covers(state.store(), state.db(), "writer", "mine", &hand("papers")).await);
        {
            // "No auto mode": the saved grant is not used, the call asks
            let _managed = crate::services::managed_policy::managed_defaults_for_test();
            assert!(
                !grant_covers(state.store(), state.db(), "writer", "mine", &hand("papers")).await
            );
        }
        // A run that isn't there
        assert!(
            !grant_covers(
                state.store(),
                state.db(),
                "writer",
                "ghost",
                &hand("papers")
            )
            .await
        );
        state.shutdown();
    }

    #[tokio::test]
    async fn a_grant_needs_outbound_delegation() {
        let state = AppState::for_tests(vec![]);
        user_run(&state, "run1", SourceType::User).await;
        // Listed targets without the outbound switch (a hand-edited file)
        save_agent(
            &state,
            "writer",
            "delegation_allowed_targets: [papers]
",
        );
        save_agent(
            &state,
            "papers",
            "accepts_delegation: true
",
        );
        assert!(!grant_covers(state.store(), state.db(), "writer", "run1", &hand("papers")).await);
        state.shutdown();
    }
}
