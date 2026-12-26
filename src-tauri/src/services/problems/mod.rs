//! Problems: what went wrong on this computer that the user can fix or
//! should know about (Docker is off, an image didn't download, a network
//! wasn't created, a port is taken). One in-memory record, rebuilt each
//! start, keyed by `source + code`. Home lists it, Nandi reads it, and
//! each problem points to a help topic when the fix is known.
//!
//! A step reports its failure ([`report`]) and clears it when it later
//! works ([`clear_source`]). Reporting never changes what the step
//! returns: it is a record, not control flow. The record is written first
//! and `problems://changed` follows, carrying the whole list.
//!
//! Relay trouble is not a problem. An unreachable relay is a calm "not
//! connected" state (see `services/relay/unavailable.rs`).

mod codes;
pub(crate) mod suggestions;
#[cfg(test)]
mod tests;
pub mod tool;

use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock};

use serde::{Deserialize, Serialize};
use specta::Type;

pub use codes::{ProblemCode, RetryAction};

use crate::services::events::{self, EventBus, NandiEvent};
use crate::services::AppState;

/// One thing that went wrong
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Problem {
    /// `source:code`, stable while the problem lasts
    pub id: String,
    /// The step that failed, e.g. `image:runtime` or `network:agents`
    pub source: String,
    pub code: ProblemCode,
    /// What the step said, with secrets removed
    pub message: String,
    /// The help topic that says how to fix it (`help.topics.<id>`)
    pub help_topic: Option<String>,
    /// What Try again runs, when the step can be repeated
    pub retry: Option<RetryAction>,
    /// Epoch milliseconds
    pub first_seen: f64,
    pub last_seen: f64,
}

/// `problems://changed`: the problems now, newest first
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ProblemsChanged {
    pub problems: Vec<Problem>,
}

impl NandiEvent for ProblemsChanged {
    const NAME: &'static str = "problems://changed";
}

/// A failure to record
#[derive(Debug, Clone)]
pub struct Report {
    source: String,
    code: ProblemCode,
    message: String,
    retry: Option<RetryAction>,
}

impl Report {
    /// `source` is the step, `code` what it was doing; the message may pick
    /// a more specific code
    pub fn new(source: impl Into<String>, code: ProblemCode, message: impl AsRef<str>) -> Self {
        let message = crate::audit::redact_text(message.as_ref());
        Self {
            source: source.into(),
            code: ProblemCode::from_message(code, &message),
            message,
            retry: None,
        }
    }

    pub fn retry(mut self, action: RetryAction) -> Self {
        self.retry = Some(action);
        self
    }
}

/// The record. Use [`global`] in the app; tests make their own.
#[derive(Default)]
pub struct Problems {
    entries: Mutex<Vec<Problem>>,
    bus: OnceLock<EventBus>,
}

impl Problems {
    pub fn new() -> Self {
        Self::default()
    }

    /// Where changes are announced; set once
    pub fn attach(&self, bus: &EventBus) {
        let _ = self.bus.set(bus.clone());
    }

    fn entries(&self) -> MutexGuard<'_, Vec<Problem>> {
        self.entries.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The problems now, newest first
    pub fn list(&self) -> Vec<Problem> {
        let mut problems = self.entries().clone();
        problems.sort_by(|a, b| b.last_seen.total_cmp(&a.last_seen));
        problems
    }

    /// Records `report`. The same problem again only moves its last-seen
    /// time (and announces itself when its words changed).
    pub fn report(&self, report: Report) {
        let now = crate::db::now_ms() as f64;
        let id = format!("{}:{:?}", report.source, report.code);
        let changed = {
            let mut entries = self.entries();
            match entries.iter_mut().find(|p| p.id == id) {
                Some(known) => {
                    let changed = known.message != report.message || known.retry != report.retry;
                    known.message = report.message;
                    known.retry = report.retry;
                    known.last_seen = now;
                    changed
                }
                None => {
                    entries.push(Problem {
                        id,
                        source: report.source,
                        code: report.code,
                        message: report.message,
                        help_topic: report.code.help_topic().map(str::to_string),
                        retry: report.retry,
                        first_seen: now,
                        last_seen: now,
                    });
                    true
                }
            }
        };
        if changed {
            self.announce();
        }
    }

    /// Reports `report` unless a problem already says the same words (the
    /// same failure came up through a step that reported it first)
    pub fn report_unless_known(&self, report: Report) {
        let known = self.entries().iter().any(|p| p.message == report.message);
        if !known {
            self.report(report);
        }
    }

    /// The step `source` worked: every problem it had is over
    pub fn clear_source(&self, source: &str) {
        self.remove(|p| p.source == source);
    }

    /// Every problem whose source starts with `prefix` and isn't in `keep`
    /// is over (its step no longer exists, e.g. a deleted trigger)
    pub fn keep_only(&self, prefix: &str, keep: &[String]) {
        self.remove(|p| p.source.starts_with(prefix) && !keep.contains(&p.source));
    }

    /// The user dismissed `id`; whether it was there. It comes back if the
    /// step fails again.
    pub fn dismiss(&self, id: &str) -> bool {
        self.remove(|p| p.id == id)
    }

    /// The problem `id`, if it's still there
    pub fn get(&self, id: &str) -> Option<Problem> {
        self.entries().iter().find(|p| p.id == id).cloned()
    }

    fn remove(&self, matches: impl Fn(&Problem) -> bool) -> bool {
        let removed = {
            let mut entries = self.entries();
            let before = entries.len();
            entries.retain(|p| !matches(p));
            entries.len() != before
        };
        if removed {
            self.announce();
        }
        removed
    }

    fn announce(&self) {
        if let Some(bus) = self.bus.get() {
            events::emit(
                bus,
                &ProblemsChanged {
                    problems: self.list(),
                },
            );
        }
    }
}

/// The app's record, for steps that run without an `AppState`
pub fn global() -> &'static Problems {
    static GLOBAL: LazyLock<Problems> = LazyLock::new(Problems::new);
    &GLOBAL
}

/// Lets the app's record announce its changes; call once at startup
pub fn init(bus: &EventBus) {
    global().attach(bus);
}

/// Records a failure in the app's record
pub fn report(report: Report) {
    global().report(report);
}

/// Records a failure unless a problem already says the same
pub fn report_unless_known(report: Report) {
    global().report_unless_known(report);
}

/// The step `source` worked
pub fn clear_source(source: &str) {
    global().clear_source(source);
}

/// Every problem from a step starting with `prefix` that isn't in `keep`
/// is over
pub fn keep_only(prefix: &str, keep: &[String]) {
    global().keep_only(prefix, keep);
}

/// Every problem now, newest first
pub fn list() -> Vec<Problem> {
    global().list()
}

/// Dismisses a problem the user doesn't want to see
pub fn dismiss(id: &str) -> Result<(), String> {
    if global().dismiss(id) {
        Ok(())
    } else {
        Err("That problem is already gone.".to_string())
    }
}

/// Runs the failed step of problem `id` again. The step reports its own
/// result: a success clears the problem, a failure updates it.
pub async fn retry(state: &AppState, id: &str) -> Result<(), String> {
    let problem = global()
        .get(id)
        .ok_or_else(|| "That problem is already gone.".to_string())?;
    let action = problem
        .retry
        .ok_or_else(|| "Nothing to try again for this one.".to_string())?;
    match action {
        RetryAction::PullImage { image } => crate::services::images::start_download(state, image),
        RetryAction::BuildImage { image } => crate::services::images::start_build(state, image),
        RetryAction::AgentNetwork => crate::services::egress::relay::ensure_agent_network().await,
        RetryAction::HarnessNetwork => crate::services::harness::gateway::ensure_network().await,
        RetryAction::InstallHeadlessBrowser => {
            crate::services::pilots::install_pilot(
                state,
                crate::services::pilots::browser::HEADLESS,
            )
            .await
        }
    }
}
