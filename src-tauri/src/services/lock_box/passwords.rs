//! Passwords in the Lock box: a site, a username and a password, imported
//! from a browser's or a password manager's CSV export.
//!
//! The site is kept as it is (the login's bound host in
//! `lock_box_entries`), so the list shows it while the box is locked. The
//! username is sealed in the same row, and the password is sealed in the keychain entry
//! `nandi.lockbox.<id>`. The CSV is read on the host into memory, never
//! copied or logged, and Nandi offers to delete the file after.
//!
//! Slice 1 keeps them; nothing releases them yet (browser sign-in comes
//! later, through the same rules as a key).

use std::path::PathBuf;

use serde::Serialize;
use specta::Type;
use zeroize::Zeroizing;

use super::store::{self, EntryRow};
use super::{keychain_entry, vault, RECORD_KIND};
use crate::db;
use crate::services::domain::lock_box::{
    EntryKind, KeyAuth, KeyRules, LockLevel, DEFAULT_UNLOCK_MINUTES,
};
use crate::services::domain::lock_box_vault::{self as crypto, BoxKey, SealedKind};
use crate::services::domain::password_csv::{self, CsvLogin, ParsedCsv, Skipped};
use crate::services::inbox::audit::{self, Decided};
use crate::services::AppState;

/// The biggest CSV read: an export of thousands of passwords is far less
const MAX_CSV_BYTES: u64 = 10 * 1024 * 1024;
/// A password's ID starts with this: `login.<32 hex digits>`
const ID_PREFIX: &str = "login.";

/// One password as the Lock box page shows it. Never the password.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PasswordView {
    pub id: String,
    pub site: String,
    pub title: Option<String>,
    /// `None` while the box is locked
    pub username: Option<String>,
    #[specta(type = f64)]
    pub updated_at: i64,
}

/// One row of a CSV, before it is imported. Never its password.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ImportRow {
    #[specta(type = f64)]
    pub line: u64,
    pub site: String,
    pub title: Option<String>,
    pub username: String,
    /// A password for this site and username is in the box already
    pub saved: bool,
}

/// What importing a CSV would do
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ImportPreview {
    pub rows: Vec<ImportRow>,
    pub skipped: Vec<Skipped>,
}

/// What importing did
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ImportDone {
    pub added: u32,
    pub updated: u32,
    /// Already saved, and left as they were
    pub kept: u32,
    pub skipped: u32,
}

/// A saved password's row, with its username opened
struct Saved {
    row: EntryRow,
    username: Option<Zeroizing<String>>,
}

async fn rows(state: &AppState) -> Result<Vec<EntryRow>, String> {
    state.db().call(|conn| store::logins(conn)).await
}

/// Every saved password, with its username opened when `key` is given
async fn saved(state: &AppState, key: Option<&BoxKey>) -> Result<Vec<Saved>, String> {
    Ok(rows(state)
        .await?
        .into_iter()
        .map(|row| Saved {
            username: key.and_then(|key| {
                let sealed = row.username.as_deref()?;
                crypto::open(key, &row.keychain_id, SealedKind::Username, sealed).ok()
            }),
            row,
        })
        .collect())
}

/// Every password by site; usernames only while the box is open
pub async fn list(state: &AppState) -> Result<Vec<PasswordView>, String> {
    let key = state.lock_box().box_key();
    Ok(saved(state, key.as_ref())
        .await?
        .into_iter()
        .map(|saved| PasswordView {
            site: saved.row.site().unwrap_or_default().to_string(),
            id: saved.row.id,
            title: saved.row.title,
            username: saved.username.map(|u| u.to_string()),
            updated_at: saved.row.updated_at,
        })
        .collect())
}

/// Reads and parses the CSV at `path`, on the host, into memory only
async fn read_csv(path: String) -> Result<ParsedCsv, String> {
    tokio::task::spawn_blocking(move || {
        let path = PathBuf::from(path);
        let size = std::fs::metadata(&path)
            .map_err(|_| "Couldn't read that file".to_string())?
            .len();
        if size > MAX_CSV_BYTES {
            return Err("That file is too big for a password export".to_string());
        }
        let bytes = Zeroizing::new(
            std::fs::read(&path).map_err(|_| "Couldn't read that file".to_string())?,
        );
        let text = std::str::from_utf8(&bytes)
            .map_err(|_| "That file isn't text: export your passwords as a CSV".to_string())?;
        password_csv::parse(text)
    })
    .await
    .map_err(|e| format!("Couldn't read that file: {e}"))?
}

/// The saved password for `login`'s site and username
fn saved_for<'a>(saved: &'a [Saved], login: &CsvLogin) -> Option<&'a Saved> {
    saved.iter().find(|s| {
        s.row.site() == Some(login.site.as_str())
            && s.username.as_deref().map(String::as_str) == Some(login.username.as_str())
    })
}

/// What importing the CSV at `path` would add, and what it would skip.
/// The box must be open, to find the passwords saved already.
pub async fn preview_import(state: &AppState, path: String) -> Result<ImportPreview, String> {
    let key = vault::require_open(state).await?;
    let parsed = read_csv(path).await?;
    let saved = saved(state, Some(&key)).await?;
    let rows = parsed
        .logins
        .iter()
        .map(|login| ImportRow {
            line: login.line,
            site: login.site.clone(),
            title: login.title.clone(),
            username: login.username.to_string(),
            saved: saved_for(&saved, login).is_some(),
        })
        .collect();
    Ok(ImportPreview {
        rows,
        skipped: parsed.skipped,
    })
}

fn new_id() -> String {
    format!("{ID_PREFIX}{}", uuid::Uuid::new_v4().simple())
}

/// Imports the CSV at `path`: each new site and username is added; one
/// saved already gets the file's password when `update_saved`, else is
/// kept as it was
pub async fn import(
    state: &AppState,
    path: String,
    update_saved: bool,
) -> Result<ImportDone, String> {
    let key = vault::require_open(state).await?;
    let parsed = read_csv(path.clone()).await?;
    let saved = saved(state, Some(&key)).await?;
    let mut done = ImportDone {
        added: 0,
        updated: 0,
        kept: 0,
        skipped: parsed.skipped.len() as u32,
    };
    for login in &parsed.logins {
        match saved_for(&saved, login) {
            Some(existing) if update_saved => {
                let id = existing.row.id.clone();
                let slot = &existing.row.keychain_id;
                let sealed = vault::seal(&key, slot, SealedKind::Password, &login.password)?;
                state.secrets().set(&keychain_entry(slot), &sealed)?;
                let now = db::now_ms();
                state
                    .db()
                    .call(move |conn| store::touched(conn, &id, now))
                    .await?;
                done.updated += 1;
            }
            Some(_) => done.kept += 1,
            None => {
                add(state, &key, login).await?;
                done.added += 1;
            }
        }
    }
    state.lock_box().set_imported(Some(PathBuf::from(path)));
    log::info!(
        "Lock box: passwords imported ({} added, {} updated, {} kept, {} skipped)",
        done.added,
        done.updated,
        done.kept,
        done.skipped
    );
    audit::record(
        state,
        Decided::new(RECORD_KIND, "passwords", "imported").subject(format!(
            "passwords from a CSV: {} added, {} updated, {} kept, {} skipped",
            done.added, done.updated, done.kept, done.skipped
        )),
    );
    Ok(done)
}

/// One new password: sealed into the keychain, then its row
async fn add(state: &AppState, key: &BoxKey, login: &CsvLogin) -> Result<(), String> {
    let id = new_id();
    let entry = keychain_entry(&id);
    let password = vault::seal(key, &id, SealedKind::Password, &login.password)?;
    let username = vault::seal(key, &id, SealedKind::Username, &login.username)?;
    state.secrets().set(&entry, &password)?;
    let now = db::now_ms();
    let row = EntryRow {
        keychain_id: id.clone(),
        id,
        name: None,
        sealed_as: SealedKind::Password,
        title: login.title.clone(),
        username: Some(username),
        url: Some(format!("https://{}", login.site)),
        notes: None,
        rules: KeyRules {
            kind: EntryKind::Login,
            hosts: vec![login.site.clone()],
            agents: Vec::new(),
            lock: LockLevel::Ask,
            unlock_minutes: DEFAULT_UNLOCK_MINUTES,
            header: None,
            auth: KeyAuth::Header,
        },
        created_at: now,
        updated_at: now,
        last_used_at: None,
        last_used_by: None,
        last_used_host: None,
    };
    let added = state.db().call(move |conn| store::insert(conn, &row)).await;
    let problem = match added {
        Ok(true) => return Ok(()),
        Ok(false) => "That password is in the Lock box already".to_string(),
        Err(e) => e,
    };
    // No row, so no value either
    let _ = state.secrets().delete(&entry);
    Err(problem)
}

/// Removes a password: its keychain entry, then its row
pub async fn delete(state: &AppState, id: String) -> Result<(), String> {
    let Some(row) = rows(state)
        .await?
        .into_iter()
        .find(|row| id.starts_with(ID_PREFIX) && row.id == id)
    else {
        return Err("There is no such password in the Lock box".to_string());
    };
    state.secrets().delete(&keychain_entry(&row.keychain_id))?;
    let gone = id.clone();
    state
        .db()
        .call(move |conn| store::delete(conn, &gone))
        .await?;
    audit::record(
        state,
        Decided::new(RECORD_KIND, "passwords", "deleted")
            .subject(format!("a password for {}", row.site().unwrap_or_default())),
    );
    Ok(())
}

/// Deletes the CSV file imported last, which still holds every password
/// in plain text. Only that file: nothing else can be named here.
pub async fn delete_imported_file(state: &AppState) -> Result<(), String> {
    let Some(path) = state.lock_box().set_imported(None) else {
        return Err("There is no imported file to delete".to_string());
    };
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("Couldn't delete {}: {e}", path.display())),
    }
}
