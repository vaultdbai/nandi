//! Re-detects the harness CLIs every 30 minutes and when the app window
//! gains focus (installs, upgrades, sign-ins happen outside Nandi);
//! `HarnessService::detect` emits `harness://health_changed` for whatever
//! changed. A re-detection starts a `--version` process only for an
//! executable that changed (`detection::VersionCache`), so it is cheap.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use super::HarnessService;
use crate::db::now_ms;

pub const INTERVAL: Duration = Duration::from_secs(30 * 60);
/// Focus changes closer together than this don't re-detect
const FOCUS_COOLDOWN: Duration = Duration::from_secs(60);

static LAST_FOCUS_CHECK: AtomicU64 = AtomicU64::new(0);

/// The main window gained focus: re-detect, at most once a minute
pub fn window_focused(service: &Arc<HarnessService>) {
    if !focus_check_due(now_ms() as u64) {
        return;
    }
    let service = service.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = service.detect().await {
            log::warn!("Harness check on focus failed: {e}");
        }
    });
}

/// True (and remembered) when `now_ms` is past the cooldown since the last
fn focus_check_due(now_ms: u64) -> bool {
    let last = LAST_FOCUS_CHECK.load(Ordering::Relaxed);
    let due = now_ms.saturating_sub(last) >= FOCUS_COOLDOWN.as_millis() as u64;
    if due {
        LAST_FOCUS_CHECK.store(now_ms, Ordering::Relaxed);
    }
    due
}

/// Runs until the service is dropped (the app shuts down)
pub async fn run(service: Weak<HarnessService>) {
    let mut ticker = tokio::time::interval(INTERVAL);
    // The first tick is immediate; startup already detected
    ticker.tick().await;
    loop {
        ticker.tick().await;
        let Some(service) = service.upgrade() else {
            return;
        };
        if let Err(e) = service.detect().await {
            log::warn!("Harness health check failed: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_focus_check_waits_out_its_cooldown() {
        LAST_FOCUS_CHECK.store(0, Ordering::Relaxed);
        assert!(focus_check_due(1_000_000));
        assert!(!focus_check_due(1_000_000 + 59_000));
        assert!(focus_check_due(1_000_000 + 60_000));
    }

    #[test]
    fn the_timer_is_thirty_minutes() {
        assert_eq!(INTERVAL, Duration::from_secs(1800));
    }
}
