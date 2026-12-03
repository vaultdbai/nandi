//! Problems (Tauri adapter for `services::problems`).

use crate::services::problems::{self, Problem};

super::commands! {
    /// What went wrong on this computer, newest first. Live on
    /// `problems://changed`
    fn list_problems() -> Vec<Problem> => Ok(problems::list());

    /// Dismisses a problem; it comes back if the step fails again
    fn dismiss_problem(id: String) -> () => problems::dismiss(&id);

    /// Runs the failed step again (a download, a network)
    fn retry_problem(state, id: String) -> () => problems::retry(&state, &id).await;
}
