//! Trackers refused without a card: what is blocked, what Allow once and
//! Always let through, and what the run record keeps.

use super::sites;
use super::trackers::{self, TrackersBlocked};
use crate::db;
use crate::services::egress::capabilities::Capabilities;
use crate::services::events::NandiEvent;
use crate::services::lock_box::tests::{state_with_agent, AGENT};
use crate::services::AppState;

/// A run of `AGENT` in `status`
async fn add_run(state: &AppState, id: &'static str, status: &'static str) {
    state
        .db()
        .call(move |conn| {
            let conversation = db::ensure_agent_conversation(conn, AGENT)?;
            conn.execute(
                "INSERT INTO runs (id, agent_id, conversation_id, started_at, status, input)
                 VALUES (?1, ?2, ?3, 0, ?4, 'read the news')",
                rusqlite::params![id, AGENT, conversation, status],
            )?;
            Ok(())
        })
        .await
        .unwrap();
}

fn reaches(state: &AppState, host: &str) -> bool {
    trackers::with_grants(
        state.db(),
        state.store(),
        AGENT,
        sites::with_run_sites(AGENT, Capabilities::default()),
    )
    .allows_tunnel(host, 443)
}

async fn kept(state: &AppState) -> Vec<String> {
    state
        .db()
        .call(|conn| trackers::granted_hosts(conn, AGENT))
        .await
        .unwrap()
}

#[test]
fn trackers_are_split_from_the_hosts_to_ask_about() {
    let (ask, blocked) = trackers::split(vec![
        "fonts.example.org".into(),
        "ad.doubleclick.net".into(),
        "notdoubleclick.net".into(),
    ]);
    assert_eq!(ask, ["fonts.example.org", "notdoubleclick.net"]);
    assert_eq!(blocked, ["ad.doubleclick.net"]);
}

#[test]
fn a_call_s_blocked_trackers_are_taken_once() {
    let identity = "browser:trackers-taken";
    trackers::note_blocked(identity, &["ad.doubleclick.net".into()]);
    trackers::note_blocked(
        identity,
        &["ad.doubleclick.net".into(), "doubleclick.net".into()],
    );
    assert_eq!(
        trackers::take_blocked(identity),
        ["ad.doubleclick.net", "doubleclick.net"]
    );
    assert!(trackers::take_blocked(identity).is_empty());
}

#[tokio::test]
async fn blocked_trackers_go_on_the_run_record() {
    let state = state_with_agent();
    add_run(&state, "r-record", "running").await;
    let identity = super::browser::identity("browser", AGENT);
    trackers::note_blocked(&identity, &["ad.doubleclick.net".into()]);
    trackers::record_blocked(state.bus(), "r-record", AGENT, "browser").await;
    // Nothing more to record: nothing written
    trackers::record_blocked(state.bus(), "r-record", AGENT, "browser").await;

    let events = state
        .db()
        .call(|conn| {
            let mut stmt =
                conn.prepare("SELECT kind, payload FROM run_events WHERE run_id = 'r-record'")?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
        .unwrap();
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0].0, TrackersBlocked::NAME);
    let blocked: TrackersBlocked = serde_json::from_str(&events[0].1).unwrap();
    assert_eq!(blocked.hosts, ["ad.doubleclick.net"]);
    assert_eq!(blocked.agent_id, AGENT);
    state.shutdown();
}

#[tokio::test]
async fn allow_once_lasts_for_the_run_and_is_never_kept() {
    // Its own host: what is allowed once is kept in memory for the agent
    let state = state_with_agent();
    add_run(&state, "r-once", "running").await;
    assert!(!reaches(&state, "pixel.doubleclick.net"));

    trackers::allow(
        &state,
        AGENT.into(),
        "r-once".into(),
        "pixel.doubleclick.net".into(),
        false,
    )
    .await
    .unwrap();
    assert!(reaches(&state, "pixel.doubleclick.net"));
    // The exact host only: never its parent domain or a sibling
    assert!(!reaches(&state, "doubleclick.net"));
    assert!(!reaches(&state, "stats.doubleclick.net"));
    assert!(kept(&state).await.is_empty(), "nothing saved");

    sites::end_run("r-once");
    assert!(!reaches(&state, "pixel.doubleclick.net"));
    state.shutdown();
}

#[tokio::test]
async fn allow_once_needs_a_run_still_going() {
    let state = state_with_agent();
    add_run(&state, "r-done", "completed").await;
    let ended = trackers::allow(
        &state,
        AGENT.into(),
        "r-done".into(),
        "ad.doubleclick.net".into(),
        false,
    )
    .await
    .unwrap_err();
    assert!(ended.contains("ended"), "{ended}");
    // Not this agent's run
    add_run(&state, "r-other", "running").await;
    assert!(trackers::allow(
        &state,
        "reviewer".into(),
        "r-other".into(),
        "ad.doubleclick.net".into(),
        false,
    )
    .await
    .is_err());
    assert!(!reaches(&state, "ad.doubleclick.net"));
    state.shutdown();
}

#[tokio::test]
async fn always_is_kept_for_the_agent_and_removable() {
    let state = state_with_agent();
    add_run(&state, "r-always", "completed").await;
    trackers::allow(
        &state,
        AGENT.into(),
        "r-always".into(),
        "AD.DoubleClick.net".into(),
        true,
    )
    .await
    .unwrap();
    assert_eq!(kept(&state).await, ["ad.doubleclick.net"]);
    assert!(reaches(&state, "ad.doubleclick.net"));
    assert!(!reaches(&state, "doubleclick.net"));
    assert!(!reaches(&state, "x.ad.doubleclick.net"));
    // Another agent isn't covered
    let other = trackers::with_grants(
        state.db(),
        state.store(),
        "reviewer",
        Capabilities::default(),
    );
    assert!(!other.allows_tunnel("ad.doubleclick.net", 443));
    // The run's record says who allowed what
    let kinds = state
        .db()
        .call(|conn| {
            let mut stmt = conn.prepare("SELECT kind FROM run_events WHERE run_id = 'r-always'")?;
            let rows = stmt
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
        .unwrap();
    assert_eq!(kinds, [trackers::TrackerAllowed::NAME]);

    trackers::remove(&state, AGENT.into(), "ad.doubleclick.net".into())
        .await
        .unwrap();
    assert!(kept(&state).await.is_empty());
    assert!(!reaches(&state, "ad.doubleclick.net"));
    assert!(
        trackers::remove(&state, AGENT.into(), "ad.doubleclick.net".into())
            .await
            .is_err()
    );
    state.shutdown();
}

#[tokio::test]
async fn only_a_listed_tracker_can_be_allowed_here() {
    let state = state_with_agent();
    add_run(&state, "r-only", "running").await;
    for host in [
        "example.com",
        "notdoubleclick.net",
        "127.0.0.1",
        "localhost",
        "",
    ] {
        let refused =
            trackers::allow(&state, AGENT.into(), "r-only".into(), host.into(), true).await;
        assert!(refused.is_err(), "{host}");
        assert!(!reaches(&state, host), "{host}");
    }
    assert!(kept(&state).await.is_empty());
    state.shutdown();
}

#[tokio::test]
async fn a_row_naming_a_site_off_the_list_never_opens_it() {
    let state = state_with_agent();
    state
        .db()
        .call(|conn| {
            for host in ["example.com", "*.example.com"] {
                conn.execute(
                    "INSERT INTO browser_tracker_grants (agent_id, host, granted_at) VALUES (?1, ?2, 0)",
                    rusqlite::params![AGENT, host],
                )?;
            }
            Ok(())
        })
        .await
        .unwrap();
    assert!(!reaches(&state, "example.com"));
    assert!(!reaches(&state, "www.example.com"));
    state.shutdown();
}
