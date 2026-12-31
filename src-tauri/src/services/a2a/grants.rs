//! "Always allow handing work to X": the user's standing yes for one agent
//! to hand work to another, offered on the approval card of a
//! `delegate_to_agent` call and kept in the caller's agent.md
//! (`delegation_allowed_targets`, see `settings`).
//!
//! - **Only the user adds a grant.** [`always_allow`] is a command of the
//!   UI. No tool the model can call reaches it, and it takes only the
//!   approval's ID: the agent and the target come from the approval row,
//!   never from what the frontend says.
//! - **What qualifies**: a pending `delegate_to_agent` approval of a
//!   non-Studio agent that may delegate, handing work to one of the user's
//!   own agents (a bare local ID, or the agent of the chat it names), in a
//!   run the user started ([`grant_usable`]). A run that a trigger or a
//!   check started, a child of one, or a task another Nandi sent offers
//!   nothing: its text is untrusted, so its calls always ask.
//! - **What a grant does** (`tool::grant_covers`): skips the card for that
//!   caller and target, in attended runs only.

use serde::{Deserialize, Serialize};
use specta::Type;

use super::children::ChatChoice;
use super::{settings, tool};
use crate::db::{self, ApprovalRow};
use crate::model::{ApprovalStatus, SourceType, STUDIO_AGENT_ID};
use crate::services::gateway::GATEWAY_AGENT_ID;
use crate::services::orchestrator::budget;
use crate::services::repo_store::RepoStore;
use crate::services::AppState;

/// What approval `approvalId` lets the user always allow
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DelegationGrantOffer {
    /// The agent that would hand work on
    pub agent_id: String,
    /// The local agent it would hand work to (a bare ID)
    pub target: String,
    /// The target's name, for the button
    pub target_name: String,
}

/// Whether a grant may be used, or offered, in run `run_id`: the root of
/// its tree (up the compaction chain, then from each child chat to the run
/// that started it) was started by the user. A root a trigger, a check, a
/// schedule or a workflow started, or one that is another Nandi's inbound
/// task (`SourceType::Agent`), never qualifies, so what such a run hands on
/// can't use a grant further down the tree. Conservative: only `User`.
pub fn grant_usable(conn: &rusqlite::Connection, run_id: &str) -> rusqlite::Result<bool> {
    let root = budget::tree_root(conn, run_id)?;
    Ok(db::get_run(conn, &root)?.is_some_and(|run| run.source_type == SourceType::User))
}

/// The grant approval `row` could become, if any. Pure over the gold copy:
/// `usable` is [`grant_usable`] for the approval's run and `chat_agent`
/// the agent of the chat the call names, if it names one.
pub fn grant_of(
    store: &RepoStore,
    row: &ApprovalRow,
    usable: bool,
    chat_agent: Option<&str>,
) -> Option<DelegationGrantOffer> {
    if row.tool != tool::NAME
        || row.status != ApprovalStatus::Pending
        || !usable
        || row.agent_id == STUDIO_AGENT_ID
        || row.agent_id == GATEWAY_AGENT_ID
    {
        return None;
    }
    let agent = store.agent(&row.agent_id).ok()?;
    if !settings::outbound_allowed(&agent) {
        return None;
    }
    let target = settings::handed_to(&row.args, chat_agent)?;
    settings::check_target(target).ok()?;
    let handed_to = store.agent(target).ok()?;
    Some(DelegationGrantOffer {
        agent_id: row.agent_id.clone(),
        target: target.to_string(),
        target_name: handed_to.name().to_string(),
    })
}

/// [`grant_of`] for approval `approval_id`, reading the row, its run and
/// the chat the call names
async fn offer_for(
    state: &AppState,
    approval_id: &str,
) -> Result<Option<DelegationGrantOffer>, String> {
    let id = approval_id.to_string();
    let Some(row) = state
        .db()
        .call(move |conn| db::get_approval(conn, &id))
        .await?
    else {
        return Ok(None);
    };
    let run_id = row.run_id.clone();
    let chat = match ChatChoice::of(&row.args) {
        ChatChoice::Chat(chat) => Some(chat),
        ChatChoice::Latest | ChatChoice::New => None,
    };
    let (usable, chat_agent) = state
        .db()
        .call(move |conn| {
            let usable = grant_usable(conn, &run_id)?;
            let chat_agent = match chat {
                Some(chat) => db::conversation_agent(conn, &chat)?,
                None => None,
            };
            Ok((usable, chat_agent))
        })
        .await?;
    Ok(grant_of(state.store(), &row, usable, chat_agent.as_deref()))
}

/// What the card of approval `approval_id` may offer: "Always allow handing
/// work to <target>", or nothing
pub async fn offer(
    state: &AppState,
    approval_id: &str,
) -> Result<Option<DelegationGrantOffer>, String> {
    offer_for(state, approval_id).await
}

/// The user always allows the agent of approval `approval_id` to hand work
/// to its target: written into the agent's agent.md (the gold copy). The
/// approval itself is decided separately.
pub async fn always_allow(state: &AppState, approval_id: &str) -> Result<(), String> {
    let Some(offer) = offer_for(state, approval_id).await? else {
        return Err(
            "Nothing to always allow here: the call isn't waiting for you, or it comes from a run \
nobody is in"
                .to_string(),
        );
    };
    let agent = state.store().agent(&offer.agent_id)?;
    let mut delegation = settings::read(&agent);
    if delegation.allowed_targets.contains(&offer.target) {
        return Ok(());
    }
    delegation.allowed_targets.push(offer.target);
    super::set_agent_delegation(state, &offer.agent_id, delegation).await
}

/// The grants an agent.md saves that its saved version doesn't have, for
/// the save card ("Hands work to without asking")
pub fn new_grants(saved: Option<&[String]>, content_targets: &[String]) -> Vec<String> {
    content_targets
        .iter()
        .filter(|target| !saved.is_some_and(|saved| saved.contains(target)))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::a2a::tests::save_agent;
    use serde_json::{json, Value};

    fn row(agent: &str, tool: &str, args: Value, status: ApprovalStatus) -> ApprovalRow {
        ApprovalRow {
            id: "ap1".into(),
            agent_id: agent.into(),
            run_id: "run1".into(),
            message_id: "m1".into(),
            tool_call_id: "c1".into(),
            tool: tool.into(),
            args,
            status,
            created_at: 0,
            expires_at: None,
            decided_by: None,
        }
    }

    fn hand(target: &str) -> Value {
        json!({"capability": "summarize", "input": {}, "target": target})
    }

    #[tokio::test]
    async fn a_pending_hand_off_in_an_attended_run_is_offered() {
        let state = AppState::for_tests(vec![]);
        save_agent(&state, "writer", "delegation_outbound: true\n");
        save_agent(&state, "papers", "accepts_delegation: true\n");
        let pending = row(
            "writer",
            tool::NAME,
            hand("papers"),
            ApprovalStatus::Pending,
        );
        let offer = grant_of(state.store(), &pending, true, None).unwrap();
        assert_eq!(offer.agent_id, "writer");
        assert_eq!(offer.target, "papers");
        assert_eq!(offer.target_name, "papers");
        // A call that names a chat is covered by that chat's agent
        let chat = row(
            "writer",
            tool::NAME,
            json!({"capability": "x", "input": {}, "chat": "child:c1"}),
            ApprovalStatus::Pending,
        );
        let offer = grant_of(state.store(), &chat, true, Some("papers")).unwrap();
        assert_eq!(offer.target, "papers");
        state.shutdown();
    }

    #[tokio::test]
    async fn nothing_is_offered_for_what_a_grant_must_never_cover() {
        let state = AppState::for_tests(vec![]);
        save_agent(&state, "writer", "delegation_outbound: true\n");
        save_agent(&state, "plain", "");
        save_agent(&state, "papers", "accepts_delegation: true\n");
        let user = true;
        let offered = |row: &ApprovalRow, usable: bool, chat: Option<&str>| {
            grant_of(state.store(), row, usable, chat)
        };
        let pending =
            |agent: &str, tool: &str, args: Value| row(agent, tool, args, ApprovalStatus::Pending);

        // Not a hand-off
        assert_eq!(
            offered(&pending("writer", "shell", hand("papers")), user, None),
            None
        );
        // A settings change is never something to always allow
        assert_eq!(
            offered(
                &pending("writer", "settings_change", hand("papers")),
                user,
                None
            ),
            None
        );
        // Already decided
        let decided = row(
            "writer",
            tool::NAME,
            hand("papers"),
            ApprovalStatus::Approved,
        );
        assert_eq!(offered(&decided, user, None), None);
        // A run whose tree the user didn't start (`grant_usable` is false)
        assert_eq!(
            offered(&pending("writer", tool::NAME, hand("papers")), false, None),
            None
        );
        // Studio, an agent that may not delegate, an unknown agent
        for agent in ["studio", "plain", "ghost"] {
            assert_eq!(
                offered(&pending(agent, tool::NAME, hand("papers")), user, None),
                None,
                "{agent}"
            );
        }
        // Someone else's agent, the gateway, Studio, an unknown agent, no
        // target at all (the router picks)
        for target in ["other-instance/papers", "gateway", "studio", "ghost"] {
            assert_eq!(
                offered(&pending("writer", tool::NAME, hand(target)), user, None),
                None,
                "{target}"
            );
        }
        let routed = json!({"capability": "summarize", "input": {}});
        assert_eq!(
            offered(&pending("writer", tool::NAME, routed), user, None),
            None
        );
        // A named chat that isn't found, or whose agent differs from the target
        let in_chat = |target: Option<&str>| {
            let mut args = json!({"capability": "x", "input": {}, "chat": "child:c1"});
            if let Some(target) = target {
                args["target"] = json!(target);
            }
            pending("writer", tool::NAME, args)
        };
        assert_eq!(offered(&in_chat(None), user, None), None);
        assert_eq!(offered(&in_chat(Some("papers")), user, Some("plain")), None);
        state.shutdown();
    }

    #[test]
    fn only_a_new_grant_is_shown_on_a_save() {
        let list =
            |targets: &[&str]| -> Vec<String> { targets.iter().map(|t| t.to_string()).collect() };
        assert_eq!(
            new_grants(Some(&list(&["papers"])), &list(&["papers", "writer"])),
            ["writer"]
        );
        assert_eq!(new_grants(None, &list(&["papers"])), ["papers"]);
        assert!(new_grants(Some(&list(&["papers"])), &list(&["papers"])).is_empty());
        assert!(new_grants(None, &[]).is_empty());
    }

    fn run_in(
        id: &str,
        chat: &str,
        source: SourceType,
        started_at: f64,
    ) -> crate::model::RunSummary {
        crate::model::RunSummary {
            id: id.into(),
            agent_id: "writer".into(),
            conversation_id: chat.into(),
            status: crate::model::RunStatus::Completed,
            input: String::new(),
            summary: None,
            started_at,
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
        }
    }

    /// `run` of `chat`, started by source `source`
    fn add_run(conn: &rusqlite::Connection, id: &str, chat: &str, source: SourceType, at: f64) {
        conn.execute(
            "INSERT OR IGNORE INTO conversations (id, agent_id, created_at) VALUES (?1, 'writer', 0)",
            [chat],
        )
        .unwrap();
        db::insert_run(conn, &run_in(id, chat, source, at)).unwrap();
    }

    /// A task of child chat `chat`, started by `parent_run`'s call
    fn add_task(conn: &rusqlite::Connection, chat: &str, parent_run: &str, at: i64) {
        conn.execute(
            "INSERT INTO delegations (id, direction, capability, target_agent, requester_agent,
                 input, status, started_at, child_conversation_id, parent_run_id, parent_call_id)
             VALUES (?1, 'outbound', 'summarize', 'papers', 'writer', '{}', 'running', ?2, ?3, ?4, ?5)",
            rusqlite::params![format!("t-{chat}"), at, chat, parent_run, format!("call-{chat}")],
        )
        .unwrap();
    }

    #[test]
    fn a_grant_is_usable_only_in_a_tree_the_user_started() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        db::init_db(&conn).unwrap();
        // The user's run -> child A -> B: B's hand-off may use A's grant
        add_run(&conn, "u0", "agent:writer", SourceType::User, 100.0);
        add_run(&conn, "ua", "child:ua", SourceType::Agent, 200.0);
        add_task(&conn, "child:ua", "u0", 200);
        add_run(&conn, "ub", "child:ub", SourceType::Agent, 300.0);
        add_task(&conn, "child:ub", "ua", 300);
        for run in ["u0", "ua", "ub"] {
            assert!(grant_usable(&conn, run).unwrap(), "{run}");
        }

        // An email or a trigger started the root: A and B are not attended,
        // though their own runs are `Agent` runs
        for (n, source) in [
            SourceType::Email,
            SourceType::Cron,
            SourceType::Webhook,
            SourceType::CalendarCheck,
            SourceType::Scheduled,
            SourceType::Workflow,
            SourceType::Request,
        ]
        .into_iter()
        .enumerate()
        {
            let (root, a, b) = (format!("r{n}"), format!("a{n}"), format!("b{n}"));
            add_run(&conn, &root, &format!("agent:r{n}"), source, 100.0);
            add_run(&conn, &a, &format!("child:{a}"), SourceType::Agent, 200.0);
            add_task(&conn, &format!("child:{a}"), &root, 200);
            add_run(&conn, &b, &format!("child:{b}"), SourceType::Agent, 300.0);
            add_task(&conn, &format!("child:{b}"), &a, 300);
            for run in [&root, &a, &b] {
                assert!(!grant_usable(&conn, run).unwrap(), "{source:?} {run}");
            }
        }

        // Another Nandi's inbound task is an `Agent` run with no parent run
        add_run(&conn, "inbound", "task:remote", SourceType::Agent, 100.0);
        assert!(!grant_usable(&conn, "inbound").unwrap());
        // A run that isn't there
        assert!(!grant_usable(&conn, "ghost").unwrap());
    }
}
