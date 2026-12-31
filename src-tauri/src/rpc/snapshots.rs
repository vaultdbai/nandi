//! Snapshot commands (`services::snapshots`). Opening a run's file is
//! desktop-only: `desktop::run_files`.

use crate::model::{ChatSummary, StudioConversationSummary, WorkflowSummary};
use crate::services::run_plan::RunPlan;
use crate::services::snapshots::{
    self, AgentSnapshot, ConversationSnapshot, DashboardSnapshot, RunDetail,
};

super::commands! {
    fn get_agent_snapshot(state, agent_id: String) -> AgentSnapshot => snapshots::get_agent_snapshot(&state, agent_id).await;

    fn get_conversation(state, conversation_id: String) -> ConversationSnapshot => snapshots::get_conversation(&state, conversation_id).await;

    /// The person's chats with every agent, latest first (the Nandi home)
    fn list_chats(state) -> Vec<ChatSummary> => snapshots::list_chats(&state).await;

    fn get_studio_conversations(state) -> Vec<StudioConversationSummary> => snapshots::get_studio_conversations(&state).await;

    fn get_workflows(state) -> Vec<WorkflowSummary> => snapshots::get_workflows(&state).await;

    fn get_run_detail(state, run_id: String) -> RunDetail => snapshots::get_run_detail(&state, run_id).await;

    /// The conversation a run belongs to, whichever it is (Ask's Live chats)
    fn get_run_conversation(state, run_id: String) -> ConversationSnapshot => snapshots::get_run_conversation(&state, run_id).await;

    /// The run's plan (its checklist card), if it has one
    fn get_run_plan(state, run_id: String) -> Option<RunPlan> => snapshots::get_run_plan(&state, run_id).await;

    /// One of the run's screenshots as a `data:` URL (a plan card thumbnail)
    fn get_run_screenshot(state, run_id: String, path: String) -> Option<String> => snapshots::run_screenshot(&state, run_id, path).await;

    /// The host path of a file a run touched, if it exists
    fn resolve_run_file(state, run_id: String, path: String) -> Option<String> => snapshots::run_file_path(&state, run_id, path).await;

    /// The files in a run's own folder (`runs/<run id>/` in its work folder),
    /// when the run is `agent_id`'s
    fn list_run_files(state, run_id: String, agent_id: String) -> crate::services::run_outputs::RunOutputs => crate::services::run_outputs::list(&state, run_id, agent_id).await;

    /// The pages-route address of a run's web page or SVG, to open in its
    /// agent's browser
    fn run_file_page_url(agent_id: String, run_id: String, name: String) -> Option<String> => Ok(crate::services::run_outputs::page_url(&agent_id, &run_id, &name));

    /// `day_start`: local midnight (ms), for "Runs Today"
    fn get_dashboard_snapshot(state, day_start: f64) -> DashboardSnapshot => snapshots::get_dashboard_snapshot(&state, day_start).await;
}
