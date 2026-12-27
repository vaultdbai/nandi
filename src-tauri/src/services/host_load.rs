//! How much work Nandi puts on the host: the processes it launches and
//! the route and spawn time of each model call.
//!
//! On a corporate laptop the endpoint security scans every process and
//! every file it loads, so the number of launches matters as much as their
//! size. `record_launch` counts them by kind and logs the last hour's
//! counts once an hour; the LLM audit entry carries `route` and
//! `spawn_ms` (`scope`, `note_route`, `note_spawn`).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::future::Future;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const WINDOW: Duration = Duration::from_secs(60 * 60);

/// Launch counts since the window started
static LAUNCHES: Mutex<Option<Window>> = Mutex::new(None);

struct Window {
    since: Instant,
    counts: BTreeMap<&'static str, u32>,
}

/// Counts one host process launch of `kind` (`llm-bridge`,
/// `harness-version`, `machine-probe`). Logs the closed hour's counts.
pub fn record_launch(kind: &'static str) {
    record_launch_at(kind, Instant::now(), WINDOW);
}

fn record_launch_at(kind: &'static str, now: Instant, window: Duration) {
    let mut guard = LAUNCHES.lock().unwrap_or_else(|e| e.into_inner());
    let current = guard.get_or_insert_with(|| Window::new(now));
    if let Some(closed) = current.record(kind, now, window) {
        log::info!("Host process launches in the last {closed}");
    }
}

impl Window {
    fn new(now: Instant) -> Self {
        Self {
            since: now,
            counts: BTreeMap::new(),
        }
    }

    /// Counts `kind`; when the window has run out, starts a new one first
    /// and returns the closed one's summary (`N min: kind=n, ...`)
    fn record(&mut self, kind: &'static str, now: Instant, window: Duration) -> Option<String> {
        let mut closed = None;
        let age = now.saturating_duration_since(self.since);
        if age >= window {
            if !self.counts.is_empty() {
                closed = Some(format!(
                    "{} min: {}",
                    age.as_secs() / 60,
                    summary(&self.counts)
                ));
            }
            self.since = now;
            self.counts.clear();
        }
        *self.counts.entry(kind).or_insert(0) += 1;
        closed
    }
}

fn summary(counts: &BTreeMap<&'static str, u32>) -> String {
    counts
        .iter()
        .map(|(kind, n)| format!("{kind}={n}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// What one model call did, for its audit entry
#[derive(Debug, Clone, PartialEq)]
pub struct CallNote {
    /// `http` (a direct provider request) or `cli` (the `claude` bridge)
    pub route: &'static str,
    /// Time to start the bridge and have it ready, on the `cli` route
    pub spawn_ms: Option<u64>,
}

impl Default for CallNote {
    fn default() -> Self {
        Self {
            route: "http",
            spawn_ms: None,
        }
    }
}

tokio::task_local! {
    static NOTE: RefCell<CallNote>;
}

/// Runs `call` and returns its result with what it noted
pub async fn scope<T>(call: impl Future<Output = T>) -> (T, CallNote) {
    NOTE.scope(RefCell::new(CallNote::default()), async {
        let result = call.await;
        let note = NOTE.with(|n| n.borrow().clone());
        (result, note)
    })
    .await
}

/// Says which route the current call took (no-op outside `scope`)
pub fn note_route(route: &'static str) {
    let _ = NOTE.try_with(|n| n.borrow_mut().route = route);
}

/// Says how long the bridge took to be ready (no-op outside `scope`)
pub fn note_spawn(elapsed: Duration) {
    let _ = NOTE.try_with(|n| n.borrow_mut().spawn_ms = Some(elapsed.as_millis() as u64));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_call_notes_its_route_and_spawn_time() {
        let (value, note) = scope(async {
            note_route("cli");
            note_spawn(Duration::from_millis(1500));
            7
        })
        .await;
        assert_eq!(value, 7);
        assert_eq!(
            note,
            CallNote {
                route: "cli",
                spawn_ms: Some(1500)
            }
        );
    }

    #[tokio::test]
    async fn a_call_that_notes_nothing_is_http() {
        let (_, note) = scope(async {}).await;
        assert_eq!(note, CallNote::default());
        assert_eq!(note.route, "http");
    }

    #[test]
    fn noting_outside_a_scope_is_harmless() {
        note_route("cli");
        note_spawn(Duration::from_millis(1));
    }

    #[test]
    fn launches_are_counted_by_kind_and_the_window_rolls() {
        let start = Instant::now();
        let hour = Duration::from_secs(3600);
        let mut window = Window::new(start);
        assert_eq!(window.record("a", start, hour), None);
        assert_eq!(window.record("a", start, hour), None);
        assert_eq!(window.record("b", start, hour), None);
        assert_eq!(window.counts.get("a"), Some(&2));
        assert_eq!(window.counts.get("b"), Some(&1));
        assert_eq!(
            window.record("b", start + hour, hour).as_deref(),
            Some("60 min: a=2, b=1")
        );
        assert_eq!(window.counts.get("a"), None);
        assert_eq!(window.counts.get("b"), Some(&1));
    }
}
