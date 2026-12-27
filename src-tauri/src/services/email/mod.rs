//! Email: Nandi reads the user's mail (Outlook or Gmail) and
//! keeps My notes up to date. Read-only: Nandi reads mail and writes notes;
//! nothing is ever sent, moved, deleted or marked read.
//!
//! ```text
//! Connect (Settings › Email) ─ sign-in ─▶ keyring + account + grant (the default agent, read)
//! every N minutes (or Check now):
//!   each mailbox ─ changes since cursor ─▶ filter (bulk, notes to self, watch list)
//!   all new mail ─▶ ONE Nandi run (headers + previews, untrusted) ─▶ cursors saved
//! the run: mail_* tools (read-only, on the host) + notes tools, nothing else
//! ```
//!
//! - **Our own connector, not an MCP server.** Tokens stay in the host's
//!   keyring; the agent's tool calls run here, never in a container.
//! - **Notes, not copies.** Only the change cursor and the notes Nandi
//!   writes are kept. See [`settings`] for what lives where.
//! - **One run per check**, and only when there's new mail (model cost).
//!   The first check after connecting reads the last [`READ_WINDOW_DAYS`]
//!   days, capped at [`batch::MAX_BATCH`] emails.
//! - A refused token refresh marks the mailbox "needs sign-in" (Google's
//!   Testing mode ends sign-ins every 7 days); the UI offers Reconnect.

pub(crate) mod api;
pub mod backfill;
pub mod batch;
mod filter;
mod gmail;
pub mod keys_from_0_2;
mod mail;
mod mailbox;
mod outlook;
pub mod profile;
pub mod provider;
pub mod settings;
pub mod sign_ins;
pub(crate) mod text;
pub mod tool;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use specta::Type;

pub use backfill::{BackfillAction, BackfillEstimate, BackfillStatus};
pub use provider::{MailProvider, MailboxId, ProviderSetup, Reads};
pub use settings::{BackfillRange, EmailSettings};

use crate::db;
use crate::model::{SourceType, Timestamp};
use crate::services::auth::oauth::{self, DeviceFlowState, OAuthFlows};
use crate::services::builtin_agents::{DEFAULT_AGENT, MAIL_CHECK};
use crate::services::domain::grant::{ConnectorGrant, GrantAccess, GrantScope};
use crate::services::events::{self, NandiEvent};
use crate::services::orchestrator::{RunSource, PRIORITY_SCHEDULED};
use crate::services::triggers::FireGuard;
use crate::services::workspace::{AccountFamily, AccountKind};
use crate::services::{AppState, WeakAppState};
use crate::utils::nandi_config::{self, NandiConfig};
use api::MailError;
use mail::Identity;
use mailbox::Mailbox;
use profile::Profile;
use settings::{CheckState, EmailAccount, ReadSignIn};

/// The first read (and a restart after an expired cursor) goes back this far
pub const READ_WINDOW_DAYS: i64 = 14;
/// Read again (the user's resync) goes back this far
pub const READ_AGAIN_DAYS: i64 = 3;
/// How far before the last hand-over a check looks again, for mail that
/// arrived while that check was running
const CATCH_UP_SLACK_SECS: i64 = 60 * 60;
/// How often the scheduler looks whether a check is due
const TICK: Duration = Duration::from_secs(20);
/// The first check after launch catches up from the cursor
const FIRST_CHECK_AFTER: Duration = Duration::from_secs(30);

// ---------------------------------------------------------------------------
// What clients see
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum EmailAccountState {
    Ready,
    Paused,
    /// The sign-in ended or was refused: Reconnect
    NeedsSignIn,
    /// The last check failed (network, the provider); it tries again
    Error,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct EmailProviderStatus {
    pub provider: MailProvider,
    /// This build has the provider's client ID
    pub available: bool,
    /// At least one mailbox of the provider is connected
    pub connected: bool,
}

/// One connected mailbox
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct MailboxStatus {
    pub provider: MailProvider,
    pub email: String,
    pub name: Option<String>,
    /// Title, department and manager the mailbox gave (Outlook)
    pub profile: Option<Profile>,
    pub state: EmailAccountState,
    /// This Nandi's identity (relay, free trial, Settings › Account): the
    /// first mailbox connected. Signing the mailbox out doesn't move it.
    pub is_identity: bool,
    pub error: Option<String>,
    pub last_checked_at: Option<Timestamp>,
    /// Emails the last check handed to Nandi
    pub last_found: u32,
    pub last_run_id: Option<String>,
    /// The background read of older mail
    pub backfill: BackfillStatus,
    /// What Nandi reads of the account: its mail, files and calendar
    pub reads: Reads,
    /// Files or calendar read on a sign-in of their own (connected apart
    /// before 0.3): the account's next sign-in takes them over
    pub reads_apart: Reads,
    /// Its calendar's last check, while Nandi reads its calendar
    pub calendar: Option<crate::services::workspace::CalendarCheckStatus>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct EmailStatus {
    /// Outlook, then Gmail
    pub providers: Vec<EmailProviderStatus>,
    /// Every connected account, in the order they were connected
    pub mailboxes: Vec<MailboxStatus>,
    pub interval_minutes: u32,
    pub watch: Vec<String>,
    pub next_check_at: Option<Timestamp>,
    pub checking: bool,
    /// How far back the background read of older mail goes
    pub backfill_range: BackfillRange,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct EmailSettingsInput {
    pub interval_minutes: u32,
    pub watch: Vec<String>,
    pub backfill: BackfillRange,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum SignInPhase {
    Waiting,
    Connected,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum SignInProblemKind {
    /// The company needs an admin to approve Nandi first
    AdminApproval,
    /// The user said no on the consent page
    Declined,
    Network,
    /// The sign-in took too long
    Expired,
    /// Nandi's app registration is set up for another kind of app (the
    /// redirect under "Web" or "Single-page application" instead of
    /// "Mobile and desktop applications"): a fix for whoever runs it
    AppRegistration,
    /// Signed in, but the sign-in couldn't be saved to the keychain
    Keychain,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SignInProblem {
    pub kind: SignInProblemKind,
    /// The provider's words, for the details line
    pub detail: String,
    /// For `adminApproval`: the page to forward to IT
    pub admin_consent_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct EmailSignInPoll {
    pub phase: SignInPhase,
    pub problem: Option<SignInProblem>,
}

/// `email://changed`: a mailbox connected, disconnected, or was checked
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct EmailChanged {}

impl NandiEvent for EmailChanged {
    const NAME: &'static str = "email://changed";
}

/// Sorts a sign-in failure into something the UI can explain calmly
pub fn classify_sign_in_error(error: &str, setup: &ProviderSetup) -> SignInProblem {
    let lower = error.to_ascii_lowercase();
    let admin = [
        "aadsts65001",
        "aadsts90094",
        "aadsts90095",
        "admin_consent",
        "admin approval",
    ]
    .iter()
    .any(|code| lower.contains(code));
    let registration = [
        "aadsts7000218",
        "aadsts9002327",
        "aadsts50011",
        "aadsts700025",
    ]
    .iter()
    .any(|code| lower.contains(code));
    let kind = if admin {
        SignInProblemKind::AdminApproval
    } else if registration {
        SignInProblemKind::AppRegistration
    } else if lower.contains("couldn't save your sign-in") {
        SignInProblemKind::Keychain
    } else if lower.contains("could not reach") || lower.contains("couldn't reach") {
        SignInProblemKind::Network
    } else if lower.contains("access_denied")
        || lower.contains("cancelled")
        || lower.contains("aadsts65004")
        || lower.contains("consent_required")
    {
        SignInProblemKind::Declined
    } else if lower.contains("expired") {
        SignInProblemKind::Expired
    } else {
        SignInProblemKind::Other
    };
    SignInProblem {
        kind,
        detail: error.to_string(),
        admin_consent_url: (kind == SignInProblemKind::AdminApproval)
            .then(|| setup.admin_consent_url())
            .flatten(),
    }
}

// ---------------------------------------------------------------------------
// Where a check's batch goes
// ---------------------------------------------------------------------------

/// Hands one check's message to the agent that keeps the notes; returns
/// the run's ID
pub trait BatchSink: Send + Sync {
    fn submit<'a>(
        &'a self,
        state: &'a AppState,
        title: String,
        text: String,
    ) -> BoxFuture<'a, Result<String, String>>;
}

/// Nandi, in a conversation of the check's own
struct Nandi;

impl BatchSink for Nandi {
    fn submit<'a>(
        &'a self,
        state: &'a AppState,
        title: String,
        text: String,
    ) -> BoxFuture<'a, Result<String, String>> {
        Box::pin(async move {
            state.store().require_agent(DEFAULT_AGENT)?;
            let check_id = uuid::Uuid::new_v4().to_string();
            let label = title.clone();
            let conversation = state
                .db()
                .call(move |conn| {
                    db::ensure_email_conversation(conn, DEFAULT_AGENT, &check_id, &title)
                })
                .await?;
            let source = RunSource {
                source_type: SourceType::Email,
                source_id: Some("email".into()),
                source_label: Some(label),
                priority: PRIORITY_SCHEDULED,
            };
            crate::services::chat::submit(
                state.orchestrators(),
                DEFAULT_AGENT,
                conversation,
                text,
                Vec::new(),
                None,
                source,
            )
            .await
            .map(|sent| sent.run_id)
        })
    }
}

// ---------------------------------------------------------------------------
// The service
// ---------------------------------------------------------------------------

/// One sign-in in progress: where its token lands, and what it asked for
#[derive(Debug, Clone, PartialEq, Eq)]
struct SignInAttempt {
    entry: String,
    reads: Reads,
}

pub struct EmailService {
    setup: RwLock<ProviderSetup>,
    sink: RwLock<Arc<dyn BatchSink>>,
    flows: OAuthFlows,
    /// Each provider's sign-in in progress: one keyring entry per attempt,
    /// so two sign-ins never share a token
    sign_ins: Mutex<HashMap<MailProvider, SignInAttempt>>,
    /// One check at a time
    check_lock: tokio::sync::Mutex<()>,
    checking: AtomicBool,
    /// Check right after connecting or resuming (off in tests, which
    /// check by hand)
    auto_check: AtomicBool,
    next_check: Mutex<Option<Timestamp>>,
    wake: tokio::sync::Notify,
}

impl Default for EmailService {
    fn default() -> Self {
        Self::new(ProviderSetup::of_this_build())
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn now() -> Timestamp {
    db::now_ms() as Timestamp
}

impl EmailService {
    pub fn new(setup: ProviderSetup) -> Self {
        Self {
            setup: RwLock::new(setup),
            sink: RwLock::new(Arc::new(Nandi)),
            flows: OAuthFlows::default(),
            sign_ins: Mutex::new(HashMap::new()),
            check_lock: tokio::sync::Mutex::new(()),
            checking: AtomicBool::new(false),
            auto_check: AtomicBool::new(true),
            next_check: Mutex::new(None),
            wake: tokio::sync::Notify::new(),
        }
    }

    pub fn setup(&self) -> ProviderSetup {
        self.setup.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    #[cfg(test)]
    pub fn set_setup(&self, setup: ProviderSetup) {
        *self.setup.write().unwrap_or_else(|e| e.into_inner()) = setup;
    }

    #[cfg(test)]
    pub fn set_auto_check(&self, on: bool) {
        self.auto_check.store(on, Ordering::SeqCst);
    }

    #[cfg(test)]
    pub fn set_sink(&self, sink: Arc<dyn BatchSink>) {
        *self.sink.write().unwrap_or_else(|e| e.into_inner()) = sink;
    }

    fn is_checking(&self) -> bool {
        self.checking.load(Ordering::SeqCst)
    }

    fn sink(&self) -> Arc<dyn BatchSink> {
        self.sink.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn schedule_next(&self, minutes: u32) {
        *lock(&self.next_check) = Some(now() + f64::from(minutes) * 60_000.0);
    }
}

fn config(state: &AppState) -> NandiConfig {
    nandi_config::load_from(state.nandi_dir()).unwrap_or_else(|e| {
        log::warn!("Reading the email settings without config.json: {e}");
        NandiConfig::default()
    })
}

pub(crate) fn email_settings(state: &AppState) -> EmailSettings {
    config(state).email.unwrap_or_default()
}

fn update_config(state: &AppState, change: impl FnOnce(&mut NandiConfig)) -> Result<(), String> {
    nandi_config::update_in(state.nandi_dir(), change)
}

async fn load_setting<T: serde::de::DeserializeOwned + Default>(
    state: &AppState,
    key: String,
) -> T {
    state
        .db()
        .call(move |conn| db::get_setting(conn, &key))
        .await
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

async fn save_setting(state: &AppState, key: String, value: Value) -> Result<(), String> {
    state
        .db()
        .call(move |conn| db::set_setting(conn, &key, &value))
        .await
}

async fn check_state(state: &AppState, mailbox: &MailboxId) -> CheckState {
    load_setting(state, mailbox.state_key()).await
}

async fn save_check_state(
    state: &AppState,
    mailbox: &MailboxId,
    check: &CheckState,
) -> Result<(), String> {
    save_setting(
        state,
        mailbox.state_key(),
        serde_json::to_value(check).unwrap_or_default(),
    )
    .await
}

fn emit_changed(state: &AppState) {
    events::emit(state.bus(), &EmailChanged {});
}

/// The mailboxes `agent`'s read grants cover
fn granted(state: &AppState, agent: &str) -> Vec<EmailAccount> {
    let grants = state.grants();
    email_settings(state)
        .mailboxes()
        .filter(|a| grants.covers(agent, a.provider.id(), GrantAccess::Read, &a.email))
        .cloned()
        .collect()
}

/// The connected mailboxes of mail connector `connector` (`gmail`,
/// `outlook`), by address; `None` when it isn't a mail connector
pub fn addresses_of(state: &AppState, connector: &str) -> Option<Vec<String>> {
    let provider = MailProvider::ALL
        .into_iter()
        .find(|p| p.id() == connector)?;
    Some(
        email_settings(state)
            .mailboxes()
            .filter(|a| a.provider == provider)
            .map(|a| a.email.to_ascii_lowercase())
            .collect(),
    )
}

/// What a grant on `connector` covers when the person chose `chosen` (all
/// providers' addresses mixed) answering an access request: `None` when
/// none of its mailboxes were chosen, else the chosen ones by name
pub fn grant_cover(state: &AppState, connector: &str, chosen: &[String]) -> Option<Vec<String>> {
    cover(&addresses_of(state, connector).unwrap_or_default(), chosen)
}

/// [`grant_cover`] on `connected`, the provider's mailboxes. Pure. A yes
/// to a request names the mailboxes it was given, even all of them: a
/// mailbox connected later needs its own yes. Only Settings › Connectors ›
/// Access saves "every mailbox" (empty), when the person picks it.
fn cover(connected: &[String], chosen: &[String]) -> Option<Vec<String>> {
    if chosen.is_empty() {
        // No choice shown (one mailbox): the request covered what's connected
        return Some(connected.to_vec());
    }
    let mine: Vec<String> = connected
        .iter()
        .filter(|c| chosen.iter().any(|m| m.trim().eq_ignore_ascii_case(c)))
        .cloned()
        .collect();
    if mine.is_empty() {
        None
    } else {
        Some(mine)
    }
}

#[cfg(test)]
mod cover_tests {
    use super::cover;

    fn list(items: &[&str]) -> Vec<String> {
        items.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn a_yes_names_the_mailboxes_it_was_given_so_later_ones_ask_again() {
        let connected = list(&["a@x.com", "b@y.com"]);
        assert_eq!(cover(&connected, &[]), Some(connected.clone()));
        assert_eq!(
            cover(&connected, &list(&["B@y.com"])),
            Some(list(&["b@y.com"]))
        );
        // All of today's mailboxes is still a list, never every mailbox
        assert_eq!(
            cover(&connected, &list(&["a@x.com", "b@y.com"])),
            Some(connected.clone())
        );
        // Another provider's mailbox only: no grant on this one
        assert_eq!(cover(&connected, &list(&["me@outlook.com"])), None);
        assert_eq!(
            cover(&list(&["a@x.com"]), &list(&["a@x.com"])),
            Some(list(&["a@x.com"]))
        );
    }
}

/// The connected mailboxes (granted or not)
pub fn connected(state: &AppState) -> Vec<MailboxId> {
    email_settings(state)
        .mailboxes()
        .map(EmailAccount::id)
        .collect()
}

/// Holds Nandi's mail check trigger while no mailbox is connected or
/// Nandi may read none, so it runs only once there is mail to look at
pub struct MailCheckGuard(WeakAppState);

impl MailCheckGuard {
    pub fn new(state: &AppState) -> Self {
        Self(state.downgrade())
    }
}

impl FireGuard for MailCheckGuard {
    fn hold(&self, trigger_id: &str) -> Option<String> {
        if trigger_id != MAIL_CHECK {
            return None;
        }
        let state = self.0.upgrade()?;
        if connected(&state).is_empty() {
            return Some("Skipped: no mailbox is connected".to_string());
        }
        granted(&state, DEFAULT_AGENT)
            .is_empty()
            .then(|| format!("Skipped: {NO_READ_ACCESS}"))
    }
}

/// A connected mailbox's error when Nandi's read grant doesn't cover it
const NO_READ_ACCESS: &str = "Nandi has no read access to this mailbox";

pub async fn status(state: &AppState) -> EmailStatus {
    let email = state.email();
    let setup = email.setup();
    let settings = email_settings(state);
    let identity = crate::services::identity::identity(state);
    let providers = MailProvider::ALL
        .into_iter()
        .map(|provider| EmailProviderStatus {
            provider,
            available: setup.available(provider),
            connected: settings.first_of(provider).is_some(),
        })
        .collect();
    let mut mailboxes = Vec::new();
    for account in &settings.accounts {
        let mailbox = account.id();
        let check = check_state(state, &mailbox).await;
        let cursor = load_setting::<Value>(state, mailbox.cursor_key()).await;
        let backfill = backfill::load(state, &mailbox).await;
        let state_now = if check.needs_sign_in {
            EmailAccountState::NeedsSignIn
        } else if account.paused {
            EmailAccountState::Paused
        } else if check.error.is_some() {
            EmailAccountState::Error
        } else {
            EmailAccountState::Ready
        };
        mailboxes.push(MailboxStatus {
            provider: account.provider,
            email: account.email.clone(),
            name: account.name.clone(),
            profile: Some(account.profile.clone()).filter(|p| !p.is_empty()),
            state: state_now,
            is_identity: identity
                .as_ref()
                .is_some_and(|i| mailbox.is(i.provider, &i.email)),
            error: check.error,
            last_checked_at: check.last_checked_at,
            last_found: check.last_found,
            last_run_id: check.last_run_id,
            backfill: backfill::status_of(settings.backfill, true, !cursor.is_null(), &backfill),
            reads: account.wants(),
            reads_apart: Reads {
                mail: false,
                files: account.files == Some(ReadSignIn::Apart),
                calendar: account.calendar == Some(ReadSignIn::Apart),
            },
            calendar: match account.calendar {
                Some(_) => Some(crate::services::workspace::calendar_check(state, &mailbox).await),
                None => None,
            },
        });
    }
    // A check reads only what Nandi may read: no grant, no next check
    let any_active = granted(state, DEFAULT_AGENT).iter().any(|a| !a.paused);
    EmailStatus {
        providers,
        mailboxes,
        interval_minutes: settings.interval_minutes,
        watch: settings.watch,
        next_check_at: if any_active {
            *lock(&email.next_check)
        } else {
            None
        },
        checking: email.checking.load(Ordering::SeqCst),
        backfill_range: settings.backfill,
    }
}

/// Starts the sign-in: open `verificationUri` (or show `userCode`). It asks
/// for exactly what `reads` says: mail, and files and calendar when ticked
pub async fn start_sign_in(
    state: &AppState,
    provider: MailProvider,
    reads: Reads,
) -> Result<DeviceFlowState, String> {
    let setup = state.email().setup();
    if !setup.available(provider) {
        return Err(format!(
            "{} isn't available in this build of Nandi",
            provider.name()
        ));
    }
    if reads.is_empty() {
        return Err("Choose what Nandi may read: mail, files or calendar".into());
    }
    // Each attempt has its own entry, so a sign-in never lands on another's
    // token. Starting again replaces the provider's attempt in progress.
    let email = state.email();
    let entry = provider.sign_in_entry(&uuid::Uuid::new_v4().to_string());
    // On the record first, so an exit mid sign-in leaves nothing behind
    // (`sign_ins::clean_abandoned` at the next start)
    sign_ins::begun(state, &entry).await?;
    let flow = match email
        .flows
        .start(
            &entry,
            setup.oauth(provider, reads),
            state.secrets().clone(),
        )
        .await
    {
        Ok(flow) => flow,
        Err(e) => {
            let _ = oauth::forget(&entry, state.secrets());
            sign_ins::ended(state, &entry).await;
            return Err(e);
        }
    };
    let replaced = lock(&email.sign_ins).insert(provider, SignInAttempt { entry, reads });
    if let Some(old) = replaced {
        email.flows.cancel(&old.entry);
        if oauth::forget(&old.entry, state.secrets()).is_ok() {
            sign_ins::ended(state, &old.entry).await;
        }
    }
    Ok(flow)
}

/// Checks the sign-in once. On success: who the mailbox belongs to, the
/// account, Nandi's read grant, and the first check.
pub async fn poll_sign_in(state: &AppState, provider: MailProvider) -> EmailSignInPoll {
    let setup = state.email().setup();
    let failed = |error: String| EmailSignInPoll {
        phase: SignInPhase::Failed,
        problem: Some(classify_sign_in_error(&error, &setup)),
    };
    let Some(attempt) = lock(&state.email().sign_ins).get(&provider).cloned() else {
        return failed("No sign-in is in progress; start again".to_string());
    };
    let entry = attempt.entry.clone();
    let result = match state.email().flows.poll(&entry, state.secrets()).await {
        Ok(false) => {
            return EmailSignInPoll {
                phase: SignInPhase::Waiting,
                problem: None,
            }
        }
        Err(error) => Err(error),
        Ok(true) => connect(state, provider, &entry, attempt.reads).await,
    };
    // The attempt is over, connected or not: its entry never outlives it
    {
        let mut attempts = lock(&state.email().sign_ins);
        if attempts.get(&provider) == Some(&attempt) {
            attempts.remove(&provider);
        }
    }
    let gone = match &result {
        // `connect` moved the token to the mailbox's entry
        Ok(()) => true,
        Err(_) => oauth::forget(&entry, state.secrets()).is_ok(),
    };
    // Kept on the record when its entry couldn't be deleted: the next
    // start tries again
    if gone {
        sign_ins::ended(state, &entry).await;
    }
    match result {
        Ok(()) => EmailSignInPoll {
            phase: SignInPhase::Connected,
            problem: None,
        },
        Err(error) => failed(error),
    }
}

/// What an account reads of `family` after a sign-in that asked for
/// `asked`: what it asked for, or a sign-in it already had apart
fn read_after_sign_in(
    asked: Reads,
    family: AccountFamily,
    before: Option<ReadSignIn>,
) -> Option<ReadSignIn> {
    if asked.has(family) {
        Some(ReadSignIn::Account)
    } else if before == Some(ReadSignIn::Apart) {
        before
    } else {
        None
    }
}

/// Sets up the account a finished sign-in belongs to: a new address adds
/// an account, a connected one gets the new sign-in and carries on from its
/// cursors. It reads what the sign-in asked for (`reads`). The sign-in is
/// at keyring `entry`.
async fn connect(
    state: &AppState,
    provider: MailProvider,
    entry: &str,
    reads: Reads,
) -> Result<(), String> {
    let setup = state.email().setup();
    let signing_in =
        Mailbox::signing_in(provider, entry.to_string(), reads, &setup, state.secrets());
    let identity = signing_in.identity().await.map_err(|e| {
        log::warn!(
            "{} signed in, but reading the account owner failed: {e}",
            provider.name()
        );
        format!("Signed in, but Nandi couldn't read whose account this is: {e}")
    })?;
    let mailbox = MailboxId::new(provider, &identity.email);
    // Reconnecting the same account (after a sign-in ended, or to add files
    // or the calendar) carries on from its cursors; a new one starts fresh
    let known = email_settings(state).account(&mailbox).cloned();
    let had_mail = known.as_ref().is_some_and(|a| a.mail);
    // Title, department and manager: best effort, empty on a miss
    let profile = signing_in.profile().await;
    move_sign_in(state, entry, &mailbox)?;
    let mut account = known
        .clone()
        .unwrap_or_else(|| EmailAccount::mailbox(provider, &identity.email));
    account.email = identity.email.clone();
    account.name = identity.name.clone();
    account.profile = profile.clone();
    account.paused = false;
    account.mail = reads.mail;
    for family in AccountFamily::ALL {
        let after = read_after_sign_in(reads, family, account.read(family));
        account.set_read(family, after);
    }
    let saved = update_config(state, |config| {
        let email = config.email.get_or_insert_with(EmailSettings::default);
        // A reconnected account keeps its place: the first stays first
        match email.account_mut(&mailbox) {
            Some(known) => *known = account.clone(),
            None => email.accounts.push(account.clone()),
        }
    });
    if let Err(error) = saved {
        // No account was saved: a new account's sign-in would be a secret
        // nothing points to. A known account keeps its new one.
        if known.is_none() {
            let _ = oauth::forget(&mailbox.token_entry(), state.secrets());
        }
        return Err(error);
    }
    for family in AccountFamily::ALL {
        let kind = AccountKind::of(provider, family);
        let before = known.as_ref().and_then(|a| a.read(family));
        if reads.has(family) {
            // The account's sign-in takes over one its files or calendar had apart
            if before == Some(ReadSignIn::Apart) {
                oauth::forget(&mailbox.read_token_entry(family), state.secrets())?;
            }
            crate::services::workspace::started(state, kind)?;
        } else if before == Some(ReadSignIn::Account) {
            crate::services::workspace::forget(state, &mailbox, family).await?;
            crate::services::workspace::stopped(state, kind)?;
        }
    }
    if !reads.mail {
        if had_mail {
            forget_progress(state, &mailbox).await?;
            revoke_for(state, &mailbox, "The account stopped reading its mail")?;
        }
        log::info!("Connected a {} account without its mail", provider.name());
        emit_changed(state);
        return Ok(());
    }
    // Connecting is the person's say-so for Nandi to read this mailbox: a
    // saved read grant naming it (a grant on every mailbox stays so),
    // changeable in Settings › Connectors › Access
    let address = std::slice::from_ref(&mailbox.email);
    let grant = ConnectorGrant::new(DEFAULT_AGENT, provider.id(), GrantAccess::Read)
        .and_then(|g| g.for_mailboxes(address))
        .map_err(|e| e.to_string())?;
    // Under "no auto mode" no standing grant: Nandi asks to read each time
    if crate::services::managed_policy::standing_approvals_allowed()
        && state.grants().grant(grant, GrantScope::Saved)?
    {
        let info = crate::services::grants::GrantInfo {
            agent: DEFAULT_AGENT.into(),
            connector: provider.id().into(),
            access: GrantAccess::Read,
            scope: GrantScope::Saved,
            mailboxes: address.to_vec(),
        };
        crate::services::grants::record(state, "granted", &info, Some("The mailbox was connected"));
        events::emit(state.bus(), &crate::services::grants::GrantsChanged {});
    }
    if had_mail {
        let mut check = check_state(state, &mailbox).await;
        check.needs_sign_in = false;
        check.error = None;
        save_check_state(state, &mailbox, &check).await?;
    } else {
        forget_progress(state, &mailbox).await?;
    }
    // Who "me" is, in every Nandi run (editable in My role)
    let store = state.store().clone();
    let address = identity.email.clone();
    let name = profile.name_and_title(identity.name.as_deref());
    match tokio::task::spawn_blocking(move || {
        crate::services::builtin_agents::note_identity(&store, name.as_deref(), &address)
            .and_then(|_| profile::note_profile(&store, &profile))
    })
    .await
    {
        Ok(Ok(_)) => {}
        Ok(Err(e)) => log::warn!("Couldn't note the mailbox owner in My role: {e}"),
        Err(e) => log::warn!("Noting the mailbox owner failed: {e}"),
    }
    // The first mailbox is this Nandi's identity; the free trial links to it
    match crate::services::identity::lock_from_mail(state, &mailbox, now()) {
        Ok(Some(_)) => crate::services::llm_trial::link_soon(state),
        Ok(None) => {}
        Err(e) => log::warn!("Couldn't lock this Nandi's identity: {e}"),
    }
    log::info!("Connected {} for Nandi", provider.name());
    emit_changed(state);
    check_soon(state);
    Ok(())
}

/// Moves a finished sign-in from the provider's sign-in entry to the
/// mailbox's own entry
fn move_sign_in(state: &AppState, pending: &str, mailbox: &MailboxId) -> Result<(), String> {
    let saved = |e: String| format!("Signed in, but couldn't save your sign-in ({e})");
    let token = state
        .secrets()
        .read(pending)
        .map_err(saved)?
        .ok_or_else(|| saved("the sign-in is gone".to_string()))?;
    state
        .secrets()
        .set(&mailbox.token_entry(), &token)
        .map_err(saved)?;
    oauth::forget(pending, state.secrets())
}

async fn forget_progress(state: &AppState, mailbox: &MailboxId) -> Result<(), String> {
    let keys = [
        mailbox.cursor_key(),
        mailbox.state_key(),
        mailbox.backfill_key(),
    ];
    state
        .db()
        .call(move |conn| {
            for key in &keys {
                db::delete_setting(conn, key)?;
            }
            Ok(())
        })
        .await
}

/// `mailbox` stopped reading mail: grants naming it lose it (one that named
/// only it goes), and the provider's mail grants go with its last mailbox
fn revoke_for(state: &AppState, mailbox: &MailboxId, why: &str) -> Result<(), String> {
    use crate::services::grants::{record, GrantsChanged};
    let provider = mailbox.provider;
    let still_reading = email_settings(state)
        .mailboxes()
        .any(|a| a.provider == provider && !a.is(mailbox));
    if still_reading {
        let (removed, narrowed) = state.grants().drop_mailbox(provider.id(), &mailbox.email)?;
        for gone in &removed {
            record(state, "removed", gone, Some(why));
        }
        for less in &narrowed {
            record(state, "changed", less, Some(why));
        }
        if !removed.is_empty() || !narrowed.is_empty() {
            events::emit(state.bus(), &GrantsChanged {});
        }
        return Ok(());
    }
    for gone in state.grants().revoke_connector(provider.id())? {
        record(state, "removed", &gone, Some(why));
    }
    events::emit(state.bus(), &GrantsChanged {});
    Ok(())
}

/// Signs one account out: its keyring entries, cursors and the account.
/// The provider's grants go with its last mailbox, a drive's or calendar's
/// with the last account that reads it.
pub async fn disconnect(state: &AppState, mailbox: MailboxId) -> Result<EmailStatus, String> {
    let provider = mailbox.provider;
    let known = email_settings(state).account(&mailbox).cloned();
    oauth::forget(&mailbox.token_entry(), state.secrets())?;
    forget_progress(state, &mailbox).await?;
    for family in AccountFamily::ALL {
        crate::services::workspace::forget(state, &mailbox, family).await?;
    }
    update_config(state, |config| {
        if let Some(email) = config.email.as_mut() {
            email.accounts.retain(|a| !a.is(&mailbox));
        }
    })?;
    revoke_for(state, &mailbox, "The mailbox was disconnected")?;
    for family in AccountFamily::ALL {
        if known.as_ref().is_some_and(|a| a.read(family).is_some()) {
            crate::services::workspace::stopped(state, AccountKind::of(provider, family))?;
        }
    }
    log::info!("Disconnected a {} account", provider.name());
    emit_changed(state);
    Ok(status(state).await)
}

/// Stops reading an account's files or calendar (adding one is a sign-in:
/// [`start_sign_in`] with everything the account reads, plus it). Its
/// cursors go, and the drive's or calendar's grants with the last account
/// that reads it.
pub async fn set_reads(
    state: &AppState,
    mailbox: MailboxId,
    reads: Reads,
) -> Result<EmailStatus, String> {
    let account = email_settings(state)
        .account(&mailbox)
        .cloned()
        .ok_or_else(|| not_connected(&mailbox))?;
    let wants = account.wants();
    if !wants.covers(reads) {
        return Err("Sign in to the account to let Nandi read more of it".into());
    }
    if wants.mail != reads.mail || reads.is_empty() {
        return Err("To stop reading this account's mail, sign the account out".into());
    }
    let dropped: Vec<AccountFamily> = AccountFamily::ALL
        .into_iter()
        .filter(|family| wants.has(*family) && !reads.has(*family))
        .collect();
    if dropped.is_empty() {
        return Ok(status(state).await);
    }
    update_config(state, |config| {
        if let Some(known) = config.email.as_mut().and_then(|e| e.account_mut(&mailbox)) {
            for family in &dropped {
                known.set_read(*family, None);
            }
        }
    })?;
    for family in dropped {
        crate::services::workspace::forget(state, &mailbox, family).await?;
        crate::services::workspace::stopped(state, AccountKind::of(mailbox.provider, family))?;
    }
    emit_changed(state);
    Ok(status(state).await)
}

pub async fn set_paused(
    state: &AppState,
    mailbox: MailboxId,
    paused: bool,
) -> Result<EmailStatus, String> {
    let mut found = false;
    update_config(state, |config| {
        if let Some(account) = config.email.as_mut().and_then(|e| e.account_mut(&mailbox)) {
            account.paused = paused;
            found = true;
        }
    })?;
    if !found {
        return Err(not_connected(&mailbox));
    }
    emit_changed(state);
    if !paused {
        check_soon(state);
    }
    Ok(status(state).await)
}

pub async fn set_settings(
    state: &AppState,
    input: EmailSettingsInput,
) -> Result<EmailStatus, String> {
    let watch = settings::validate(input.interval_minutes, &input.watch)?;
    update_config(state, |config| {
        let email = config.email.get_or_insert_with(EmailSettings::default);
        email.interval_minutes = input.interval_minutes;
        email.watch = watch;
        email.backfill = input.backfill;
    })?;
    state.email().schedule_next(input.interval_minutes);
    emit_changed(state);
    Ok(status(state).await)
}

/// The error for a mailbox that isn't connected
pub(crate) fn not_connected(mailbox: &MailboxId) -> String {
    format!(
        "{} isn't connected as {}",
        mailbox.email,
        mailbox.provider.name()
    )
}

/// Checks now, in the background
pub async fn check_now(state: &AppState) -> EmailStatus {
    check_soon(state);
    let mut status = status(state).await;
    status.checking = true;
    status
}

fn check_soon(state: &AppState) {
    if !state.email().auto_check.load(Ordering::SeqCst) {
        return;
    }
    let weak = state.downgrade();
    state.runtime().spawn(async move {
        if let Some(state) = weak.upgrade() {
            check_all(&state).await;
        }
    });
}

/// Reads the last [`READ_AGAIN_DAYS`] days again, in the background, after
/// any check that is going: the user's resync when something went wrong.
/// The change cursors stay where they are.
pub async fn read_again(state: &AppState) -> EmailStatus {
    if state.email().auto_check.load(Ordering::SeqCst) {
        let weak = state.downgrade();
        state.runtime().spawn(async move {
            if let Some(state) = weak.upgrade() {
                check_with(&state, CheckMode::Again).await;
            }
        });
    }
    let mut status = status(state).await;
    status.checking = true;
    status
}

/// What a check reads
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckMode {
    /// New mail since the cursors, which then move
    New,
    /// The last [`READ_AGAIN_DAYS`] days, whatever was handed over; the
    /// cursors don't move
    Again,
}

/// What one check did
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CheckOutcome {
    /// Emails handed over
    pub found: usize,
    pub run_id: Option<String>,
}

/// Reads every connected, unpaused mailbox Nandi may read
/// and hands all new mail over in one run. Cursors move only once the run
/// is queued, so mail is never skipped.
pub async fn check_all(state: &AppState) -> CheckOutcome {
    check_with(state, CheckMode::New).await
}

/// One check at a time: a due check skips while another runs, Read again
/// waits for it
async fn check_with(state: &AppState, mode: CheckMode) -> CheckOutcome {
    let email = state.email();
    let _one_check = match mode {
        CheckMode::New => match email.check_lock.try_lock() {
            Ok(guard) => guard,
            Err(_) => return CheckOutcome::default(),
        },
        CheckMode::Again => email.check_lock.lock().await,
    };
    let settings = email_settings(state);
    let accounts: Vec<EmailAccount> = granted(state, DEFAULT_AGENT)
        .into_iter()
        .filter(|a| !a.paused)
        .collect();
    email.schedule_next(settings.interval_minutes);
    if accounts.is_empty() {
        note_no_read_access(state, &settings).await;
        return CheckOutcome::default();
    }
    // The last hand-over still waits in Nandi's queue: another run would
    // only stack behind it. The cursors stay, so nothing is skipped.
    if mode == CheckMode::New {
        if let Some(run_id) = last_run_still_queued(state, &accounts).await {
            note_waiting(state, &accounts, &run_id).await;
            return CheckOutcome::default();
        }
    }
    email.checking.store(true, Ordering::SeqCst);
    emit_changed(state);
    let outcome = run_check(state, &settings, &accounts, mode).await;
    email.checking.store(false, Ordering::SeqCst);
    email.schedule_next(settings.interval_minutes);
    emit_changed(state);
    outcome
}

/// Connected, unpaused mailboxes Nandi's read grant doesn't cover say so
async fn note_no_read_access(state: &AppState, settings: &EmailSettings) {
    let readable: Vec<MailboxId> = granted(state, DEFAULT_AGENT)
        .iter()
        .map(EmailAccount::id)
        .collect();
    for account in settings.mailboxes().filter(|a| !a.paused) {
        let id = account.id();
        if readable.contains(&id) {
            continue;
        }
        let mut check = check_state(state, &id).await;
        if check.error.as_deref() == Some(NO_READ_ACCESS) {
            continue;
        }
        check.error = Some(NO_READ_ACCESS.to_string());
        check.last_checked_at = Some(now());
        if let Err(e) = save_check_state(state, &id, &check).await {
            log::warn!("Couldn't save the {} check: {e}", id.provider.name());
        }
    }
}

/// The newest email run these mailboxes handed over, if it is still
/// queued (followed through compaction and retries)
async fn last_run_still_queued(state: &AppState, accounts: &[EmailAccount]) -> Option<String> {
    let mut runs = Vec::new();
    for account in accounts {
        if let Some(run) = check_state(state, &account.id()).await.last_run_id {
            runs.push(run);
        }
    }
    state
        .db()
        .call(move |conn| {
            for run_id in runs {
                if let Some(run) = crate::services::run_waiter::newest_run(conn, &run_id)? {
                    if run.status == crate::model::RunStatus::Queued {
                        return Ok(Some(run.id));
                    }
                }
            }
            Ok(None)
        })
        .await
        .unwrap_or_else(|e| {
            log::warn!("Couldn't read the last email run: {e}");
            None
        })
}

/// Records that the check waited behind `run_id`
async fn note_waiting(state: &AppState, accounts: &[EmailAccount], run_id: &str) {
    log::info!("Email check waits: run {run_id} is still queued");
    for account in accounts {
        let id = account.id();
        let mut check = check_state(state, &id).await;
        check.waiting_on_run = Some(run_id.to_string());
        if let Err(e) = save_check_state(state, &id, &check).await {
            log::warn!("Couldn't save the {} check: {e}", id.provider.name());
        }
    }
}

async fn run_check(
    state: &AppState,
    settings: &EmailSettings,
    accounts: &[EmailAccount],
    mode: CheckMode,
) -> CheckOutcome {
    let setup = state.email().setup();
    let started = db::now_ms() / 1000;
    let again = mode == CheckMode::Again;
    let days = if again {
        READ_AGAIN_DAYS
    } else {
        READ_WINDOW_DAYS
    };
    let window_start = started - days * 24 * 60 * 60;
    let me: Vec<Identity> = settings
        .accounts
        .iter()
        .map(|a| Identity {
            name: a.name.clone(),
            email: a.email.clone(),
        })
        .collect();
    let my_addresses: Vec<String> = me.iter().map(|i| i.email.clone()).collect();
    let filter = filter::MailFilter::new(&my_addresses, &settings.watch);

    let mut headers = Vec::new();
    let mut cursors = Vec::new();
    let mut first_read = false;
    // Mailboxes read for the first time, and the oldest mail each listed
    let mut first_reads = Vec::new();
    let mut checked = Vec::new();
    // Which mailbox each email came from
    let mut came_from: HashMap<String, MailboxId> = HashMap::new();
    for account in accounts {
        let provider = account.provider;
        let id = account.id();
        let mut check = check_state(state, &id).await;
        // Read again lists the window as a first read would
        let cursor: Value = if again {
            Value::Null
        } else {
            load_setting(state, id.cursor_key()).await
        };
        let mailbox = Mailbox::new(account, &setup, state.secrets());
        match mailbox.changes(&cursor, window_start).await {
            Ok(changes) => {
                if cursor.is_null() && !again {
                    let oldest = changes.headers.iter().map(|h| h.at).min();
                    first_reads.push((id.clone(), oldest.unwrap_or(window_start)));
                }
                let mut found = changes.headers;
                // An expired cursor sends the provider back to the window:
                // mail already handed over is never read again
                if changes.restarted && !cursor.is_null() {
                    found.retain(|h| !handed_over_before(h.at, check.caught_up_to));
                }
                // Cheap signals first, then the per-message header lookup
                // for what's left (Outlook only)
                found.retain(|h| filter.keep(h));
                found.truncate(batch::MAX_BATCH * 2);
                mailbox.add_list_headers(&mut found).await;
                found.retain(|h| filter.keep(h));
                first_read |= cursor.is_null() && !again;
                came_from.extend(found.iter().map(|h| (h.id.clone(), id.clone())));
                headers.extend(found);
                if !again {
                    cursors.push((id.clone(), changes.cursor));
                }
                check.needs_sign_in = false;
                check.error = None;
            }
            Err(MailError::NeedsSignIn(reason)) => {
                log::warn!("{} needs a new sign-in: {reason}", provider.name());
                check.needs_sign_in = true;
                check.error = Some(reason);
            }
            Err(e) => {
                log::warn!("Checking {} failed: {e}", provider.name());
                check.error = Some(e.to_string());
            }
        }
        check.last_checked_at = Some(now());
        check.waiting_on_run = None;
        checked.push((id, check));
    }

    headers.sort_by_key(|h| std::cmp::Reverse(h.at));
    // Mail older than this was left out of the batch
    let cut_at = headers.get(batch::MAX_BATCH).map(|h| h.at);
    let omitted = headers.len().saturating_sub(batch::MAX_BATCH);
    headers.truncate(batch::MAX_BATCH);
    let mut outcome = CheckOutcome {
        found: headers.len(),
        run_id: None,
    };
    let handed_over = if headers.is_empty() {
        true
    } else {
        // Each line names its inbox only when there are several
        let inboxes: HashMap<String, String> = if accounts.len() > 1 {
            came_from
                .iter()
                .map(|(id, mailbox)| (id.clone(), mailbox.email.clone()))
                .collect()
        } else {
            HashMap::new()
        };
        let text = batch::Batch {
            me: &me,
            headers: &headers,
            omitted,
            first_read,
            window_days: READ_WINDOW_DAYS,
            backfill: false,
            again,
            inboxes: &inboxes,
        }
        .prompt();
        let plural = if headers.len() == 1 { "" } else { "s" };
        let title = if again {
            format!("Email: {} email{plural} read again", headers.len())
        } else {
            format!("Email: {} new email{plural}", headers.len())
        };
        match state.email().sink().submit(state, title, text).await {
            Ok(run_id) => {
                log::info!("Handed {} emails to Nandi", headers.len());
                outcome.run_id = Some(run_id);
                true
            }
            Err(e) => {
                log::warn!("Nandi couldn't take the email check: {e}");
                for (_, check) in checked.iter_mut().filter(|(_, c)| c.error.is_none()) {
                    check.error = Some(format!("Nandi couldn't start: {e}"));
                }
                outcome.found = 0;
                false
            }
        }
    };
    if handed_over {
        for (mailbox, cursor) in cursors {
            if let Err(e) = save_setting(state, mailbox.cursor_key(), cursor).await {
                log::warn!("Couldn't save the {} cursor: {e}", mailbox.provider.name());
            }
        }
        // The background read of older mail picks up where the first read
        // stopped: no email twice, none skipped
        for (mailbox, oldest) in first_reads {
            backfill::begin(state, &mailbox, backfill_start(oldest, cut_at)).await;
        }
        // Read again hands over nothing new: new mail still comes by the cursor
        for (_, check) in checked
            .iter_mut()
            .filter(|(_, c)| c.error.is_none() && !again)
        {
            check.caught_up_to = Some(started);
        }
    }
    for (mailbox, mut check) in checked {
        if check.error.is_none() {
            check.last_found = u32::try_from(
                headers
                    .iter()
                    .filter(|h| came_from.get(&h.id) == Some(&mailbox))
                    .count(),
            )
            .unwrap_or(u32::MAX);
            if outcome.run_id.is_some() && check.last_found > 0 {
                check.last_run_id = outcome.run_id.clone();
            }
        }
        if let Err(e) = save_check_state(state, &mailbox, &check).await {
            log::warn!("Couldn't save the {} check: {e}", mailbox.provider.name());
        }
    }
    outcome
}

/// Whether mail from `at` went to Nandi by the hand-over at
/// `caught_up_to` (with slack for mail that arrived during that check)
fn handed_over_before(at: i64, caught_up_to: Option<i64>) -> bool {
    caught_up_to.is_some_and(|up_to| at < up_to - CATCH_UP_SLACK_SECS)
}

/// Where the background read of older mail starts after a first read: the
/// oldest mail it listed, or just past the newest mail the batch left out
fn backfill_start(oldest_listed: i64, cut_at: Option<i64>) -> i64 {
    cut_at.map_or(oldest_listed, |cut| oldest_listed.max(cut + 1))
}

/// Checks every `interval` minutes while any mailbox is connected; the
/// first check comes shortly after launch and catches up from the cursor
pub fn start_scheduler(state: &AppState) {
    let email = state.email();
    *lock(&email.next_check) = Some(now() + FIRST_CHECK_AFTER.as_millis() as f64);
    let weak = state.downgrade();
    state.runtime().spawn(async move {
        let mut next_backfill = tokio::time::Instant::now() + backfill::BACKFILL_EVERY;
        loop {
            let Some(state) = weak.upgrade() else {
                break;
            };
            let due = lock(&state.email().next_check).is_some_and(|at| at <= now());
            // Each pass in its own task: a panic in one is logged and the
            // loop goes on to the next
            if due {
                let checking = state.clone();
                let pass = state.runtime().spawn(async move {
                    check_all(&checking).await;
                });
                if let Err(e) = pass.await {
                    log::error!("The email check failed: {e}");
                    state.email().checking.store(false, Ordering::SeqCst);
                }
            } else if tokio::time::Instant::now() >= next_backfill {
                next_backfill = tokio::time::Instant::now() + backfill::BACKFILL_EVERY;
                let reading = state.clone();
                let pass = state.runtime().spawn(async move {
                    backfill::pass(&reading).await;
                });
                if let Err(e) = pass.await {
                    log::error!("The background read of older mail failed: {e}");
                }
            }
            let email = state.email().clone();
            drop(state);
            let _ = tokio::time::timeout(TICK, email.wake.notified()).await;
        }
    });
}
