//! The Lock box: logins, keys, tokens, SSH keys and notes. Agents can use
//! an API key or a token but never see it.
//!
//! ```text
//! Settings › Lock box ─▶ set up its password (`vault`), unlock it for a time
//!                      ─▶ add an entry: the value, sealed with the box key,
//!                         goes into the OS keychain (`nandi.lockbox.<id>`);
//!                         state.db keeps the fields and rules (`entries`)
//!
//! agent ─▶ POST /fetch { url, key: "<name>" } ─▶ egress proxy ─▶ release():
//!   known key?                     no ─▶ refused
//!   agent allowed?                 no ─▶ refused, on the record
//!   https to a bound host on 443?  no ─▶ refused, on the record
//!   a header to put it in?         no ─▶ refused
//!   the box set up and unlocked?   no ─▶ refused: "Unlock the Lock box"
//!   lock level  Open    ─▶ released
//!               Ask     ─▶ approval card (key, agent, host), waits: yes ─▶ released
//!               Locked  ─▶ unlocked now? ─▶ released
//!                          else the OS prompt (Windows Hello) ─▶ unlocked for its time
//!                          no OS prompt here ─▶ Ask each time, and says so
//!   ─▶ the record (`inbox::audit`): key, agent, run, host, lock, who
//! ```
//!
//! The rules are enforced here, in code, at release time: never in a
//! prompt. The value is read from the keychain only after every rule
//! passed, opened with the box key, and only the proxy holds it, for that
//! one request. It never
//! goes into a log, a run record, the gold copy, the relay, a backup or an
//! error message.

pub mod approvals;
pub mod entries;
pub mod second_step;
pub mod sign_in;
mod store;
pub mod unlock;
pub mod vault;

#[cfg(test)]
mod second_step_tests;
#[cfg(test)]
mod sign_in_tests;
#[cfg(test)]
pub(crate) mod tests;
#[cfg(test)]
mod vault_tests;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use reqwest::Url;
use serde::Serialize;
use specta::Type;

use crate::db;
use crate::services::domain::lock_box::{
    self as rules, Destination, EntryKind, KeyAuth, KeyHeader, KeyRules, LockLevel,
};
use crate::services::domain::lock_box_vault::{self as crypto, BoxKey, SealedKind};
use crate::services::inbox::audit::{self, Decided};
use crate::services::AppState;
use zeroize::Zeroizing;

use unlock::{SystemUnlock, UnlockOutcome};

/// The keychain entry of an entry: `nandi.lockbox.<id>`
const KEYCHAIN_PREFIX: &str = "nandi.lockbox.";
/// The synthetic tool of a key release's approval card
pub const KEY_TOOL: &str = "lock_box_key";
/// The decision record's kind for a release
pub const RECORD_KIND: &str = "keyRelease";
/// How long a request waits for an Ask each time card
const ASK_WAIT: Duration = Duration::from_secs(10 * 60);
/// Who released an Open key
const OPEN_RULE: &str = "Lock box rule (open)";
/// Who refused a release the rules don't allow
const RULES: &str = "Lock box rules";

fn keychain_entry(id: &str) -> String {
    format!("{KEYCHAIN_PREFIX}{id}")
}

/// A Locked key's open unlock
#[derive(Debug, Clone)]
struct Unlocked {
    until: i64,
    /// `Dev Chechi with Windows Hello`
    by: String,
}

/// The box key while the box is unlocked
struct OpenBox {
    key: BoxKey,
    until: i64,
}

/// What the Lock box keeps in memory: the box key while it is unlocked,
/// open unlocks of Locked keys (never on disk, so a restart locks the box
/// and every key again), a set-up waiting for its phrase, the CSV imported
/// last, and the OS prompt
pub struct LockBoxState {
    opened: Mutex<Option<OpenBox>>,
    pending: Mutex<Option<vault::PendingSetup>>,
    imported: Mutex<Option<PathBuf>>,
    /// An unlock waiting for the phone's answer (`second_step`)
    phone_ask: Mutex<Option<second_step::PhoneAsk>>,
    /// How long the phone has to answer, in ms
    phone_wait_ms: std::sync::atomic::AtomicU64,
    /// For tests: the relay counts as connected
    #[cfg(test)]
    relay_up: std::sync::atomic::AtomicBool,
    unlocks: Mutex<HashMap<String, Unlocked>>,
    unlocker: RwLock<Arc<dyn SystemUnlock>>,
    /// One OS prompt at a time
    prompting: tokio::sync::Mutex<()>,
    /// For tests: time moved forward, in ms
    #[cfg(test)]
    skew_ms: std::sync::atomic::AtomicI64,
}

impl Default for LockBoxState {
    fn default() -> Self {
        Self {
            opened: Mutex::default(),
            pending: Mutex::default(),
            imported: Mutex::default(),
            phone_ask: Mutex::default(),
            phone_wait_ms: std::sync::atomic::AtomicU64::new(
                u64::try_from(second_step::PHONE_WAIT.as_millis()).unwrap_or(u64::MAX),
            ),
            #[cfg(test)]
            relay_up: std::sync::atomic::AtomicBool::new(false),
            unlocks: Mutex::default(),
            #[cfg(not(test))]
            unlocker: RwLock::new(Arc::new(unlock::OsUnlock)),
            #[cfg(test)]
            unlocker: RwLock::new(Arc::new(unlock::NoUnlock)),
            prompting: tokio::sync::Mutex::new(()),
            #[cfg(test)]
            skew_ms: std::sync::atomic::AtomicI64::new(0),
        }
    }
}

impl LockBoxState {
    fn now(&self) -> i64 {
        #[cfg(test)]
        {
            db::now_ms() + self.skew_ms.load(std::sync::atomic::Ordering::Relaxed)
        }
        #[cfg(not(test))]
        {
            db::now_ms()
        }
    }

    fn unlocker(&self) -> Arc<dyn SystemUnlock> {
        self.unlocker
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn unlocks(&self) -> std::sync::MutexGuard<'_, HashMap<String, Unlocked>> {
        self.unlocks.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The open unlock of `name`; an expired one is dropped
    fn unlocked(&self, name: &str) -> Option<Unlocked> {
        let now = self.now();
        let mut unlocks = self.unlocks();
        match unlocks.get(name) {
            Some(open) if open.until > now => Some(open.clone()),
            Some(_) => {
                unlocks.remove(name);
                None
            }
            None => None,
        }
    }

    fn unlock(&self, name: &str, minutes: u32, by: String) -> i64 {
        let until = self.now() + i64::from(minutes) * 60_000;
        self.unlocks()
            .insert(name.to_string(), Unlocked { until, by });
        until
    }

    fn lock(&self, name: &str) {
        self.unlocks().remove(name);
    }

    fn opened(&self) -> std::sync::MutexGuard<'_, Option<OpenBox>> {
        self.opened.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The box key while the box is unlocked; one past its time is dropped
    fn box_key(&self) -> Option<BoxKey> {
        let now = self.now();
        let mut opened = self.opened();
        match opened.as_ref() {
            Some(open) if open.until > now => Some(open.key.clone()),
            Some(_) => {
                *opened = None;
                None
            }
            None => None,
        }
    }

    /// When the open box locks again
    fn box_open_until(&self) -> Option<i64> {
        self.box_key()?;
        self.opened().as_ref().map(|open| open.until)
    }

    fn open_box(&self, key: BoxKey, minutes: u32) -> i64 {
        let until = self.now() + i64::from(minutes) * 60_000;
        *self.opened() = Some(OpenBox { key, until });
        until
    }

    /// Locks the box: the box key is dropped (and wiped)
    pub fn close_box(&self) {
        *self.opened() = None;
    }

    /// The unlock timer: drops the box key if its time is up
    fn close_box_if_due(&self) {
        self.box_key();
    }

    fn set_pending(&self, setup: Option<vault::PendingSetup>) {
        *self.pending.lock().unwrap_or_else(|e| e.into_inner()) = setup;
    }

    fn take_pending(&self) -> Option<vault::PendingSetup> {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    fn phone_asks(&self) -> std::sync::MutexGuard<'_, Option<second_step::PhoneAsk>> {
        self.phone_ask.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set_phone_ask(&self, ask: Option<second_step::PhoneAsk>) {
        *self.phone_asks() = ask;
    }

    /// Takes the phone's waiting unlock, if `id` names it
    fn take_phone_ask(&self, id: &str) -> Option<second_step::PhoneAsk> {
        let mut asks = self.phone_asks();
        if asks.as_ref().is_some_and(|ask| ask.id() == id) {
            asks.take()
        } else {
            None
        }
    }

    fn clear_phone_ask(&self, id: &str) {
        self.take_phone_ask(id);
    }

    fn with_phone_ask<T>(&self, read: impl FnOnce(&second_step::PhoneAsk) -> T) -> Option<T> {
        self.phone_asks().as_ref().map(read)
    }

    fn phone_wait(&self) -> Duration {
        Duration::from_millis(
            self.phone_wait_ms
                .load(std::sync::atomic::Ordering::Relaxed),
        )
    }

    #[cfg(test)]
    pub fn set_phone_wait(&self, wait: Duration) {
        self.phone_wait_ms.store(
            u64::try_from(wait.as_millis()).unwrap_or(u64::MAX),
            std::sync::atomic::Ordering::Relaxed,
        );
    }

    #[cfg(test)]
    fn test_relay_up(&self) -> bool {
        self.relay_up.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// For tests: a phone can reach this Nandi as if the relay were connected
    #[cfg(test)]
    pub fn set_test_relay_up(&self, up: bool) {
        self.relay_up
            .store(up, std::sync::atomic::Ordering::Relaxed);
    }

    /// Remembers the CSV imported last; returns the one before
    fn set_imported(&self, path: Option<PathBuf>) -> Option<PathBuf> {
        std::mem::replace(
            &mut *self.imported.lock().unwrap_or_else(|e| e.into_inner()),
            path,
        )
    }

    #[cfg(test)]
    pub fn set_unlocker(&self, unlocker: Arc<dyn SystemUnlock>) {
        *self.unlocker.write().unwrap_or_else(|e| e.into_inner()) = unlocker;
    }

    #[cfg(test)]
    pub fn advance(&self, ms: i64) {
        self.skew_ms
            .fetch_add(ms, std::sync::atomic::Ordering::Relaxed);
    }
}

/// The Lock box page
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LockBoxOverview {
    /// Set up, and unlocked until when
    pub vault: vault::VaultStatus,
    /// Every entry, never a value (a login's username only while unlocked)
    pub entries: Vec<entries::EntryView>,
    /// "Always allow <agent> to sign in to <site>"
    pub sign_ins: Vec<sign_in::SignInView>,
    /// The OS prompt a Locked key uses here (`Windows Hello`); `None`:
    /// Locked keys ask each time on this computer
    pub system_unlock: Option<String>,
}

/// A key released for one request: the header and its value. Only the
/// egress proxy holds it, and only while it sends that request (for a
/// package registry, in memory for one install: `registry_proxy::RELEASE_TTL`,
/// dropped when the box locks).
#[derive(Clone)]
pub struct ReleasedKey {
    /// Lowercase header name
    pub header: String,
    /// `<prefix><key>`, or `Basic <base64>`
    pub header_value: String,
    /// Every form the value takes on the wire (the key; or a login's
    /// password, the base64 and `user:pass`), so the proxy can take each out
    /// of what comes back
    pub secrets: Vec<String>,
}

impl std::fmt::Debug for ReleasedKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReleasedKey")
            .field("header", &self.header)
            .field("value", &"[hidden]")
            .finish()
    }
}

async fn rows(state: &AppState) -> Result<Vec<store::EntryRow>, String> {
    state.db().call(|conn| store::keys(conn)).await
}

async fn row(state: &AppState, name: &str) -> Result<Option<store::EntryRow>, String> {
    let name = name.to_string();
    state
        .db()
        .call(move |conn| store::key_named(conn, &name))
        .await
}

/// Every entry, and the OS prompt Locked keys use here
pub async fn overview(state: &AppState) -> Result<LockBoxOverview, String> {
    let system_unlock = state
        .lock_box()
        .unlocker()
        .available()
        .await
        .map(str::to_string);
    Ok(LockBoxOverview {
        vault: vault::status(state).await?,
        entries: entries::list(state).await?,
        sign_ins: sign_in::allowed(state).await?,
        system_unlock,
    })
}

/// Unlocks a Locked key now, through the OS prompt, for its unlock time.
/// Returns when the unlock ends.
pub async fn unlock_now(state: &AppState, name: String) -> Result<f64, String> {
    let name = rules::validate_name(&name)?;
    let row = row(state, &name)
        .await?
        .ok_or_else(|| format!("There is no key named '{name}'"))?;
    if row.rules.lock != LockLevel::Locked {
        return Err(format!("Key '{name}' isn't Locked"));
    }
    let lock_box = state.lock_box();
    let unlocker = lock_box.unlocker();
    let Some(prompt) = unlocker.available().await else {
        return Err(
            "This computer has no system unlock Nandi can use: this key asks each time instead"
                .to_string(),
        );
    };
    // One OS prompt at a time, held until it is answered
    let _prompt_guard = lock_box.prompting.lock().await;
    let message = format!(
        "Unlock the key '{name}' for {} minutes",
        row.rules.unlock_minutes
    );
    match unlocker.verify(&message).await {
        UnlockOutcome::Verified => {
            let by = format!("{} with {prompt}", crate::services::chat::decider(state));
            let until = lock_box.unlock(&name, row.rules.unlock_minutes, by.clone());
            audit::record(
                state,
                Decided::new(RECORD_KIND, &name, "unlocked")
                    .subject(format!("key '{name}'"))
                    .note(Some(&format!(
                        "for {} minutes, by {by}",
                        row.rules.unlock_minutes
                    ))),
            );
            Ok(until as f64)
        }
        UnlockOutcome::Declined => Err(format!("{prompt} didn't unlock it")),
        UnlockOutcome::Unavailable => Err(format!("{prompt} couldn't ask right now")),
    }
}

/// Locks a key again now
pub async fn lock_now(state: &AppState, name: String) -> Result<(), String> {
    let name = rules::validate_name(&name)?;
    state.lock_box().lock(&name);
    Ok(())
}

/// The few lines an agent's prompt gets about the keys it may use: names
/// and sites only, and how to ask the proxy for one. Empty without keys.
pub async fn prompt(state: &AppState, agent: &str) -> String {
    let Ok(rows) = rows(state).await else {
        return String::new();
    };
    let usable: Vec<String> = rows
        .iter()
        .filter(|row| {
            is_agent_key(row)
                && row.rules.allows_agent(agent)
                && (row.rules.header.is_some() || is_basic_login(row))
        })
        .filter(|row| !row.rules.hosts.is_empty())
        .map(|row| format!("- `{}`: {}", row.key_name(), row.rules.hosts.join(", ")))
        .collect();
    if usable.is_empty() {
        return String::new();
    }
    format!(
        "\n\n## Keys from the Lock box\n\n\
         You may use these keys, by name, at their sites only. You never see a key's value. \
         To call an API with one, send the request through the egress proxy: \
         `POST $NANDI_FETCH_PROXY` with the header `Authorization: Bearer $NANDI_LLM_PROXY_TOKEN` \
         and a JSON body `{{\"url\": \"https://...\", \"method\": \"GET\", \"headers\": {{}}, \"body\": \"...\", \"key\": \"<name>\"}}`. \
         The proxy adds the key; the person may be asked first.\n\n{}\n",
        usable.join("\n")
    )
}

/// Whether an entry is a key an agent may use: an API key or a token, or a
/// named login set up for HTTP basic. Any other login stays unreleasable.
fn is_agent_key(row: &store::EntryRow) -> bool {
    matches!(row.rules.kind, EntryKind::ApiKey | EntryKind::Token) || is_basic_login(row)
}

/// A login the person named and set up for agents' HTTP basic requests
fn is_basic_login(row: &store::EntryRow) -> bool {
    row.rules.kind == EntryKind::Login && row.rules.auth == KeyAuth::Basic && row.name.is_some()
}

/// Why nothing is released while the box is locked, for the agent
const BOX_LOCKED: &str =
    "the Lock box is locked. Ask the person to unlock the Lock box in Settings, then try again";

/// Why a release was refused, for the agent (never with the value)
fn refused(name: &str, why: &str) -> String {
    format!("Key '{name}' wasn't released: {why}")
}

/// A refusal recorded once in a run, and how often it came again since
struct Repeat {
    count: u32,
    decisions: crate::services::repos::DecisionRepository,
    /// The entry recorded the first time
    first: Decided,
}

/// What the Lock box remembers about one run until it ends, so a looping
/// agent can neither raise the OS prompt again nor fill the record
#[derive(Default)]
struct RunMemory {
    /// (key, host) whose OS unlock the person cancelled or failed
    unlock_declined: std::collections::HashSet<(String, String)>,
    /// Refusals by what they say: recorded once, then counted
    repeated: HashMap<String, Repeat>,
}

static RUNS: std::sync::LazyLock<Mutex<HashMap<String, RunMemory>>> =
    std::sync::LazyLock::new(Mutex::default);

fn runs() -> std::sync::MutexGuard<'static, HashMap<String, RunMemory>> {
    RUNS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The run ended (`EventBus::turn_done`): one summary line for each
/// refusal that came again, then the run's memory goes
pub fn end_run(run_id: &str) {
    let Some(memory) = runs().remove(run_id) else {
        return;
    };
    for repeat in memory.repeated.into_values().filter(|r| r.count > 0) {
        let Repeat {
            count,
            decisions,
            first,
        } = repeat;
        let note = format!(
            "{}; the same refusal {count} more time{} in this run",
            first.note.clone().unwrap_or_default(),
            if count == 1 { "" } else { "s" }
        );
        audit::record_in(&decisions, first.note(Some(&note)));
    }
}

/// What the record says about one release or refusal
struct Release<'a> {
    name: &'a str,
    agent: &'a str,
    /// The agent a package registry fetched for (`release_for_registry`)
    requester: Option<&'a str>,
    run_id: Option<&'a str>,
    host: &'a str,
    lock: LockLevel,
}

impl Release<'_> {
    fn record(&self, state: &AppState, decision: &str, by: Option<String>, note: String) {
        let subject = match self.requester {
            Some(requester) => format!(
                "key '{}' for agent '{}' (package registry for '{requester}') to {}",
                self.name, self.agent, self.host
            ),
            None => format!(
                "key '{}' for agent '{}' to {}",
                self.name, self.agent, self.host
            ),
        };
        let mut decided = Decided::new(RECORD_KIND, self.run_id.unwrap_or("no run"), decision)
            .subject(subject)
            .note(Some(&format!("lock: {}; {note}", self.lock.label())));
        if let Some(by) = by {
            decided = decided.by(by);
        }
        // A refusal repeated in the same run is counted, not written again
        if let ("refused", Some(run_id)) = (decision, self.run_id) {
            let signature = format!("{}\n{}\n{}\n{note}", self.name, self.agent, self.host);
            let mut runs = runs();
            let memory = runs.entry(run_id.to_string()).or_default();
            if let Some(repeat) = memory.repeated.get_mut(&signature) {
                repeat.count += 1;
                return;
            }
            let who = decided
                .by
                .clone()
                .unwrap_or_else(|| crate::services::chat::decider(state));
            memory.repeated.insert(
                signature,
                Repeat {
                    count: 0,
                    decisions: state.store().repos().decisions.clone(),
                    first: decided.clone().by(who),
                },
            );
        }
        audit::record(state, decided);
    }
}

/// Releases key `name` for one request of `agent` to `url`, if every rule
/// allows it now. Waits for the person when its lock level asks.
pub async fn release(
    state: &AppState,
    agent: &str,
    name: &str,
    url: &Url,
) -> Result<ReleasedKey, String> {
    release_with(state, agent, name, url, None).await
}

/// Releases entry `name` for the egress proxy's package registries
/// (`egress::registry_proxy`): judged as `nandi:registries`, recorded in
/// `requester`'s run with its name. A download has no card to wait on, so
/// an entry that asks each time is refused at once.
pub async fn release_for_registry(
    state: &AppState,
    requester: &str,
    name: &str,
    url: &Url,
) -> Result<ReleasedKey, String> {
    release_with(state, rules::REGISTRIES_AGENT, name, url, Some(requester)).await
}

async fn release_with(
    state: &AppState,
    agent: &str,
    name: &str,
    url: &Url,
    requester: Option<&str>,
) -> Result<ReleasedKey, String> {
    let shown = name.trim();
    let Ok(name) = rules::validate_name(shown) else {
        return Err(refused(
            shown,
            "there is no key of that name in the Lock box",
        ));
    };
    let Some(row) = row(state, &name).await? else {
        return Err(refused(
            &name,
            "there is no key of that name in the Lock box",
        ));
    };
    // A login, an SSH key and a note are never released to an agent
    if !is_agent_key(&row) {
        return Err(refused(
            &name,
            "there is no key of that name in the Lock box",
        ));
    }
    let key_rules = &row.rules;
    let run = {
        let agent = requester.unwrap_or(agent).to_string();
        state
            .db()
            .call(move |conn| db::active_agent_run(conn, &agent))
            .await
            .ok()
            .flatten()
    };
    let host_shown = url.host_str().unwrap_or_default().to_string();
    let release = Release {
        name: &name,
        agent,
        requester,
        run_id: run.as_ref().map(|r| r.id.as_str()),
        host: &host_shown,
        lock: key_rules.lock,
    };
    if !key_rules.allows_agent(agent) {
        release.record(
            state,
            "refused",
            Some(RULES.into()),
            "agent not allowed".into(),
        );
        return Err(refused(&name, "this agent isn't allowed to use it"));
    }
    let host = match rules::destination(key_rules, url) {
        Destination::Bound { host, .. } => host,
        Destination::NotHttps => {
            release.record(state, "refused", Some(RULES.into()), "not https".into());
            return Err(refused(
                &name,
                "keys go only over https, without a user name in the address, to a site name",
            ));
        }
        Destination::NotBound(host) => {
            release.record(
                state,
                "refused",
                Some(RULES.into()),
                "site not bound".into(),
            );
            return Err(refused(
                &name,
                &format!("it works only at its own sites, and {host} isn't one of them"),
            ));
        }
    };
    let basic = key_rules.auth == KeyAuth::Basic;
    let header = if basic {
        Some(KeyHeader {
            name: "authorization".to_string(),
            prefix: String::new(),
        })
    } else {
        key_rules.header.clone()
    };
    let Some(header) = header else {
        return Err(refused(
            &name,
            "it has no header for the proxy to put it in (set one in the Lock box)",
        ));
    };
    if basic && row.username.is_none() {
        release.record(
            state,
            "refused",
            Some(RULES.into()),
            "no username for HTTP basic".into(),
        );
        return Err(refused(
            &name,
            "HTTP basic needs a login with a username (add one in the Lock box)",
        ));
    }

    // Nothing leaves a box that isn't set up and unlocked
    if state.lock_box().box_key().is_none() {
        release.record(
            state,
            "refused",
            Some(RULES.into()),
            "the Lock box is locked".into(),
        );
        return Err(refused(&name, BOX_LOCKED));
    }

    // Never unlocked for an ask from a phone (Phone Controls): only a key
    // left open works in a phone-started run
    if key_rules.lock != LockLevel::Open && phone_run(run.as_ref()) {
        release.record(
            state,
            "refused",
            Some(RULES.into()),
            "asked from a phone".into(),
        );
        return Err(refused(
            &name,
            "a key that asks first is never unlocked for an ask from a phone",
        ));
    }
    if requester.is_some() && key_rules.lock == LockLevel::Ask {
        release.record(
            state,
            "refused",
            Some(RULES.into()),
            "asks each time; a package download can't ask".into(),
        );
        return Err(refused(
            &name,
            "it asks each time, and a package download has no card to wait on: set it to Open or Locked",
        ));
    }
    let (decided_by, note) = match key_rules.lock {
        LockLevel::Open => (OPEN_RULE.to_string(), "released on its site".to_string()),
        LockLevel::Ask => match ask(state, &release, run.as_ref()).await {
            Ok(by) => (by, "approved on its card".to_string()),
            Err(e) => return Err(e),
        },
        LockLevel::Locked => locked(state, &release, run.as_ref(), key_rules).await?,
    };

    // Locked while the person was asked: nothing leaves
    let Some(box_key) = state.lock_box().box_key() else {
        return Err(refused(&name, BOX_LOCKED));
    };
    let value = match state.secrets().read(&keychain_entry(&row.keychain_id)) {
        Ok(Some(sealed)) => {
            match crypto::open(&box_key, &row.keychain_id, row.sealed_as, &sealed) {
                Ok(value) => value,
                Err(_) => {
                    return Err(refused(
                        &name,
                        "its value doesn't open with this Lock box: add it again",
                    ))
                }
            }
        }
        Ok(None) => return Err(refused(&name, "its value isn't in the keychain any more")),
        Err(_) => {
            return Err(refused(
                &name,
                &format!(
                    "{} couldn't read it",
                    crate::services::secrets::keychain_name()
                ),
            ))
        }
    };
    let (header_value, secrets) = if basic {
        basic_credentials(&box_key, &row, value.as_str()).map_err(|why| refused(&name, &why))?
    } else {
        (
            format!("{}{}", header.prefix, value.as_str()),
            vec![value.to_string()],
        )
    };
    if axum::http::HeaderValue::from_str(&header_value).is_err() {
        return Err(refused(&name, "its value can't go in a request header"));
    }
    release.record(state, "released", Some(decided_by), note);
    let (id, a, h, now) = (row.id.clone(), agent.to_string(), host, db::now_ms());
    if let Err(e) = state
        .db()
        .call(move |conn| store::used(conn, &id, &a, &h, now))
        .await
    {
        log::warn!("Lock box: couldn't note the use of '{name}': {e}");
    }
    Ok(ReleasedKey {
        header: header.name,
        header_value,
        secrets,
    })
}

/// Why entry `name` can't serve the package registry at `url`, if it can't.
/// The proxy releases it through [`release`] as `nandi:registries`
/// (`egress::registry_proxy`), so the same rules apply: an API key or a
/// token with a header, or a login set up for HTTP basic (an Artifactory
/// user and token), allowed for `nandi:registries`, bound to the registry's
/// host. A package download has no run to ask in, so an entry that asks
/// each time is refused here, not at the first `pip install`.
pub async fn check_registry_entry(state: &AppState, name: &str, url: &Url) -> Result<(), String> {
    let name = rules::validate_name(name)?;
    let Some(row) = row(state, &name).await?.filter(is_agent_key) else {
        return Err(format!(
            "There is no API key, token or HTTP basic login named '{name}' in the Lock box"
        ));
    };
    let basic = is_basic_login(&row);
    let key_rules = &row.rules;
    if !key_rules.allows_agent(rules::REGISTRIES_AGENT) {
        return Err(format!(
            "Allow 'Package registries' among the agents of '{name}' in the Lock box"
        ));
    }
    match rules::destination(key_rules, url) {
        Destination::Bound { .. } => {}
        Destination::NotHttps => return Err("A registry's entry goes only over https".to_string()),
        Destination::NotBound(host) => {
            return Err(format!(
                "Add {host} to the sites of '{name}' in the Lock box"
            ))
        }
    }
    if basic && row.username.is_none() {
        return Err(format!(
            "HTTP basic needs a username: add one to '{name}' in the Lock box"
        ));
    }
    if !basic && key_rules.header.is_none() {
        return Err(format!(
            "Set the header '{name}' goes in (e.g. Authorization, Bearer) in the Lock box"
        ));
    }
    if key_rules.lock == LockLevel::Ask {
        return Err(format!(
            "'{name}' asks each time, and a package download has no task to ask in: set it to Open or Locked"
        ));
    }
    Ok(())
}

/// How a registry's entry is sent, for the registry Test's messages: `HTTP
/// basic` for a login, else the header and its prefix (`Authorization:
/// Bearer`). Never the value. `None` when the entry isn't there or can't
/// be a registry's.
pub async fn registry_entry_form(state: &AppState, name: &str) -> Option<String> {
    let name = rules::validate_name(name).ok()?;
    let row = row(state, &name).await.ok()??;
    if !is_agent_key(&row) {
        return None;
    }
    entry_form(is_basic_login(&row), row.rules.header.as_ref())
}

fn entry_form(basic: bool, header: Option<&KeyHeader>) -> Option<String> {
    if basic {
        return Some("HTTP basic".to_string());
    }
    let header = header?;
    let mut name = header.name.clone();
    if let Some(first) = name.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    let prefix = header.prefix.trim();
    Some(if prefix.is_empty() {
        name
    } else {
        format!("{name}: {prefix}")
    })
}

/// A login's `Authorization: Basic base64(user:pass)` value, and the three
/// forms the proxy must hide in the reply: the password, the base64 and
/// `user:pass`
fn basic_credentials(
    box_key: &BoxKey,
    row: &store::EntryRow,
    password: &str,
) -> Result<(String, Vec<String>), String> {
    use base64::Engine as _;
    let sealed = row
        .username
        .as_deref()
        .ok_or_else(|| "HTTP basic needs a login with a username".to_string())?;
    let username = crypto::open(box_key, &row.keychain_id, SealedKind::Username, sealed)
        .map_err(|_| "its username doesn't open with this Lock box: add it again".to_string())?;
    // RFC 7617: the user name holds no colon
    if username.contains(':') {
        return Err("a username with a colon can't go in HTTP basic".to_string());
    }
    if password.chars().count() < rules::MIN_BASIC_PASSWORD_CHARS {
        return Err(rules::basic_password_problem());
    }
    let pair = Zeroizing::new(format!("{}:{password}", username.as_str()));
    let encoded = Zeroizing::new(base64::engine::general_purpose::STANDARD.encode(pair.as_bytes()));
    let header_value = format!("Basic {}", encoded.as_str());
    // Everything the proxy must hide in a reply. These copies live only for
    // this request; the `Zeroizing` locals are wiped, the proxy drops the rest.
    let mut secrets: Vec<String> = Vec::new();
    let mut add = |text: String| {
        if !text.is_empty() && !secrets.contains(&text) {
            secrets.push(text);
        }
    };
    for text in [password, pair.as_str()] {
        add(text.to_string());
        for variant in text_variants(text) {
            add(variant);
        }
    }
    add(encoded.to_string());
    for engine in [
        &base64::engine::general_purpose::URL_SAFE,
        &base64::engine::general_purpose::STANDARD_NO_PAD,
        &base64::engine::general_purpose::URL_SAFE_NO_PAD,
    ] {
        add(engine.encode(pair.as_bytes()));
    }
    Ok((header_value, secrets))
}

/// The ways a site may echo `text` back: percent-encoded (both hex cases,
/// and `+` for a space) and JSON-escaped (quotes and backslashes, an escaped
/// slash, every symbol as a unicode escape)
fn text_variants(text: &str) -> Vec<String> {
    let percent = |upper: bool, plus: bool| -> String {
        let mut out = String::new();
        for byte in text.bytes() {
            match byte {
                b if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') => {
                    out.push(char::from(b))
                }
                b' ' if plus => out.push('+'),
                b if upper => out.push_str(&format!("%{b:02X}")),
                b => out.push_str(&format!("%{b:02x}")),
            }
        }
        out
    };
    let json = serde_json::to_string(text)
        .map(|quoted| quoted.trim_matches('"').to_string())
        .unwrap_or_default();
    let unicode = |upper: bool| -> String {
        let mut out = String::new();
        for c in text.chars() {
            if c.is_ascii_alphanumeric() {
                out.push(c);
                continue;
            }
            for unit in c.encode_utf16(&mut [0; 2]).iter() {
                if upper {
                    out.push_str(&format!("\\u{unit:04X}"));
                } else {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
        }
        out
    };
    vec![
        percent(true, false),
        percent(false, false),
        percent(true, true),
        percent(false, true),
        json.replace('/', "\\/"),
        json,
        unicode(true),
        unicode(false),
    ]
}

/// Whether `run` was asked from a paired phone
fn phone_run(run: Option<&crate::model::RunSummary>) -> bool {
    run.and_then(crate::services::own_devices::controls::asked_from)
        .is_some()
}

/// The approval card's arguments: the key, the agent and the host. Never
/// the value.
fn card(release: &Release<'_>, locked_fallback: bool) -> serde_json::Value {
    serde_json::json!({
        "title": format!("Use the key '{}' at {}", release.name, release.host),
        "key": release.name,
        "agent": release.agent,
        "host": release.host,
        "lock": release.lock.as_str(),
        "noSystemUnlock": locked_fallback,
    })
}

/// Ask each time: the card, then the person's answer
async fn ask(
    state: &AppState,
    release: &Release<'_>,
    run: Option<&crate::model::RunSummary>,
) -> Result<String, String> {
    ask_card(state, release, run, false).await
}

async fn ask_card(
    state: &AppState,
    release: &Release<'_>,
    run: Option<&crate::model::RunSummary>,
    locked_fallback: bool,
) -> Result<String, String> {
    let Some(run) = run else {
        release.record(
            state,
            "refused",
            Some(RULES.into()),
            "no run to ask in".into(),
        );
        return Err(refused(
            release.name,
            "it asks each time, and there is no run to ask in",
        ));
    };
    // Declined once in this run: not asked again, so a looping agent
    // can't wear the person down with cards
    if approvals::declined_in_run(state, &run.id, release.name, release.host).await {
        return Err(refused(
            release.name,
            "the person didn't allow it earlier in this task. Don't ask for it again",
        ));
    }
    match approvals::ask(
        state,
        run,
        approvals::CALL_PREFIX,
        KEY_TOOL,
        card(release, locked_fallback),
        ASK_WAIT,
    )
    .await
    {
        approvals::Answer::Approved(by) => Ok(by),
        approvals::Answer::Declined(by) => {
            let by = by.unwrap_or_else(|| "nobody: the card expired".to_string());
            release.record(state, "refused", Some(by), "declined on its card".into());
            Err(refused(
                release.name,
                "the person didn't allow it. Don't ask for it again in this task",
            ))
        }
    }
}

/// Locked: an open unlock, else the OS prompt, else Ask each time
async fn locked(
    state: &AppState,
    release: &Release<'_>,
    run: Option<&crate::model::RunSummary>,
    key_rules: &KeyRules,
) -> Result<(String, String), String> {
    let lock_box = state.lock_box();
    if let Some(open) = lock_box.unlocked(release.name) {
        return Ok((open.by, "unlocked".to_string()));
    }
    let unlocker = lock_box.unlocker();
    let Some(prompt) = unlocker.available().await else {
        let by = ask_card(state, release, run, true).await?;
        return Ok((
            by,
            "approved on its card (no system unlock on this computer)".to_string(),
        ));
    };
    let prompt_guard = lock_box.prompting.lock().await;
    // Unlocked while this request waited for the prompt
    if let Some(open) = lock_box.unlocked(release.name) {
        return Ok((open.by, "unlocked".to_string()));
    }
    // Cancelled or failed once in this run: the prompt isn't raised again
    let declined = (release.name.to_string(), release.host.to_string());
    if release.run_id.is_some_and(|run| {
        runs()
            .get(run)
            .is_some_and(|memory| memory.unlock_declined.contains(&declined))
    }) {
        release.record(
            state,
            "refused",
            Some(RULES.into()),
            format!("{prompt} declined earlier in this run"),
        );
        return Err(refused(
            release.name,
            "the person didn't unlock it earlier in this task. Don't ask for it again",
        ));
    }
    let agent_name = state
        .store()
        .agent(release.agent)
        .map(|a| a.name().to_string())
        .unwrap_or_else(|_| release.agent.to_string());
    let message = format!(
        "{agent_name} wants to use the key '{}' at {}. Unlock it for {} minutes?",
        release.name, release.host, key_rules.unlock_minutes
    );
    match unlocker.verify(&message).await {
        UnlockOutcome::Verified => {
            let by = format!("{} with {prompt}", crate::services::chat::decider(state));
            lock_box.unlock(release.name, key_rules.unlock_minutes, by.clone());
            Ok((
                by,
                format!("unlocked for {} minutes", key_rules.unlock_minutes),
            ))
        }
        UnlockOutcome::Declined => {
            // Outside a run there is nothing to remember it for
            if let Some(run) = release.run_id {
                runs()
                    .entry(run.to_string())
                    .or_default()
                    .unlock_declined
                    .insert(declined);
            }
            release.record(
                state,
                "refused",
                Some(crate::services::chat::decider(state)),
                format!("{prompt} not unlocked"),
            );
            Err(refused(
                release.name,
                "the person didn't unlock it. Don't ask for it again in this task",
            ))
        }
        UnlockOutcome::Unavailable => {
            drop(prompt_guard);
            let by = ask_card(state, release, run, true).await?;
            Ok((by, format!("approved on its card ({prompt} couldn't ask)")))
        }
    }
}

/// The HTTP basic login `agent`'s page read at `url` uses, by name: a
/// login set up for HTTP basic, allowed for `agent`, whose bound host
/// covers `url` (https on 443). The most specific one wins
/// (`rules::most_specific_login`). Reads no secret, so it works while the
/// box is locked; the login itself goes out only through [`release`].
pub async fn site_login(
    state: &AppState,
    agent: &str,
    url: &Url,
) -> Result<Option<String>, String> {
    let logins: Vec<(String, String)> = rows(state)
        .await?
        .iter()
        .filter(|row| is_basic_login(row) && row.rules.allows_agent(agent))
        .filter_map(|row| match rules::destination(&row.rules, url) {
            Destination::Bound { bound, .. } => Some((row.key_name().to_string(), bound)),
            _ => None,
        })
        .collect();
    rules::most_specific_login(url.host_str().unwrap_or_default(), &logins)
}

/// The egress proxy's way to the Lock box
pub struct Releaser(pub AppState);

#[async_trait::async_trait]
impl crate::services::egress::KeyRelease for Releaser {
    async fn release(&self, agent: &str, key: &str, url: &Url) -> Result<ReleasedKey, String> {
        release(&self.0, agent, key, url).await
    }

    async fn release_for_registry(
        &self,
        requester: &str,
        key: &str,
        url: &Url,
    ) -> Result<ReleasedKey, String> {
        release_for_registry(&self.0, requester, key, url).await
    }

    fn box_open(&self) -> bool {
        self.0.lock_box().box_key().is_some()
    }

    async fn site_login(&self, agent: &str, url: &Url) -> Result<Option<String>, String> {
        site_login(&self.0, agent, url).await
    }
}
