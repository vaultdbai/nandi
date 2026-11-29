//! Trackers the browser pilots refuse quietly (`browser` and
//! `browser-headless`). Container tools and other egress aren't covered.
//!
//! ```text
//! a host the page or the agent wanted, refused by the proxy
//!   in the agent's allowed sites (or allowed by the person) ─▶ open, as before
//!   past a policy's ceiling                                  ─▶ refused, as before
//!   it or a parent domain is on the tracker list             ─▶ refused, no card,
//!        recorded in the run (`agent://trackers_blocked`)
//!   otherwise                                                ─▶ asks, as before
//!
//! the run's "N trackers blocked" line
//!   Allow once ─▶ this run only, in memory (`sites::allow_for_run`)
//!   Always     ─▶ a grant for this agent (`browser_tracker_grants`, state.db),
//!                 listed in Settings › Trust and removable there
//! ```
//!
//! The list (`domain::trackers`) only refuses: nothing on it ever lets an
//! agent reach a site. A grant covers the exact host the person allowed,
//! never its parent domain or its other subdomains, and only a host on the
//! list can be granted here. A policy's ceiling still holds over a grant.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::sites;
use crate::db::{self, Db};
use crate::services::egress::capabilities::{Capabilities, HostRule};
use crate::services::events::{EventBus, NandiEvent};
use crate::services::inbox::audit::{self, Decided};
use crate::services::repo_store::RepoStore;
use crate::services::AppState;

/// The decisions file's kind for a tracker allowed or no longer allowed
pub const RECORD_KIND: &str = "tracker";

/// Trackers refused to one call of an agent's browser: one run record entry
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TrackersBlocked {
    pub agent_id: String,
    pub hosts: Vec<String>,
}

impl NandiEvent for TrackersBlocked {
    const NAME: &'static str = "agent://trackers_blocked";
}

/// A blocked tracker the person allowed, once or always
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TrackerAllowed {
    pub agent_id: String,
    pub host: String,
    pub always: bool,
}

impl NandiEvent for TrackerAllowed {
    const NAME: &'static str = "agent://tracker_allowed";
}

/// "Always allow `agent` to reach `host`", as Settings › Trust lists it
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TrackerGrant {
    pub agent_id: String,
    pub host: String,
    #[specta(type = f64)]
    pub granted_at: i64,
}

/// Whether `host` (or a parent domain) is on the tracker list in use (the
/// last good signed one, else the shipped copy: `tracker_updates`)
pub fn is_listed(host: &str) -> bool {
    super::tracker_updates::current().is_tracker(host)
}

/// Splits hosts a page couldn't reach into `(to ask about, trackers)`
pub fn split(hosts: Vec<String>) -> (Vec<String>, Vec<String>) {
    hosts.into_iter().partition(|host| !is_listed(host))
}

// ---------------------------------------------------------------------------
// Blocked in a call, waiting for the run record
// ---------------------------------------------------------------------------

/// Browser identity → trackers refused in its last call, until the
/// orchestrator records them in the run ([`take_blocked`])
static BLOCKED: LazyLock<Mutex<HashMap<String, Vec<String>>>> = LazyLock::new(Default::default);

/// Notes that `identity`'s call had `hosts` refused as trackers
pub fn note_blocked(identity: &str, hosts: &[String]) {
    if hosts.is_empty() {
        return;
    }
    let mut all = BLOCKED.lock().unwrap_or_else(|e| e.into_inner());
    let list = all.entry(identity.to_string()).or_default();
    for host in hosts {
        if !list.contains(host) {
            list.push(host.clone());
        }
    }
}

/// The trackers `identity`'s last call had refused, taken once
pub fn take_blocked(identity: &str) -> Vec<String> {
    BLOCKED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(identity)
        .unwrap_or_default()
}

/// Records the trackers the call just refused to `agent`'s `pilot` browser
/// in `run_id`'s record. Nothing to record: nothing written.
pub async fn record_blocked(bus: &EventBus, run_id: &str, agent: &str, pilot: &str) {
    let hosts = take_blocked(&super::browser::identity(pilot, agent));
    record_hosts(bus, run_id, agent, hosts).await;
}

/// Records `hosts` as trackers refused to `agent` in `run_id`
pub async fn record_hosts(bus: &EventBus, run_id: &str, agent: &str, hosts: Vec<String>) {
    if hosts.is_empty() {
        return;
    }
    let event = TrackersBlocked {
        agent_id: agent.to_string(),
        hosts,
    };
    if let Err(e) = bus.record(run_id, event).await {
        log::warn!("Couldn't record the trackers blocked in run {run_id}: {e}");
    }
}

// ---------------------------------------------------------------------------
// Grants
// ---------------------------------------------------------------------------

/// `capabilities` plus the trackers `agent` is always allowed, each only
/// while every applying policy still admits it. A database it can't read
/// adds nothing: the tracker stays refused.
pub fn with_grants(
    db: &Db,
    store: &RepoStore,
    agent: &str,
    mut capabilities: Capabilities,
) -> Capabilities {
    let hosts = db
        .conn()
        .and_then(|conn| granted_hosts(&conn, agent).map_err(|e| e.to_string()))
        .unwrap_or_else(|e| {
            log::warn!("Couldn't read the trackers '{agent}' may reach: {e}");
            Vec::new()
        });
    // A row can only reopen a listed tracker: a row naming any other host
    // (written outside `allow`) never widens what the agent reaches
    for host in hosts.into_iter().filter(|host| is_listed(host)) {
        if crate::services::policies::admits_hosts(store, agent, std::slice::from_ref(&host)) {
            capabilities.network.allow.push(HostRule {
                host,
                methods: Vec::new(),
            });
        }
    }
    capabilities
}

/// The host as kept: an exact, public host name on the tracker list
fn tracker_host(host: &str) -> Result<String, String> {
    let site = sites::askable(&format!("https://{}/", host.trim()))
        .ok_or_else(|| format!("'{}' isn't a site name", host.trim()))?;
    if !is_listed(&site.host) {
        return Err(format!(
            "{} isn't on the tracker list, so it is asked about like any other site",
            site.host
        ));
    }
    Ok(site.host)
}

/// The person's Allow on a blocked tracker: for `run_id` only (in memory,
/// gone when the run ends), or always for `agent` (a grant in state.db).
/// Covers the exact host, never its parent domain.
pub async fn allow(
    state: &AppState,
    agent: String,
    run_id: String,
    host: String,
    always: bool,
) -> Result<(), String> {
    let host = tracker_host(&host)?;
    state.store().require_agent(&agent)?;
    if !crate::services::policies::admits_hosts(state.store(), &agent, std::slice::from_ref(&host))
    {
        return Err(format!(
            "A policy keeps this agent off {host}, so it can't be allowed"
        ));
    }
    let id = run_id.clone();
    let run = state
        .db()
        .call(move |conn| db::get_run(conn, &id))
        .await?
        .filter(|run| run.agent_id == agent);
    if always {
        let (a, h, now) = (agent.clone(), host.clone(), db::now_ms());
        state
            .db()
            .call(move |conn| grant(conn, &a, &h, now))
            .await?;
        audit::record(
            state,
            Decided::new(RECORD_KIND, &host, "always allowed")
                .subject(format!("agent '{agent}' may reach the tracker {host}")),
        );
    } else {
        // Once lasts until the run ends: an ended run can't take it back
        if run.as_ref().is_none_or(|run| run.status.is_finished()) {
            return Err(
                "This run has ended. Choose Always, or allow it when the agent runs again"
                    .to_string(),
            );
        }
        sites::allow_for_run(&agent, &run_id, std::slice::from_ref(&host));
        audit::record(
            state,
            Decided::new(RECORD_KIND, &host, "allowed once").subject(format!(
                "agent '{agent}' may reach the tracker {host} in run {run_id}"
            )),
        );
    }
    if run.is_some() {
        let event = TrackerAllowed {
            agent_id: agent,
            host,
            always,
        };
        if let Err(e) = state.bus().record(&run_id, event).await {
            log::warn!("Couldn't record the allowed tracker in run {run_id}: {e}");
        }
    }
    Ok(())
}

/// Removes an "Always": the tracker is refused again from the next request
pub async fn remove(state: &AppState, agent: String, host: String) -> Result<(), String> {
    let (a, h) = (agent.clone(), host.clone());
    let removed = state.db().call(move |conn| ungrant(conn, &a, &h)).await?;
    if !removed {
        return Err(format!("'{agent}' isn't always allowed to reach {host}"));
    }
    audit::record(
        state,
        Decided::new(RECORD_KIND, &host, "no longer allowed").subject(format!(
            "agent '{agent}' is refused the tracker {host} again"
        )),
    );
    Ok(())
}

/// Every tracker always allowed, for Settings › Trust
pub async fn granted(state: &AppState) -> Result<Vec<TrackerGrant>, String> {
    state.db().call(|conn| all_grants(conn)).await
}

fn grant(conn: &Connection, agent: &str, host: &str, now: i64) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO browser_tracker_grants (agent_id, host, granted_at) VALUES (?1, ?2, ?3)
         ON CONFLICT (agent_id, host) DO NOTHING",
        params![agent, host, now],
    )?;
    Ok(())
}

fn ungrant(conn: &Connection, agent: &str, host: &str) -> rusqlite::Result<bool> {
    let removed = conn.execute(
        "DELETE FROM browser_tracker_grants WHERE agent_id = ?1 AND host = ?2",
        params![agent, host],
    )?;
    Ok(removed > 0)
}

/// The trackers `agent` is always allowed
pub fn granted_hosts(conn: &Connection, agent: &str) -> rusqlite::Result<Vec<String>> {
    let mut stmt =
        conn.prepare("SELECT host FROM browser_tracker_grants WHERE agent_id = ?1 ORDER BY host")?;
    let hosts = stmt
        .query_map([agent], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    Ok(hosts)
}

fn all_grants(conn: &Connection) -> rusqlite::Result<Vec<TrackerGrant>> {
    let mut stmt = conn.prepare(
        "SELECT agent_id, host, granted_at FROM browser_tracker_grants ORDER BY agent_id, host",
    )?;
    let grants = stmt
        .query_map([], |row| {
            Ok(TrackerGrant {
                agent_id: row.get(0)?,
                host: row.get(1)?,
                granted_at: row.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(grants)
}
