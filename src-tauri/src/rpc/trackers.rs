//! Trackers the browser pilots refused without asking
//! (`services::pilots::trackers`): the run's Allow once / Always, and
//! removing an Always from Settings › Trust.

use crate::services::pilots::trackers;

super::commands! {
    /// Lets the agent reach a blocked tracker: for this run only, or always (the exact host, never its parent domain)
    fn allow_blocked_tracker(state, agent_id: String, run_id: String, host: String, always: bool) -> () => trackers::allow(&state, agent_id, run_id, host, always).await;
    /// The tracker is refused again from the agent's next request
    fn remove_tracker_grant(state, agent_id: String, host: String) -> () => trackers::remove(&state, agent_id, host).await;
}
