//! Global run commands (Tauri adapter for `services::runs`).

use crate::model::RunSummary;
use crate::services::run_replay::{self, store::ReplayLinks, ReplayRequest};
use crate::services::runs::{DateRange, RunFilters, RunPage, RunStats};
use crate::services::{run_retry, runs};

super::commands! {
    /// Runs across every agent, newest first
    fn list_all_runs(state, filters: RunFilters, limit: u32, offset: u32) -> RunPage => runs::list_all_runs(state.db(), filters, limit, offset).await;

    fn get_run_stats(state, range: DateRange) -> RunStats => runs::get_run_stats(state.db(), range).await;

    /// The runs other local agents did for this run (its delegations), oldest first
    fn list_delegated_runs(state, run_id: String) -> Vec<RunSummary> => runs::list_delegated_runs(state.db(), run_id).await;

    /// Every running or approval-blocked run and those ended in the last hour, newest first (Ask's Live chats)
    fn list_live_runs(state) -> Vec<RunSummary> => runs::list_live_runs(state.db()).await;

    /// Tries a failed run again now, whatever its attempt (the Inbox's
    /// Retry); returns the new run's ID
    fn retry_run(state, run_id: String) -> String => run_retry::retry_run(&state, run_id).await;

    /// Runs a finished run again from one of its steps, with an optional
    /// changed instruction or model; returns the new run's ID
    fn replay_run(state, request: ReplayRequest) -> String => run_replay::replay_run(&state, request).await;

    /// The run this one replays, and the runs that replay it
    fn get_replay_links(state, run_id: String) -> ReplayLinks => run_replay::replay_links(state.db(), run_id).await;
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use crate::services::AppState;

    async fn call(name: &str, args: Value) -> Result<Value, String> {
        let state = AppState::for_tests(vec![]);
        let result = crate::rpc::call(state.clone(), name, args).await.unwrap();
        state.shutdown();
        result
    }

    #[tokio::test]
    async fn list_all_runs_takes_filters_and_paging() {
        let filters = json!({
            "status": "failed", "sourceType": "trigger", "agentId": "writer", "search": "x",
            "dateFrom": 0, "dateTo": 1_700_000_000_000_i64,
        });
        let page = json!({ "filters": filters, "limit": 5, "offset": 0 });
        assert_eq!(
            call("list_all_runs", page).await,
            Ok(json!({ "rows": [], "total": 0 }))
        );

        let bogus = json!({ "filters": { "status": "bogus" }, "limit": 5, "offset": 0 });
        assert!(call("list_all_runs", bogus)
            .await
            .unwrap_err()
            .contains("bogus"));
    }

    #[tokio::test]
    async fn get_run_stats_checks_the_range() {
        let stats = call(
            "get_run_stats",
            json!({ "range": { "from": 0, "to": 1_700_000_000_000_i64 } }),
        )
        .await
        .unwrap();
        assert_eq!(stats["totalRuns"], 0);

        let backwards = json!({ "range": { "from": 2, "to": 1 } });
        assert!(call("get_run_stats", backwards).await.is_err());
    }
}
