//! Budget caps: a token limit per run and per tree (a run and every child
//! chat under it), checked before each model call from the usage the runs
//! already record.
//!
//! A run that reaches a cap waits for the person, durably: the
//! [`TokenBudgetMiddleware`] pauses it with the same `continue_run`
//! approval every middleware pause uses, so it shows in the Inbox and on
//! the run and survives a restart. The person answers with
//! [`answer`]: allow N more tokens (kept on the approval, so the record
//! says who allowed how much) or stop it.
//!
//! | Cap  | Counts                                                    | Default                    |
//! | ---- | --------------------------------------------------------- | -------------------------- |
//! | run  | the run and the runs it was compacted from                | `budget.run_tokens`, 5M    |
//! | tree | the tree's root run and every run under it (child chats)  | `budget.tree_tokens`, 10M  |
//!
//! An agent's agent.md may set its own (`max_run_tokens`,
//! `max_tree_tokens`). Each run checks itself and its whole tree against
//! its own agent's caps.

use std::collections::HashSet;

use futures_util::future::BoxFuture;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use specta::Type;

use super::executor::PAUSE_TOOL;
use super::middleware::{
    MiddlewareDecision, MiddlewareError, TurnContext, TurnMiddleware, TurnResult,
};
use crate::db;
use crate::model::{ApprovalDecision, ApprovalStatus};
use crate::services::domain::settings::{Budget, MAX_BUDGET_TOKENS};
use crate::services::AppState;

/// The middleware's name, kept in its pause's `args.middleware`
pub const TOKEN_BUDGET: &str = "token_budget";

/// How far up and down a tree is walked (depth 3 and fan-out 5 keep real
/// trees far smaller)
const MAX_TREE_RUNS: usize = 10_000;

/// What the runs recorded, as the caps see it before a step
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BudgetUsage {
    /// Tokens this run used (with the runs it was compacted from)
    pub run_used: u64,
    /// Tokens its whole tree used
    pub tree_used: u64,
    /// Extra tokens the person allowed this run
    pub run_allowed: u64,
    /// Extra tokens the person allowed anywhere in the tree
    pub tree_allowed: u64,
    /// What this run cost, when its model's price is known
    pub run_cost: Option<f64>,
    /// What the tree cost, when a price is known for any of it
    pub tree_cost: Option<f64>,
}

/// Which cap a wait is about
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum BudgetScope {
    Run,
    Tree,
}

/// The token caps, as Settings shows and sets them
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BudgetSettings {
    pub run_tokens: u32,
    pub tree_tokens: u32,
}

impl From<Budget> for BudgetSettings {
    fn from(budget: Budget) -> Self {
        Self {
            run_tokens: budget.run_tokens,
            tree_tokens: budget.tree_tokens,
        }
    }
}

// ---------------------------------------------------------------------------
// Usage, from the runs and the approvals
// ---------------------------------------------------------------------------

/// `run_id` and the runs it continues (compaction's `parent_run_id`)
fn chain_up(conn: &Connection, run_id: &str) -> rusqlite::Result<Vec<String>> {
    let mut chain = vec![run_id.to_string()];
    let mut current = run_id.to_string();
    while chain.len() < 64 {
        let parent: Option<String> = conn
            .query_row(
                "SELECT parent_run_id FROM runs WHERE id = ?1",
                [&current],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        match parent {
            Some(parent) if !chain.contains(&parent) => {
                chain.push(parent.clone());
                current = parent;
            }
            _ => break,
        }
    }
    Ok(chain)
}

/// The run at the top of `run_id`'s tree: up the compaction chain, then
/// from a child chat to the run that started it, as far as it goes
pub fn tree_root(conn: &Connection, run_id: &str) -> rusqlite::Result<String> {
    let mut current = run_id.to_string();
    for _ in 0..16 {
        let top = chain_up(conn, &current)?
            .pop()
            .unwrap_or_else(|| current.clone());
        let started: Option<(String, i64)> = conn
            .query_row(
                "SELECT conversation_id, started_at FROM runs WHERE id = ?1",
                [&top],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        // A reused chat has a row per task: the run belongs to the newest
        // task that started no later than it and had not ended. A run the
        // person started between two tasks belongs to none of them.
        let parent: Option<String> = match started {
            Some((chat, started_at)) if db::is_child_chat(&chat) => conn
                .query_row(
                    "SELECT parent_run_id FROM delegations
                      WHERE child_conversation_id = ?1 AND parent_run_id IS NOT NULL
                        AND started_at <= ?2 AND (ended_at IS NULL OR ended_at >= ?2)
                      ORDER BY started_at DESC, rowid DESC LIMIT 1",
                    params![chat, started_at],
                    |row| row.get(0),
                )
                .optional()?,
            _ => None,
        };
        match parent {
            Some(parent) if parent != top => current = parent,
            _ => return Ok(top),
        }
    }
    Ok(current)
}

/// `root` and every run under it: its compacted continuations and the runs
/// of the child chats any of them started (each task of a reused chat
/// counts its own runs, once), all the way down
pub fn tree_runs(conn: &Connection, root: &str) -> rusqlite::Result<Vec<String>> {
    let mut seen = HashSet::from([root.to_string()]);
    let mut order = vec![root.to_string()];
    let mut next = 0;
    let mut continued = conn.prepare("SELECT id FROM runs WHERE parent_run_id = ?1")?;
    let mut children = conn.prepare(
        "SELECT r.id FROM runs r
           JOIN delegations d ON r.conversation_id = d.child_conversation_id
          WHERE d.parent_run_id = ?1 AND r.started_at >= d.started_at
            AND (d.ended_at IS NULL OR r.started_at <= d.ended_at)
            AND r.started_at < COALESCE(
                  (SELECT MIN(n.started_at) FROM delegations n
                    WHERE n.child_conversation_id = d.child_conversation_id
                      AND n.started_at > d.started_at),
                  9223372036854775807)",
    )?;
    while next < order.len() && order.len() < MAX_TREE_RUNS {
        let id = order[next].clone();
        next += 1;
        let mut found: Vec<String> = continued
            .query_map([&id], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        found.extend(
            children
                .query_map([&id], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?,
        );
        for run in found {
            if seen.insert(run.clone()) {
                order.push(run);
            }
        }
    }
    Ok(order)
}

/// Tokens and cost the runs `ids` recorded
fn spent(conn: &Connection, ids: &[String]) -> rusqlite::Result<(u64, Option<f64>)> {
    let mut stmt =
        conn.prepare("SELECT input_tokens + output_tokens, cost_usd FROM runs WHERE id = ?1")?;
    let (mut tokens, mut cost) = (0u64, None::<f64>);
    for id in ids {
        let row: Option<(i64, Option<f64>)> = stmt
            .query_row([id], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        if let Some((used, run_cost)) = row {
            tokens += u64::try_from(used).unwrap_or(0);
            if let Some(run_cost) = run_cost {
                cost = Some(cost.unwrap_or(0.0) + run_cost);
            }
        }
    }
    Ok((tokens, cost))
}

/// The extra tokens the person allowed in the runs `ids`: each approved
/// budget wait's `allowTokens`
fn allowed(conn: &Connection, ids: &[String]) -> rusqlite::Result<u64> {
    let mut stmt = conn.prepare(
        "SELECT args FROM approvals
          WHERE run_id = ?1 AND tool = ?2 AND status = 'approved'",
    )?;
    let mut total = 0u64;
    for id in ids {
        let rows: Vec<String> = stmt
            .query_map(params![id, PAUSE_TOOL], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for args in rows {
            let args: Value = serde_json::from_str(&args).unwrap_or(Value::Null);
            if args["middleware"] == TOKEN_BUDGET {
                total += args["allowTokens"].as_u64().unwrap_or(0);
            }
        }
    }
    Ok(total)
}

/// What `run_id` and its tree used and were allowed, from the runs'
/// recorded usage and the person's answers to earlier waits
pub fn usage(conn: &Connection, run_id: &str) -> rusqlite::Result<BudgetUsage> {
    let chain = chain_up(conn, run_id)?;
    let tree = tree_runs(conn, &tree_root(conn, run_id)?)?;
    let (run_used, run_cost) = spent(conn, &chain)?;
    let (tree_used, tree_cost) = spent(conn, &tree)?;
    Ok(BudgetUsage {
        run_used,
        tree_used,
        run_allowed: allowed(conn, &chain)?,
        tree_allowed: allowed(conn, &tree)?,
        run_cost,
        tree_cost,
    })
}

// ---------------------------------------------------------------------------
// The middleware
// ---------------------------------------------------------------------------

/// Pauses a run, before its next model call, once it or its tree used its
/// cap (plus what the person allowed since)
#[derive(Debug, Clone, Copy)]
pub struct TokenBudgetMiddleware {
    pub run_tokens: u32,
    pub tree_tokens: u32,
}

/// Which cap `usage` has reached: the scope, used, limit, and cost
type Reached = (BudgetScope, u64, u64, Option<f64>);

impl TokenBudgetMiddleware {
    fn reached(&self, usage: &BudgetUsage) -> Option<Reached> {
        let run_limit = u64::from(self.run_tokens) + usage.run_allowed;
        let tree_limit = u64::from(self.tree_tokens) + usage.tree_allowed;
        if usage.run_used >= run_limit {
            Some((BudgetScope::Run, usage.run_used, run_limit, usage.run_cost))
        } else if usage.tree_used >= tree_limit {
            Some((
                BudgetScope::Tree,
                usage.tree_used,
                tree_limit,
                usage.tree_cost,
            ))
        } else {
            None
        }
    }

    /// What allowing more offers first: half the cap that was reached
    fn suggested(&self, scope: BudgetScope) -> u32 {
        let cap = match scope {
            BudgetScope::Run => self.run_tokens,
            BudgetScope::Tree => self.tree_tokens,
        };
        (cap / 2).max(1)
    }
}

/// `1234567` as `1,234,567`
pub fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// "used N tokens of M" in words, with the cost when a price is known
fn reason(scope: BudgetScope, used: u64, limit: u64, cost: Option<f64>) -> String {
    let whose = match scope {
        BudgetScope::Run => "This run",
        BudgetScope::Tree => "This run and its child chats",
    };
    let cost = cost
        .filter(|c| *c > 0.0)
        .map(|c| format!(" (about ${c:.2})"))
        .unwrap_or_default();
    format!(
        "{whose} used {} tokens of {}{cost}. Allow more, or stop it.",
        thousands(used),
        thousands(limit)
    )
}

impl TurnMiddleware for TokenBudgetMiddleware {
    fn name(&self) -> &'static str {
        TOKEN_BUDGET
    }

    fn pre_turn<'a>(
        &'a self,
        ctx: &'a mut TurnContext,
    ) -> BoxFuture<'a, Result<MiddlewareDecision, MiddlewareError>> {
        let decision = match self.reached(&ctx.budget) {
            Some((scope, used, limit, cost)) => {
                MiddlewareDecision::PauseForApproval(reason(scope, used, limit, cost))
            }
            None => MiddlewareDecision::Continue,
        };
        Box::pin(async move { Ok(decision) })
    }

    fn post_turn<'a>(
        &'a self,
        _ctx: &'a mut TurnContext,
        _result: &'a mut TurnResult,
    ) -> BoxFuture<'a, Result<(), MiddlewareError>> {
        Box::pin(async { Ok(()) })
    }

    /// The wait's numbers, for its card: which cap, used, limit, cost, and
    /// the allowance it offers first
    fn pause_details(&self, ctx: &TurnContext) -> Value {
        match self.reached(&ctx.budget) {
            Some((scope, used, limit, cost)) => json!({
                "scope": scope,
                "used": used,
                "limit": limit,
                "costUsd": cost,
                "allowTokens": self.suggested(scope),
            }),
            None => Value::Null,
        }
    }
}

// ---------------------------------------------------------------------------
// The person's answer
// ---------------------------------------------------------------------------

/// Whether `approval` is a budget wait
pub fn is_budget_wait(approval: &db::ApprovalRow) -> bool {
    approval.tool == PAUSE_TOOL && approval.args["middleware"] == TOKEN_BUDGET
}

/// Answers a budget wait: `Some(n)` allows `n` more tokens (kept on the
/// approval, then approved, so the run goes on), `None` stops the run
pub async fn answer(
    state: &AppState,
    approval_id: String,
    allow_tokens: Option<u32>,
) -> Result<(), String> {
    let id = approval_id.clone();
    let approval = state
        .db()
        .call(move |conn| db::get_approval(conn, &id))
        .await?
        .ok_or("Approval not found")?;
    if !is_budget_wait(&approval) {
        return Err("This approval isn't a budget wait".to_string());
    }
    if approval.status != ApprovalStatus::Pending {
        return Err("This approval request is no longer pending".to_string());
    }
    let Some(tokens) = allow_tokens else {
        return crate::services::chat::approve_action(
            state,
            None,
            approval_id,
            ApprovalDecision::Rejected,
        )
        .await;
    };
    if tokens == 0 || tokens > MAX_BUDGET_TOKENS {
        return Err(format!(
            "Allow between 1 and {} more tokens",
            thousands(u64::from(MAX_BUDGET_TOKENS))
        ));
    }
    let id = approval_id.clone();
    state
        .db()
        .call(move |conn| set_allowance(conn, &id, tokens))
        .await?;
    crate::services::chat::approve_action(state, None, approval_id, ApprovalDecision::Approved)
        .await
}

/// Keeps the person's allowance on the pending wait and its chat card
pub fn set_allowance(conn: &Connection, approval_id: &str, tokens: u32) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE approvals SET args = json_set(args, '$.allowTokens', ?2)
          WHERE id = ?1 AND status = 'pending'",
        params![approval_id, tokens],
    )?;
    conn.execute(
        "UPDATE messages SET metadata = json_set(metadata, '$.args.allowTokens', ?2)
          WHERE id = ?1",
        params![approval_id, tokens],
    )?;
    Ok(())
}

/// The caps in Settings
pub fn settings(state: &AppState) -> BudgetSettings {
    state.store().read(|repo| repo.settings().budget()).into()
}

/// Saves the caps in Settings (`settings.yaml`, validated by the domain)
pub async fn save_settings(state: &AppState, caps: BudgetSettings) -> Result<(), String> {
    use crate::services::domain::EntityKind;
    use crate::services::repos::SingletonRepository;

    let mut settings = state.store().read(|repo| repo.settings().clone());
    settings
        .set_budget(Budget {
            run_tokens: caps.run_tokens,
            tree_tokens: caps.tree_tokens,
        })
        .map_err(|e| e.to_string())?;
    let store = state.store().clone();
    tokio::task::spawn_blocking(move || {
        store.repos().settings.save(&settings)?;
        store.commit(EntityKind::Settings, "settings")?;
        Ok::<_, String>(())
    })
    .await
    .map_err(|e| format!("Settings write failed: {e}"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(run_used: u64, tree_used: u64) -> BudgetUsage {
        BudgetUsage {
            run_used,
            tree_used,
            ..BudgetUsage::default()
        }
    }

    const CAPS: TokenBudgetMiddleware = TokenBudgetMiddleware {
        run_tokens: 100,
        tree_tokens: 300,
    };

    #[test]
    fn a_cap_is_reached_at_its_limit_plus_what_was_allowed() {
        assert_eq!(CAPS.reached(&usage(99, 99)), None);
        assert_eq!(
            CAPS.reached(&usage(100, 100)).map(|r| r.0),
            Some(BudgetScope::Run)
        );
        assert_eq!(
            CAPS.reached(&usage(50, 300)).map(|r| r.0),
            Some(BudgetScope::Tree)
        );
        let allowed = BudgetUsage {
            run_allowed: 50,
            ..usage(120, 120)
        };
        assert_eq!(CAPS.reached(&allowed), None);
        assert_eq!(CAPS.suggested(BudgetScope::Run), 50);
    }

    fn run_in(id: &str, chat: &str, started_at: f64, tokens: u32) -> crate::model::RunSummary {
        crate::model::RunSummary {
            id: id.into(),
            agent_id: "papers".into(),
            conversation_id: chat.into(),
            status: crate::model::RunStatus::Completed,
            input: String::new(),
            summary: None,
            started_at,
            ended_at: None,
            input_tokens: tokens,
            output_tokens: 0,
            cost_usd: None,
            model: None,
            source_type: crate::model::SourceType::User,
            source_id: None,
            source_label: None,
            priority: 100,
            queued_at: None,
            parent_run_id: None,
            compaction_summary: None,
        }
    }

    /// Inserts `run`, with its chat first (runs belong to a conversation)
    fn insert_run(conn: &Connection, run: &crate::model::RunSummary) -> rusqlite::Result<()> {
        conn.execute(
            "INSERT OR IGNORE INTO conversations (id, agent_id, created_at) VALUES (?1, 'lead', 0)",
            [&run.conversation_id],
        )?;
        db::insert_run(conn, run)
    }

    /// A task of child chat `chat`, started at `started_at` by `parent_run`'s call
    fn task_row(conn: &Connection, id: &str, chat: &str, parent_run: &str, started_at: i64) {
        conn.execute(
            "INSERT INTO delegations (id, direction, capability, target_agent, requester_agent,
                 input, status, started_at, child_conversation_id, parent_run_id, parent_call_id)
             VALUES (?1, 'outbound', 'summarize', 'papers', 'lead', '{}', 'completed', ?2, ?3, ?4, ?5)",
            params![id, started_at, chat, parent_run, format!("call-{id}")],
        )
        .unwrap();
    }

    #[test]
    fn a_reused_chat_counts_each_tasks_runs_once() {
        let conn = Connection::open_in_memory().unwrap();
        db::init_db(&conn).unwrap();
        // Two runs of the lead's chat each hand a task to the same child
        // chat: the second one continues it
        for (id, started, tokens) in [("p1", 100.0, 10), ("p2", 500.0, 20)] {
            insert_run(&conn, &run_in(id, "agent:lead", started, tokens)).unwrap();
        }
        insert_run(&conn, &run_in("c1", "child:call-t1", 200.0, 100)).unwrap();
        insert_run(&conn, &run_in("c2", "child:call-t1", 600.0, 1000)).unwrap();
        for (id, tokens) in [("p1", 10), ("p2", 20), ("c1", 100), ("c2", 1000)] {
            conn.execute(
                "UPDATE runs SET input_tokens = ?2 WHERE id = ?1",
                params![id, tokens],
            )
            .unwrap();
        }
        task_row(&conn, "t1", "child:call-t1", "p1", 150);
        task_row(&conn, "t2", "child:call-t1", "p2", 550);

        // Each child run belongs to the task that started before it
        assert_eq!(tree_root(&conn, "c1").unwrap(), "p1");
        assert_eq!(tree_root(&conn, "c2").unwrap(), "p2");
        assert_eq!(tree_runs(&conn, "p1").unwrap(), ["p1", "c1"]);
        assert_eq!(tree_runs(&conn, "p2").unwrap(), ["p2", "c2"]);
        // And each tree counts its own runs once
        assert_eq!(super::usage(&conn, "p1").unwrap().tree_used, 110);
        assert_eq!(super::usage(&conn, "c1").unwrap().tree_used, 110);
        assert_eq!(super::usage(&conn, "p2").unwrap().tree_used, 1020);
        assert_eq!(super::usage(&conn, "c2").unwrap().tree_used, 1020);
    }

    #[test]
    fn a_persons_run_in_a_reused_chat_between_tasks_is_billed_to_no_task() {
        let conn = Connection::open_in_memory().unwrap();
        db::init_db(&conn).unwrap();
        insert_run(&conn, &run_in("p1", "agent:lead", 100.0, 10)).unwrap();
        insert_run(&conn, &run_in("p2", "agent:lead", 700.0, 20)).unwrap();
        insert_run(&conn, &run_in("c1", "child:call-t1", 200.0, 100)).unwrap();
        // The person posted in the chat after the first task ended
        insert_run(&conn, &run_in("mine", "child:call-t1", 400.0, 5000)).unwrap();
        insert_run(&conn, &run_in("c2", "child:call-t1", 800.0, 1000)).unwrap();
        for (id, tokens) in [
            ("p1", 10),
            ("p2", 20),
            ("c1", 100),
            ("mine", 5000),
            ("c2", 1000),
        ] {
            conn.execute(
                "UPDATE runs SET input_tokens = ?2 WHERE id = ?1",
                params![id, tokens],
            )
            .unwrap();
        }
        task_row(&conn, "t1", "child:call-t1", "p1", 150);
        task_row(&conn, "t2", "child:call-t1", "p2", 750);
        conn.execute("UPDATE delegations SET ended_at = 300 WHERE id = 't1'", [])
            .unwrap();

        assert_eq!(tree_runs(&conn, "p1").unwrap(), ["p1", "c1"]);
        assert_eq!(tree_runs(&conn, "p2").unwrap(), ["p2", "c2"]);
        assert_eq!(super::usage(&conn, "p1").unwrap().tree_used, 110);
        assert_eq!(super::usage(&conn, "p2").unwrap().tree_used, 1020);
        // The person's own run is its own tree, not the older task's
        assert_eq!(tree_root(&conn, "mine").unwrap(), "mine");
        assert_eq!(super::usage(&conn, "mine").unwrap().tree_used, 5000);
    }

    #[test]
    fn the_reason_says_used_of_limit_and_the_cost_when_known() {
        assert_eq!(
            reason(BudgetScope::Run, 5_000_123, 5_000_000, None),
            "This run used 5,000,123 tokens of 5,000,000. Allow more, or stop it."
        );
        assert!(reason(BudgetScope::Tree, 10, 9, Some(1.234)).contains("(about $1.23)"));
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1000), "1,000");
    }
}
