//! The Lock box's own lock: set up with a password and a recovery phrase,
//! unlock for a time, lock, a new password from the phrase, and reset.
//!
//! ```text
//! set up:  password ─▶ start_setup: new box key + 24-word phrase (shown once)
//!          3 words back ─▶ finish_setup: every key's value sealed in place,
//!                          the header saved, the box unlocked
//! unlock:  password ─▶ open_with_password ─▶ [slice 2: a second step] ─▶ keep_open
//!          the box key in memory only, for the unlock time; then dropped
//! ```
//!
//! Until the box is set up and unlocked no key is released or added. The
//! crypto is pure, in `domain::lock_box_vault`; this module holds the
//! header row, the box key in memory, and the keychain.

use std::time::Duration;

use rand_core::{OsRng, RngCore};
use serde::Serialize;
use specta::Type;
use zeroize::Zeroizing;

use super::second_step::{self, SecondStep};
use super::{keychain_entry, store, RECORD_KIND};
use crate::db;
use crate::services::domain::lock_box_vault::{
    self as crypto, BoxKey, KdfParams, NewBox, SealedKind, VaultHeader, DEFAULT_UNLOCK_MINUTES,
};
use crate::services::inbox::audit::{self, Decided};
use crate::services::AppState;

/// What the person types to reset the box
pub const RESET_CONFIRM: &str = "RESET";
/// How many of the phrase's words setting up asks back
const WORDS_ASKED: usize = 3;
/// The record's item for the box itself
const RECORD_ITEM: &str = "lock box";

pub(super) const NOT_SET_UP: &str = "Set up the Lock box's password first";
pub(super) const LOCKED: &str = "Unlock the Lock box first";

/// The box's state, for Settings › Lock box
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct VaultStatus {
    /// Whether it has a password (and so a box key)
    pub set_up: bool,
    /// When the open box locks again (epoch ms); `None`: locked
    #[specta(type = Option<f64>)]
    pub unlocked_until: Option<i64>,
    /// How long an unlock lasts
    pub unlock_minutes: u32,
    /// What unlocking asks for after the password
    pub second_step: SecondStep,
    /// Its name here: `Windows Hello`, the paired phone's name
    pub second_step_name: Option<String>,
}

/// The recovery phrase, shown once, and the places of the words asked back
#[derive(Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SetupPhrase {
    pub words: Vec<String>,
    /// 1-based
    pub ask: Vec<u32>,
}

impl std::fmt::Debug for SetupPhrase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SetupPhrase")
            .field("words", &"[hidden]")
            .field("ask", &self.ask)
            .finish()
    }
}

/// A set-up waiting for the phrase's words back: in memory only
pub(super) struct PendingSetup {
    made: NewBox,
    /// 0-based places of the words asked
    ask: [usize; WORDS_ASKED],
}

async fn header(state: &AppState) -> Result<Option<(VaultHeader, u32)>, String> {
    state.db().call(|conn| store::header(conn)).await
}

/// Runs Argon2id (a quarter of a second and 256 MiB) off the async threads
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| format!("The Lock box stopped: {e}"))?
}

pub async fn status(state: &AppState) -> Result<VaultStatus, String> {
    let header = header(state).await?;
    let (second_step, second_step_name) = second_step::current(state).await;
    Ok(VaultStatus {
        set_up: header.is_some(),
        unlocked_until: state.lock_box().box_open_until(),
        unlock_minutes: header.map_or(DEFAULT_UNLOCK_MINUTES, |(_, minutes)| minutes),
        second_step,
        second_step_name,
    })
}

/// The box key while the box is open; else why not, for the person
pub(super) async fn require_open(state: &AppState) -> Result<BoxKey, String> {
    if let Some(key) = state.lock_box().box_key() {
        return Ok(key);
    }
    Err(if header(state).await?.is_some() {
        LOCKED
    } else {
        NOT_SET_UP
    }
    .to_string())
}

/// Three different places in the phrase, in order
fn three_places() -> [usize; WORDS_ASKED] {
    let mut places: Vec<usize> = Vec::with_capacity(WORDS_ASKED);
    while places.len() < WORDS_ASKED {
        let place = (OsRng.next_u32() as usize) % crypto::PHRASE_WORDS;
        if !places.contains(&place) {
            places.push(place);
        }
    }
    places.sort_unstable();
    [places[0], places[1], places[2]]
}

/// Setting up, step 1: a new box key and its recovery phrase, kept in
/// memory until the person gives 3 of its words back
pub async fn start_setup(state: &AppState, password: String) -> Result<SetupPhrase, String> {
    let password = Zeroizing::new(password);
    if header(state).await?.is_some() {
        return Err("The Lock box is already set up".to_string());
    }
    settle_staging(state, None).await;
    if let Some(problem) = crypto::password_problem(&password) {
        return Err(problem);
    }
    let made =
        blocking(move || VaultHeader::create(&password, KdfParams::current(), &mut OsRng)).await?;
    let ask = three_places();
    let phrase = SetupPhrase {
        words: made.phrase.words().into_iter().map(String::from).collect(),
        ask: ask.iter().map(|place| *place as u32 + 1).collect(),
    };
    state
        .lock_box()
        .set_pending(Some(PendingSetup { made, ask }));
    Ok(phrase)
}

/// Setting up, step 2: the 3 words back. Every key's value is sealed in
/// place, the header is saved, and the box is open.
pub async fn finish_setup(state: &AppState, words: Vec<String>) -> Result<VaultStatus, String> {
    let lock_box = state.lock_box();
    let pending = lock_box
        .take_pending()
        .ok_or("Start setting up the Lock box again")?;
    let phrase = pending.made.phrase.words();
    let right = words.len() == WORDS_ASKED
        && pending
            .ask
            .iter()
            .zip(&words)
            .all(|(place, word)| phrase[*place] == word.trim().to_lowercase());
    if !right {
        lock_box.set_pending(Some(pending));
        return Err(
            "Those words don't match your recovery phrase. Check what you wrote down".to_string(),
        );
    }
    seal_keys_and_save(state, &pending.made).await?;
    keep_open(state, pending.made.key.clone()).await?;
    log::info!("Lock box: set up");
    audit::record(
        state,
        Decided::new(RECORD_KIND, RECORD_ITEM, "set up")
            .subject("the Lock box's password and recovery phrase".to_string()),
    );
    status(state).await
}

/// Setting up in managed mode with no recovery phrase: permitted only when
/// the organization's policy sets `secrets.lock_box_phrase: optional`.
/// Recovery is IT's job (re-enter the tokens).
pub async fn setup_without_phrase(
    state: &AppState,
    password: String,
) -> Result<VaultStatus, String> {
    if crate::services::managed_policy::lock_box_phrase_mode()
        != crate::services::domain::managed_policy::PhraseMode::Optional
    {
        return Err(
            "A recovery phrase is required to set up the Lock box unless your organization allows skipping it"
                .to_string(),
        );
    }
    let password = Zeroizing::new(password);
    if header(state).await?.is_some() {
        return Err("The Lock box is already set up".to_string());
    }
    if let Some(problem) = crypto::password_problem(&password) {
        return Err(problem);
    }
    let made =
        blocking(move || VaultHeader::create(&password, KdfParams::current(), &mut OsRng)).await?;
    seal_keys_and_save(state, &made).await?;
    keep_open(state, made.key.clone()).await?;
    log::info!("Lock box: set up without recovery phrase (managed policy)");
    audit::record(
        state,
        Decided::new(RECORD_KIND, RECORD_ITEM, "set up")
            .subject("the Lock box's password (recovery phrase skipped by org policy)".to_string()),
    );
    status(state).await
}

/// The staging entry a key's sealed value waits in. `:` can't be in a key's
/// name, so no entry is ever named like one.
fn staging_entry(entry: &str) -> String {
    format!("{entry}:staging")
}

/// Seals each key's plain value, then saves the header.
///
/// Crash-safe: every sealed value is written to a staging entry first, the
/// real entries untouched. The header is saved only when all of them are
/// there, and that is the commit point: after it, the staged values are
/// copied over the real entries ([`settle_staging`] finishes that after a
/// crash). Before it, any failure deletes the staging entries and nothing
/// is set up.
async fn seal_keys_and_save(state: &AppState, made: &NewBox) -> Result<(), String> {
    let secrets = state.secrets().clone();
    let mut staged: Vec<(String, Zeroizing<String>)> = Vec::new();
    let clear = |staged: &[(String, Zeroizing<String>)]| {
        for (entry, _) in staged {
            if let Err(e) = secrets.delete(&staging_entry(entry)) {
                log::warn!("Lock box: couldn't clear {entry}'s staging entry: {e}");
            }
        }
    };
    for row in super::rows(state).await? {
        let entry = keychain_entry(&row.keychain_id);
        let plain = match secrets.read(&entry) {
            Ok(Some(plain)) => Zeroizing::new(plain),
            Ok(None) => continue,
            Err(e) => {
                clear(&staged);
                return Err(e);
            }
        };
        let done = crypto::seal(
            &made.key,
            &row.keychain_id,
            row.sealed_as,
            &plain,
            &mut OsRng,
        )
        .map(Zeroizing::new)
        .and_then(|value| secrets.set(&staging_entry(&entry), &value).map(|()| value));
        match done {
            Ok(value) => staged.push((entry, value)),
            Err(e) => {
                // This one may be half written
                staged.push((entry, Zeroizing::new(String::new())));
                clear(&staged);
                return Err(e);
            }
        }
    }
    let (header, now) = (made.header.clone(), db::now_ms());
    let saved = state
        .db()
        .call(move |conn| store::insert_header(conn, &header, DEFAULT_UNLOCK_MINUTES, now))
        .await;
    match saved {
        Ok(true) => {}
        Ok(false) => {
            clear(&staged);
            return Err("The Lock box is already set up".to_string());
        }
        Err(e) => {
            clear(&staged);
            return Err(e);
        }
    }
    // From memory, not read back: a staging entry gone missing can't leave
    // a plain value behind
    for (entry, value) in &staged {
        promote(&secrets, entry, value);
    }
    Ok(())
}

/// Copies a sealed value over its real entry, then deletes the staging
/// entry. A failure leaves the staging entry for [`settle_staging`].
fn promote(secrets: &crate::services::secrets::Secrets, entry: &str, value: &str) {
    let done = secrets
        .set(entry, value)
        .and_then(|()| secrets.delete(&staging_entry(entry)));
    if let Err(e) = done {
        log::warn!("Lock box: couldn't finish sealing {entry}, will retry: {e}");
    }
}

/// Cleans up after a set-up that stopped halfway. Before the box is set up
/// (`key` is `None`) staged values were never committed, so they go. Once
/// it is, the next unlock finishes them, but only a staged value this
/// box's key opens, over a real entry it doesn't open (still the plain
/// value): a staging entry from an older set-up, or one left after the real
/// entry was sealed or changed since, is deleted, never copied.
async fn settle_staging(state: &AppState, key: Option<&BoxKey>) {
    let Ok(rows) = super::rows(state).await else {
        return;
    };
    let secrets = state.secrets();
    let mut left: Vec<String> = Vec::new();
    for row in rows {
        let entry = keychain_entry(&row.keychain_id);
        let staging = staging_entry(&entry);
        let Some(key) = key else {
            if let Err(e) = secrets.delete(&staging) {
                log::warn!("Lock box: couldn't clear {entry}'s staging entry: {e}");
            }
            continue;
        };
        let Ok(Some(staged)) = secrets.read(&staging) else {
            continue;
        };
        let staged = Zeroizing::new(staged);
        let opens = |value: &str| crypto::open(key, &row.keychain_id, row.sealed_as, value).is_ok();
        if !opens(&staged) {
            // Maybe sealed for another row on the same slot
            left.push(entry);
            continue;
        }
        match secrets.read(&entry) {
            Ok(Some(real)) if opens(&real) => {}
            Ok(_) => {
                promote(secrets, &entry, &staged);
                continue;
            }
            Err(_) => continue,
        }
        left.push(entry);
    }
    for entry in left {
        if let Err(e) = secrets.delete(&staging_entry(&entry)) {
            log::warn!("Lock box: couldn't clear {entry}'s staging entry: {e}");
        }
    }
}

/// Keeps the box key in memory for the box's unlock time; returns when it
/// locks again. A timer drops it then, as do Lock now and quitting.
async fn keep_open(state: &AppState, key: BoxKey) -> Result<f64, String> {
    let minutes = header(state)
        .await?
        .map_or(DEFAULT_UNLOCK_MINUTES, |(_, minutes)| minutes);
    let lock_box = state.lock_box().clone();
    let until = lock_box.open_box(key, minutes);
    if let Ok(runtime) = tokio::runtime::Handle::try_current() {
        runtime.spawn(async move {
            tokio::time::sleep(Duration::from_secs(u64::from(minutes) * 60)).await;
            lock_box.close_box_if_due();
        });
    }
    Ok(until as f64)
}

/// The box key, if `password` opens this box. Nothing is kept: [`unlock`]
/// asks the second step before [`keep_open`].
pub async fn open_with_password(state: &AppState, password: String) -> Result<BoxKey, String> {
    let password = Zeroizing::new(password);
    let (header, _) = header(state).await?.ok_or_else(|| NOT_SET_UP.to_string())?;
    let key = blocking(move || header.open_with_password(&password)).await?;
    settle_staging(state, Some(&key)).await;
    Ok(key)
}

/// Unlocks the box with its password, then the second step
/// ([`second_step`]), for its unlock time. Returns when it locks again
/// (epoch ms). A second step that fails keeps the box locked; the key it
/// opened is dropped (and wiped).
pub async fn unlock(state: &AppState, password: String) -> Result<f64, String> {
    let key = open_with_password(state, password).await?;
    let minutes = header(state)
        .await?
        .map_or(DEFAULT_UNLOCK_MINUTES, |(_, minutes)| minutes);
    let how = match second_step::verify(state, minutes).await {
        Ok(how) => how,
        Err(why) => {
            audit::record(
                state,
                Decided::new(RECORD_KIND, RECORD_ITEM, "not unlocked")
                    .subject("the Lock box".to_string())
                    .note(Some(&why)),
            );
            return Err(why);
        }
    };
    let until = keep_open(state, key).await?;
    audit::record(
        state,
        Decided::new(RECORD_KIND, RECORD_ITEM, "unlocked")
            .subject("the Lock box".to_string())
            .by(format!(
                "{} with the box's password and {how}",
                crate::services::chat::decider(state)
            )),
    );
    Ok(until)
}

/// Locks the box now: the box key is dropped from memory
pub fn lock(state: &AppState) {
    state.lock_box().close_box();
}

/// A forgotten password: the recovery phrase opens the box, and `password`
/// becomes its new password. The box is open after.
pub async fn recover(state: &AppState, phrase: String, password: String) -> Result<f64, String> {
    let (phrase, password) = (Zeroizing::new(phrase), Zeroizing::new(password));
    if let Some(problem) = crypto::password_problem(&password) {
        return Err(problem);
    }
    let (header, _) = header(state).await?.ok_or_else(|| NOT_SET_UP.to_string())?;
    let (key, changed) = blocking(move || {
        let key = header.open_with_phrase(&phrase)?;
        let changed = header.with_password(&key, &password, &mut OsRng)?;
        Ok((key, changed))
    })
    .await?;
    let now = db::now_ms();
    state
        .db()
        .call(move |conn| store::set_password(conn, &changed.password, now))
        .await?;
    settle_staging(state, Some(&key)).await;
    let until = keep_open(state, key).await?;
    audit::record(
        state,
        Decided::new(RECORD_KIND, RECORD_ITEM, "new password")
            .subject("the Lock box's password, set with its recovery phrase".to_string()),
    );
    Ok(until)
}

/// Deletes every Lock box value (keys and passwords, from the keychain and
/// `state.db`) and the box's password: for a lost password and phrase.
/// `confirm` is [`RESET_CONFIRM`], typed.
pub async fn reset(state: &AppState, confirm: String) -> Result<(), String> {
    if confirm.trim() != RESET_CONFIRM {
        return Err(format!(
            "Type {RESET_CONFIRM} to delete everything in the Lock box"
        ));
    }
    let lock_box = state.lock_box();
    lock_box.close_box();
    lock_box.set_pending(None);
    let secrets = state.secrets().clone();
    for row in state.db().call(|conn| store::all(conn)).await? {
        let entry = keychain_entry(&row.keychain_id);
        secrets.delete(&staging_entry(&entry))?;
        secrets.delete(&entry)?;
        if let Some(name) = &row.name {
            lock_box.lock(name);
        }
    }
    state
        .db()
        .call(|conn| {
            store::delete_all(conn)?;
            store::delete_all_sign_ins(conn)?;
            store::delete_header(conn)
        })
        .await?;
    log::info!("Lock box: reset");
    audit::record(
        state,
        Decided::new(RECORD_KIND, RECORD_ITEM, "reset")
            .subject("every key and password in the Lock box deleted".to_string()),
    );
    Ok(())
}

/// How long an unlock lasts, from the next unlock
pub async fn set_unlock_minutes(state: &AppState, minutes: u32) -> Result<(), String> {
    if let Some(problem) = crypto::unlock_minutes_problem(minutes) {
        return Err(problem);
    }
    let now = db::now_ms();
    let changed = state
        .db()
        .call(move |conn| store::set_unlock_minutes(conn, minutes, now))
        .await?;
    if changed {
        Ok(())
    } else {
        Err(NOT_SET_UP.to_string())
    }
}

/// `plain` sealed for keychain entry `name`
pub(super) fn seal(
    key: &BoxKey,
    name: &str,
    kind: SealedKind,
    plain: &str,
) -> Result<String, String> {
    crypto::seal(key, name, kind, plain, &mut OsRng)
}
