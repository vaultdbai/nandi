//! The Lock box's rows in `state.db`: each key's rules and its last use
//! (`lock_box_keys`, migration 012), the box's header and each password's
//! site and sealed username, and the sign-ins always allowed
//! (`lock_box_vault`, `lock_box_passwords`, `lock_box_sign_ins`, migration
//! 016). Never a value or a key in plain form: values are in the
//! OS keychain, sealed.

use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::services::domain::lock_box::{KeyHeader, KeyKind, KeyRules, LockLevel};
use crate::services::domain::lock_box_vault::{KdfParams, VaultHeader, WrappedKey};

/// One key's row
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyRow {
    pub name: String,
    pub rules: KeyRules,
    pub created_at: i64,
    pub updated_at: i64,
    pub last_used_at: Option<i64>,
    pub last_used_by: Option<String>,
    pub last_used_host: Option<String>,
}

const COLUMNS: &str = "name, kind, hosts, agents, lock, unlock_minutes, header_name, \
     header_prefix, created_at, updated_at, last_used_at, last_used_by, last_used_host";

fn bad(column: usize, what: String) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(column, rusqlite::types::Type::Text, what.into())
}

fn read(row: &Row) -> rusqlite::Result<KeyRow> {
    let kind: String = row.get("kind")?;
    let lock: String = row.get("lock")?;
    let hosts: String = row.get("hosts")?;
    let agents: String = row.get("agents")?;
    let minutes: i64 = row.get("unlock_minutes")?;
    let header_name: Option<String> = row.get("header_name")?;
    let header_prefix: String = row.get("header_prefix")?;
    Ok(KeyRow {
        name: row.get("name")?,
        rules: KeyRules {
            kind: KeyKind::parse(&kind)
                .ok_or_else(|| bad(1, format!("unknown key kind {kind}")))?,
            hosts: serde_json::from_str(&hosts).map_err(|e| bad(2, e.to_string()))?,
            agents: serde_json::from_str(&agents).map_err(|e| bad(3, e.to_string()))?,
            lock: LockLevel::parse(&lock).ok_or_else(|| bad(4, format!("unknown lock {lock}")))?,
            unlock_minutes: u32::try_from(minutes).unwrap_or(1),
            header: header_name.map(|name| KeyHeader {
                name,
                prefix: header_prefix,
            }),
        },
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
        last_used_at: row.get("last_used_at")?,
        last_used_by: row.get("last_used_by")?,
        last_used_host: row.get("last_used_host")?,
    })
}

/// Every key, by name
pub fn list(conn: &Connection) -> rusqlite::Result<Vec<KeyRow>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM lock_box_keys ORDER BY name"
    ))?;
    let rows = stmt.query_map([], read)?;
    rows.collect()
}

pub fn get(conn: &Connection, name: &str) -> rusqlite::Result<Option<KeyRow>> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM lock_box_keys WHERE name = ?1"),
        [name],
        read,
    )
    .optional()
}

fn json(list: &[String]) -> String {
    serde_json::to_string(list).unwrap_or_else(|_| "[]".to_string())
}

/// A new key's rules; `false` when a key of that name exists
pub fn insert(conn: &Connection, name: &str, rules: &KeyRules, now: i64) -> rusqlite::Result<bool> {
    let header = rules.header.as_ref();
    let added = conn.execute(
        "INSERT OR IGNORE INTO lock_box_keys
             (name, kind, hosts, agents, lock, unlock_minutes, header_name, header_prefix,
              created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)",
        params![
            name,
            rules.kind.as_str(),
            json(&rules.hosts),
            json(&rules.agents),
            rules.lock.as_str(),
            rules.unlock_minutes,
            header.map(|h| h.name.as_str()),
            header.map(|h| h.prefix.as_str()).unwrap_or_default(),
            now,
        ],
    )?;
    Ok(added == 1)
}

/// New rules for a key; `false` when there is no such key
pub fn update(conn: &Connection, name: &str, rules: &KeyRules, now: i64) -> rusqlite::Result<bool> {
    let header = rules.header.as_ref();
    let changed = conn.execute(
        "UPDATE lock_box_keys
            SET kind = ?2, hosts = ?3, agents = ?4, lock = ?5, unlock_minutes = ?6,
                header_name = ?7, header_prefix = ?8, updated_at = ?9
          WHERE name = ?1",
        params![
            name,
            rules.kind.as_str(),
            json(&rules.hosts),
            json(&rules.agents),
            rules.lock.as_str(),
            rules.unlock_minutes,
            header.map(|h| h.name.as_str()),
            header.map(|h| h.prefix.as_str()).unwrap_or_default(),
            now,
        ],
    )?;
    Ok(changed == 1)
}

pub fn delete(conn: &Connection, name: &str) -> rusqlite::Result<bool> {
    Ok(conn.execute("DELETE FROM lock_box_keys WHERE name = ?1", [name])? == 1)
}

/// A release: who used it last, where and when
pub fn used(
    conn: &Connection,
    name: &str,
    agent: &str,
    host: &str,
    at: i64,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE lock_box_keys SET last_used_at = ?2, last_used_by = ?3, last_used_host = ?4
          WHERE name = ?1",
        params![name, at, agent, host],
    )?;
    Ok(())
}

/// Every key's rows go: Reset
pub fn delete_all(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM lock_box_keys", [])?;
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

// --- Passwords --------------------------------------------------------------

/// One password's row: its site and its sealed username. Never the
/// password, which is in the keychain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasswordRow {
    pub id: String,
    pub site: String,
    pub title: Option<String>,
    /// Sealed with the box key
    pub username: String,
    pub created_at: i64,
    pub updated_at: i64,
}

fn read_password(row: &Row) -> rusqlite::Result<PasswordRow> {
    Ok(PasswordRow {
        id: row.get("id")?,
        site: row.get("site")?,
        title: row.get("title")?,
        username: row.get("username")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

/// Every password, by site
pub fn passwords(conn: &Connection) -> rusqlite::Result<Vec<PasswordRow>> {
    let mut stmt = conn.prepare(
        "SELECT id, site, title, username, created_at, updated_at
           FROM lock_box_passwords ORDER BY site, created_at",
    )?;
    let rows = stmt.query_map([], read_password)?;
    rows.collect()
}

pub fn insert_password(conn: &Connection, row: &PasswordRow) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO lock_box_passwords (id, site, title, username, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            row.id,
            row.site,
            row.title,
            row.username,
            row.created_at,
            row.updated_at
        ],
    )?;
    Ok(())
}

/// A password changed (its new value is in the keychain)
pub fn password_changed(conn: &Connection, id: &str, now: i64) -> rusqlite::Result<bool> {
    let changed = conn.execute(
        "UPDATE lock_box_passwords SET updated_at = ?2 WHERE id = ?1",
        params![id, now],
    )?;
    Ok(changed == 1)
}

pub fn delete_password(conn: &Connection, id: &str) -> rusqlite::Result<bool> {
    Ok(conn.execute("DELETE FROM lock_box_passwords WHERE id = ?1", [id])? == 1)
}

pub fn delete_all_passwords(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM lock_box_passwords", [])?;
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
