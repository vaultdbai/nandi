//! The Lock box: keys agents can use but never see.
//!
//! ```text
//! Settings › Lock box ─▶ set up its password (`vault`), unlock it for a time
//!                      ─▶ add: the value, sealed with the box key, goes
//!                         into the OS keychain (`nandi.lockbox.<name>`);
//!                         state.db keeps the rules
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
pub mod passwords;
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
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::db;
use crate::services::domain::lock_box::{
    self as rules, Destination, EntryKind, KeyRules, LockLevel,
};
use crate::services::domain::lock_box_vault::{self as crypto, BoxKey, SealedKind};
use crate::services::inbox::audit::{self, Decided};
use crate::services::AppState;

use unlock::{SystemUnlock, UnlockOutcome};

/// The keychain entry of a key: `nandi.lockbox.<name>`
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

fn keychain_entry(name: &str) -> String {
    format!("{KEYCHAIN_PREFIX}{name}")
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

/// One key as the Lock box page shows it. Never its value.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct KeyView {
    pub name: String,
    pub rules: KeyRules,
    /// Whether its value is in the keychain
    pub stored: bool,
    #[specta(type = f64)]
    pub created_at: i64,
    #[specta(type = Option<f64>)]
    pub last_used_at: Option<i64>,
    /// The agent that used it last
    pub last_used_by: Option<String>,
    pub last_used_host: Option<String>,
    /// A Locked key's open unlock ends then (epoch ms)
    #[specta(type = Option<f64>)]
    pub unlocked_until: Option<i64>,
}

/// The Lock box page
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LockBoxOverview {
    /// Set up, and unlocked until when
    pub vault: vault::VaultStatus,
    pub keys: Vec<KeyView>,
    /// Sites and usernames (only while unlocked), never a password
    pub passwords: Vec<passwords::PasswordView>,
    /// "Always allow <agent> to sign in to <site>"
    pub sign_ins: Vec<sign_in::SignInView>,
    /// The OS prompt a Locked key uses here (`Windows Hello`); `None`:
    /// Locked keys ask each time on this computer
    pub system_unlock: Option<String>,
}

/// A key to add: its value is typed once and goes straight into the
/// keychain
#[derive(Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct NewKey {
    pub name: String,
    pub value: String,
    pub rules: KeyRules,
}

impl std::fmt::Debug for NewKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NewKey")
            .field("name", &self.name)
            .field("value", &"[hidden]")
            .field("rules", &self.rules)
            .finish()
    }
}

/// A key released for one request: the header and its value. Only the
/// egress proxy holds it, and only while it sends that request.
#[derive(Clone)]
pub struct ReleasedKey {
    /// Lowercase header name
    pub header: String,
    /// `<prefix><key>`
    pub header_value: String,
    /// The key alone, so the proxy can take it out of what comes back
    pub secret: String,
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

/// Every key, by name, and the OS prompt Locked keys use here
pub async fn overview(state: &AppState) -> Result<LockBoxOverview, String> {
    let lock_box = state.lock_box();
    let secrets = state.secrets().clone();
    let keys = rows(state)
        .await?
        .into_iter()
        .map(|row| KeyView {
            stored: secrets
                .get(&keychain_entry(&row.keychain_id))
                .is_ok_and(|v| v.is_some()),
            unlocked_until: lock_box.unlocked(row.key_name()).map(|u| u.until),
            name: row.key_name().to_string(),
            rules: row.rules,
            created_at: row.created_at,
            last_used_at: row.last_used_at,
            last_used_by: row.last_used_by,
            last_used_host: row.last_used_host,
        })
        .collect();
    let system_unlock = lock_box.unlocker().available().await.map(str::to_string);
    Ok(LockBoxOverview {
        vault: vault::status(state).await?,
        keys,
        passwords: passwords::list(state).await?,
        sign_ins: sign_in::allowed(state).await?,
        system_unlock,
    })
}

/// Checks that every allowed agent exists
fn known_agents(state: &AppState, rules: &KeyRules) -> Result<(), String> {
    for agent in &rules.agents {
        state.store().require_agent(agent)?;
    }
    Ok(())
}

/// Adds a key: its value sealed into the keychain, its rules into
/// state.db. The box must be set up and unlocked.
pub async fn add(state: &AppState, key: NewKey) -> Result<(), String> {
    let name = rules::validate_name(&key.name)?;
    let rules = key.rules.validated()?;
    known_agents(state, &rules)?;
    let value = key.value.trim();
    if value.is_empty() {
        return Err("Type the key's value".to_string());
    }
    if value.contains(['\r', '\n']) {
        return Err("A key's value is one line".to_string());
    }
    if !matches!(rules.kind, EntryKind::ApiKey | EntryKind::Token) {
        return Err("A key is an API key or a token".to_string());
    }
    if row(state, &name).await?.is_some() {
        return Err(format!("There is already a key named '{name}'"));
    }
    let box_key = vault::require_open(state).await?;
    let sealed = vault::seal(&box_key, &name, SealedKind::Key, value)?;
    state.secrets().set(&keychain_entry(&name), &sealed)?;
    let now = db::now_ms();
    let entry = store::EntryRow {
        // A key's name is its keychain entry until entries get their own IDs
        id: name.clone(),
        keychain_id: name.clone(),
        name: Some(name.clone()),
        sealed_as: SealedKind::Key,
        title: None,
        username: None,
        url: None,
        notes: None,
        rules: rules.clone(),
        created_at: now,
        updated_at: now,
        last_used_at: None,
        last_used_by: None,
        last_used_host: None,
    };
    let added = state
        .db()
        .call(move |conn| store::insert(conn, &entry))
        .await;
    match added {
        Ok(true) => {}
        Ok(false) => return Err(format!("There is already a key named '{name}'")),
        Err(e) => {
            // No rules, so no value either
            let _ = state.secrets().delete(&keychain_entry(&name));
            return Err(e);
        }
    }
    log::info!("Lock box: key '{name}' added");
    audit::record(
        state,
        Decided::new(RECORD_KIND, &name, "added").subject(rules_subject(&name, &rules)),
    );
    Ok(())
}

/// The record's few words on a key's rules
fn rules_subject(name: &str, rules: &KeyRules) -> String {
    format!(
        "key '{name}': sites {}; agents {}; {}",
        list_or_none(&rules.hosts),
        list_or_none(&rules.agents),
        rules.lock.label()
    )
}

fn list_or_none(items: &[String]) -> String {
    if items.is_empty() {
        "none".to_string()
    } else {
        items.join(", ")
    }
}

/// New rules for a key (its value stays as it is). A key that is no
/// longer Locked loses its open unlock.
pub async fn update(state: &AppState, name: String, rules: KeyRules) -> Result<(), String> {
    let name = rules::validate_name(&name)?;
    let rules = rules.validated()?;
    known_agents(state, &rules)?;
    let (n, r, now) = (name.clone(), rules.clone(), db::now_ms());
    let changed = state
        .db()
        .call(move |conn| store::update_rules(conn, &n, &r, now))
        .await?;
    if !changed {
        return Err(format!("There is no key named '{name}'"));
    }
    // A new unlock time or lock level starts from locked
    state.lock_box().lock(&name);
    audit::record(
        state,
        Decided::new(RECORD_KIND, &name, "changed").subject(rules_subject(&name, &rules)),
    );
    Ok(())
}

/// Removes a key: its keychain entry first, then its rules
pub async fn delete(state: &AppState, name: String) -> Result<(), String> {
    let name = rules::validate_name(&name)?;
    let Some(gone) = row(state, &name).await? else {
        return Err(format!("There is no key named '{name}'"));
    };
    state.secrets().delete(&keychain_entry(&gone.keychain_id))?;
    let id = gone.id;
    state
        .db()
        .call(move |conn| store::delete(conn, &id))
        .await?;
    state.lock_box().lock(&name);
    log::info!("Lock box: key '{name}' deleted");
    audit::record(state, Decided::new(RECORD_KIND, &name, "deleted"));
    Ok(())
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
        .filter(|row| row.rules.allows_agent(agent) && row.rules.header.is_some())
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
    run_id: Option<&'a str>,
    host: &'a str,
    lock: LockLevel,
}

impl Release<'_> {
    fn record(&self, state: &AppState, decision: &str, by: Option<String>, note: String) {
        let mut decided = Decided::new(RECORD_KIND, self.run_id.unwrap_or("no run"), decision)
            .subject(format!(
                "key '{}' for agent '{}' to {}",
                self.name, self.agent, self.host
            ))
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
    let key_rules = &row.rules;
    let run = {
        let agent = agent.to_string();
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
            release.record(
                state,
                "refused",
                Some(RULES.into()),
                "not https on port 443".into(),
            );
            return Err(refused(
                &name,
                "keys go only over https, on the default port, to a site name",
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
    let Some(header) = key_rules.header.clone() else {
        return Err(refused(
            &name,
            "it has no header for the proxy to put it in (set one in the Lock box)",
        ));
    };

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
    let header_value = format!("{}{}", header.prefix, value.as_str());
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
        secret: value.to_string(),
    })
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

/// The egress proxy's way to the Lock box
pub struct Releaser(pub AppState);

#[async_trait::async_trait]
impl crate::services::egress::KeyRelease for Releaser {
    async fn release(&self, agent: &str, key: &str, url: &Url) -> Result<ReleasedKey, String> {
        release(&self.0, agent, key, url).await
    }
}
