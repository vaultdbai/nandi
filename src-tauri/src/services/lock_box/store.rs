//! The Lock box's rows in `state.db`: every entry's rules and its last use
//! (`lock_box_entries`, migration 020: keys and logins in one table), the
//! box's header (`lock_box_vault`) and the sign-ins always allowed
//! (`lock_box_sign_ins`, migration 016). Never a value or a key in plain
//! form: values are in the OS keychain, sealed.

use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::services::domain::lock_box::{EntryKind, KeyAuth, KeyHeader, KeyRules, LockLevel};
use crate::services::domain::lock_box_vault::{KdfParams, SealedKind, VaultHeader, WrappedKey};

/// One entry's row: a key (it has a `name`) or a login. Never its value,
/// which is in the keychain under `nandi.lockbox.<keychain_id>`.
///
/// A login carries the default rules (`ask`, no agents, no header) only to
/// fill the row: nothing applies key rules (lock level, agents, header) to a
/// login. A key is found by `name`, which a login has none of, and a login
/// is filled by `sign_in` under its own approval and always-allowed list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryRow {
    /// The row's identity
    pub id: String,
    /// The keychain entry (`nandi.lockbox.<keychain_id>`) and the seal's
    /// associated data. Never changes. The same as `id`, but for a key
    /// migrated from a name that a password's id shared (migration 020).
    pub keychain_id: String,
    /// The handle an agent passes as `key:"<name>"`; none for a login
    pub name: Option<String>,
    /// How the value in the keychain is sealed
    pub sealed_as: SealedKind,
    pub title: Option<String>,
    /// Sealed with the box key
    pub username: Option<String>,
    pub url: Option<String>,
    /// Sealed with the box key
    pub notes: Option<String>,
    pub rules: KeyRules,
    pub created_at: i64,
    pub updated_at: i64,
    pub last_used_at: Option<i64>,
    pub last_used_by: Option<String>,
    pub last_used_host: Option<String>,
}

impl EntryRow {
    /// A login's site: the one host it is bound to. A login bound to
    /// none is never filled.
    pub fn site(&self) -> Option<&str> {
        self.rules.hosts.first().map(String::as_str)
    }

    /// A key's name (its id for an entry without one)
    pub fn key_name(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.id)
    }
}

const COLUMNS: &str =
    "id, keychain_id, name, kind, sealed_as, title, username, url, notes, hosts, agents, \
     lock, unlock_minutes, header_name, header_prefix, auth, created_at, updated_at, \
     last_used_at, last_used_by, last_used_host";

fn bad(column: &str, what: String) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        0,
        rusqlite::types::Type::Text,
        format!("{column}: {what}").into(),
    )
}

fn read(row: &Row) -> rusqlite::Result<EntryRow> {
    let kind: String = row.get("kind")?;
    let sealed_as: String = row.get("sealed_as")?;
    let lock: String = row.get("lock")?;
    let hosts: String = row.get("hosts")?;
    let agents: String = row.get("agents")?;
    let auth: String = row.get("auth")?;
    let minutes: i64 = row.get("unlock_minutes")?;
    let header_name: Option<String> = row.get("header_name")?;
    let header_prefix: String = row.get("header_prefix")?;
    Ok(EntryRow {
        id: row.get("id")?,
        keychain_id: row.get("keychain_id")?,
        name: row.get("name")?,
        sealed_as: SealedKind::parse_stored(&sealed_as)
            .ok_or_else(|| bad("sealed_as", format!("unknown seal {sealed_as}")))?,
        title: row.get("title")?,
        username: row.get("username")?,
        url: row.get("url")?,
        notes: row.get("notes")?,
        rules: KeyRules {
            kind: EntryKind::parse(&kind)
                .ok_or_else(|| bad("kind", format!("unknown entry kind {kind}")))?,
            hosts: serde_json::from_str(&hosts).map_err(|e| bad("hosts", e.to_string()))?,
            agents: serde_json::from_str(&agents).map_err(|e| bad("agents", e.to_string()))?,
            lock: LockLevel::parse(&lock)
                .ok_or_else(|| bad("lock", format!("unknown lock {lock}")))?,
            unlock_minutes: u32::try_from(minutes).unwrap_or(1),
            header: header_name.map(|name| KeyHeader {
                name,
                prefix: header_prefix,
            }),
            auth: KeyAuth::parse(&auth)
                .ok_or_else(|| bad("auth", format!("unknown auth {auth}")))?,
        },
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
        last_used_at: row.get("last_used_at")?,
        last_used_by: row.get("last_used_by")?,
        last_used_host: row.get("last_used_host")?,
    })
}

fn json(list: &[String]) -> String {
    serde_json::to_string(list).unwrap_or_else(|_| "[]".to_string())
}

/// Every key (an entry with a name), by name
pub fn keys(conn: &Connection) -> rusqlite::Result<Vec<EntryRow>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM lock_box_entries WHERE name IS NOT NULL ORDER BY name"
    ))?;
    let rows = stmt.query_map([], read)?;
    rows.collect()
}

/// The key named `name`
pub fn key_named(conn: &Connection, name: &str) -> rusqlite::Result<Option<EntryRow>> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM lock_box_entries WHERE name = ?1"),
        [name],
        read,
    )
    .optional()
}

/// Every login, by site
pub fn logins(conn: &Connection) -> rusqlite::Result<Vec<EntryRow>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM lock_box_entries WHERE kind = 'login'
          ORDER BY json_extract(hosts, '$[0]'), created_at"
    ))?;
    let rows = stmt.query_map([], read)?;
    rows.collect()
}

/// Every entry, keys and logins: to take each value out of the keychain
pub fn all(conn: &Connection) -> rusqlite::Result<Vec<EntryRow>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM lock_box_entries ORDER BY created_at, id"
    ))?;
    let rows = stmt.query_map([], read)?;
    rows.collect()
}

/// A new entry; `false` when its id or its name is taken
pub fn insert(conn: &Connection, row: &EntryRow) -> rusqlite::Result<bool> {
    let rules = &row.rules;
    let header = rules.header.as_ref();
    let added = conn.execute(
        "INSERT OR IGNORE INTO lock_box_entries
             (id, keychain_id, name, kind, sealed_as, title, username, url, notes, hosts, agents,
              lock, unlock_minutes, header_name, header_prefix, auth, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
        params![
            row.id,
            row.keychain_id,
            row.name,
            rules.kind.as_str(),
            row.sealed_as.as_str(),
            row.title,
            row.username,
            row.url,
            row.notes,
            json(&rules.hosts),
            json(&rules.agents),
            rules.lock.as_str(),
            rules.unlock_minutes,
            header.map(|h| h.name.as_str()),
            header.map(|h| h.prefix.as_str()).unwrap_or_default(),
            rules.auth.as_str(),
            row.created_at,
            row.updated_at,
        ],
    )?;
    Ok(added == 1)
}

/// The entry with `id`
pub fn get(conn: &Connection, id: &str) -> rusqlite::Result<Option<EntryRow>> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM lock_box_entries WHERE id = ?1"),
        [id],
        read,
    )
    .optional()
}

/// An entry's fields and rules as `row` has them (its id, keychain entry,
/// kind and use record stay); `false` when there is no such entry
pub fn update(conn: &Connection, row: &EntryRow) -> rusqlite::Result<bool> {
    let rules = &row.rules;
    let header = rules.header.as_ref();
    let changed = conn.execute(
        "UPDATE lock_box_entries
            SET name = ?2, title = ?3, username = ?4, url = ?5, notes = ?6, hosts = ?7,
                agents = ?8, lock = ?9, unlock_minutes = ?10, header_name = ?11,
                header_prefix = ?12, auth = ?13, updated_at = ?14
          WHERE id = ?1",
        params![
            row.id,
            row.name,
            row.title,
            row.username,
            row.url,
            row.notes,
            json(&rules.hosts),
            json(&rules.agents),
            rules.lock.as_str(),
            rules.unlock_minutes,
            header.map(|h| h.name.as_str()),
            header.map(|h| h.prefix.as_str()).unwrap_or_default(),
            rules.auth.as_str(),
            row.updated_at,
        ],
    )?;
    Ok(changed == 1)
}

/// How many entries use the keychain entry `keychain_id`: more than one
/// only for the rows migration 020 keeps apart by name (a key named like a
/// login's ID)
pub fn keychain_users(conn: &Connection, keychain_id: &str) -> rusqlite::Result<u32> {
    conn.query_row(
        "SELECT COUNT(*) FROM lock_box_entries WHERE keychain_id = ?1",
        [keychain_id],
        |row| row.get(0),
    )
}

/// An entry's value changed (its new value is in the keychain)
pub fn touched(conn: &Connection, id: &str, now: i64) -> rusqlite::Result<bool> {
    let changed = conn.execute(
        "UPDATE lock_box_entries SET updated_at = ?2 WHERE id = ?1",
        params![id, now],
    )?;
    Ok(changed == 1)
}

pub fn delete(conn: &Connection, id: &str) -> rusqlite::Result<bool> {
    Ok(conn.execute("DELETE FROM lock_box_entries WHERE id = ?1", [id])? == 1)
}

/// A release: who used it last, where and when
pub fn used(conn: &Connection, id: &str, agent: &str, host: &str, at: i64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE lock_box_entries SET last_used_at = ?2, last_used_by = ?3, last_used_host = ?4
          WHERE id = ?1",
        params![id, at, agent, host],
    )?;
    Ok(())
}

/// Every entry's row goes: Reset
pub fn delete_all(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM lock_box_entries", [])?;
    Ok(())
}

// --- The box's header (one row) ---------------------------------------------

fn wrapped(row: &Row, prefix: &str) -> rusqlite::Result<WrappedKey> {
    Ok(WrappedKey {
        salt: row.get(format!("{prefix}_salt").as_str())?,
        nonce: row.get(format!("{prefix}_nonce").as_str())?,
        sealed: row.get(format!("{prefix}_wrapped").as_str())?,
    })
}

/// The box's header and its unlock time; `None` before set-up
pub fn header(conn: &Connection) -> rusqlite::Result<Option<(VaultHeader, u32)>> {
    conn.query_row(
        "SELECT kdf_memory_kib, kdf_passes, kdf_lanes, password_salt, password_nonce,
                password_wrapped, phrase_salt, phrase_nonce, phrase_wrapped, unlock_minutes
           FROM lock_box_vault WHERE id = 1",
        [],
        |row| {
            let minutes: i64 = row.get("unlock_minutes")?;
            Ok((
                VaultHeader {
                    kdf: KdfParams {
                        memory_kib: row.get("kdf_memory_kib")?,
                        passes: row.get("kdf_passes")?,
                        lanes: row.get("kdf_lanes")?,
                    },
                    password: wrapped(row, "password")?,
                    phrase: wrapped(row, "phrase")?,
                },
                u32::try_from(minutes).unwrap_or(1),
            ))
        },
    )
    .optional()
}

/// The header of a box just set up; `false` when there is one already
pub fn insert_header(
    conn: &Connection,
    header: &VaultHeader,
    unlock_minutes: u32,
    now: i64,
) -> rusqlite::Result<bool> {
    let added = conn.execute(
        "INSERT OR IGNORE INTO lock_box_vault
             (id, kdf_memory_kib, kdf_passes, kdf_lanes, password_salt, password_nonce,
              password_wrapped, phrase_salt, phrase_nonce, phrase_wrapped, unlock_minutes,
              created_at, updated_at)
         VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)",
        params![
            header.kdf.memory_kib,
            header.kdf.passes,
            header.kdf.lanes,
            header.password.salt,
            header.password.nonce,
            header.password.sealed,
            header.phrase.salt,
            header.phrase.nonce,
            header.phrase.sealed,
            unlock_minutes,
            now,
        ],
    )?;
    Ok(added == 1)
}

/// The box key wrapped by a new password
pub fn set_password(conn: &Connection, password: &WrappedKey, now: i64) -> rusqlite::Result<bool> {
    let changed = conn.execute(
        "UPDATE lock_box_vault
            SET password_salt = ?1, password_nonce = ?2, password_wrapped = ?3, updated_at = ?4
          WHERE id = 1",
        params![password.salt, password.nonce, password.sealed, now],
    )?;
    Ok(changed == 1)
}

pub fn set_unlock_minutes(conn: &Connection, minutes: u32, now: i64) -> rusqlite::Result<bool> {
    let changed = conn.execute(
        "UPDATE lock_box_vault SET unlock_minutes = ?1, updated_at = ?2 WHERE id = 1",
        params![minutes, now],
    )?;
    Ok(changed == 1)
}

pub fn delete_header(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM lock_box_vault", [])?;
    Ok(())
}

// --- Sign-ins always allowed -------------------------------------------------

/// "Always allow <agent> to sign in to <site>"
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignInRow {
    pub agent_id: String,
    pub site: String,
    pub granted_at: i64,
}

pub fn sign_ins(conn: &Connection) -> rusqlite::Result<Vec<SignInRow>> {
    let mut stmt = conn.prepare(
        "SELECT agent_id, site, granted_at FROM lock_box_sign_ins ORDER BY site, agent_id",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(SignInRow {
            agent_id: row.get(0)?,
            site: row.get(1)?,
            granted_at: row.get(2)?,
        })
    })?;
    rows.collect()
}

pub fn sign_in_allowed(conn: &Connection, agent: &str, site: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT 1 FROM lock_box_sign_ins WHERE agent_id = ?1 AND site = ?2",
        [agent, site],
        |_| Ok(()),
    )
    .optional()
    .map(|found| found.is_some())
}

pub fn allow_sign_in(conn: &Connection, agent: &str, site: &str, now: i64) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO lock_box_sign_ins (agent_id, site, granted_at) VALUES (?1, ?2, ?3)",
        params![agent, site, now],
    )?;
    Ok(())
}

pub fn remove_sign_in(conn: &Connection, agent: &str, site: &str) -> rusqlite::Result<bool> {
    Ok(conn.execute(
        "DELETE FROM lock_box_sign_ins WHERE agent_id = ?1 AND site = ?2",
        [agent, site],
    )? == 1)
}

pub fn delete_all_sign_ins(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM lock_box_sign_ins", [])?;
    Ok(())
}
