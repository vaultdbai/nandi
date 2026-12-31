//! Entries in the Lock box: logins, API keys, tokens, SSH keys and notes,
//! each with a value that goes into the OS keychain, sealed with the box
//! key, and fields and rules that stay in `state.db`
//! (`lock_box_entries`).
//!
//! | Kind          | Value (sealed in the keychain) | Also kept                          |
//! | ------------- | ------------------------------ | ---------------------------------- |
//! | Login         | the password                   | title, username (sealed), site     |
//! | API key/Token | the key                        | name, sites, agents, lock, header  |
//! | SSH key       | the private key                | name, title                        |
//! | Note          | the text                       | title                              |
//!
//! Every new entry's ID is `<kind>.<uuid>`. The ID is its keychain entry
//! (`nandi.lockbox.<id>`) and the seal's associated data, and never
//! changes. The optional **name** is only the handle an agent passes as
//! `key:"<name>"`, so a name can never clash with another entry's keychain
//! entry, and renaming never touches a value.
//!
//! A value goes in once and never comes back out, except through
//! [`reveal_entry`]: only the person, only while the box is unlocked, and
//! on the record. A CSV of passwords is read on the host into memory,
//! never copied or logged, and Nandi offers to delete the file after.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use specta::Type;
use zeroize::Zeroizing;

use super::store::{self, EntryRow};
use super::{keychain_entry, vault, RECORD_KIND};
use crate::db;
use crate::services::domain::lock_box::{self as rules, EntryKind, KeyAuth, KeyRules};
use crate::services::domain::lock_box_vault::{self as crypto, BoxKey, SealedKind};
use crate::services::domain::password_csv::{self, CsvLogin, ParsedCsv, Skipped};
use crate::services::domain::site_pattern;
use crate::services::inbox::audit::{self, Decided};
use crate::services::AppState;

/// The biggest CSV read: an export of thousands of passwords is far less
const MAX_CSV_BYTES: u64 = 10 * 1024 * 1024;
/// The longest value, in characters (a long SSH key fits)
const MAX_VALUE_CHARS: usize = 16 * 1024;
/// The longest notes, in characters
const MAX_NOTES_CHARS: usize = 16 * 1024;
/// The longest title or username, in characters
const MAX_LABEL_CHARS: usize = 200;
/// What the record says for an entry without a name or title
const NO_LABEL: &str = "untitled";

/// One entry as the Lock box page shows it. Never its value or its notes.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct EntryView {
    pub id: String,
    pub kind: EntryKind,
    /// The handle an agent passes as `key:"<name>"`
    pub name: Option<String>,
    pub title: Option<String>,
    /// A login's username; `None` while the box is locked
    pub username: Option<String>,
    pub url: Option<String>,
    /// Whether it has notes (to read them: reveal)
    pub has_notes: bool,
    pub rules: KeyRules,
    /// Whether its value is in the keychain
    pub stored: bool,
    #[specta(type = f64)]
    pub created_at: i64,
    #[specta(type = f64)]
    pub updated_at: i64,
    #[specta(type = Option<f64>)]
    pub last_used_at: Option<i64>,
    /// The agent that used it last
    pub last_used_by: Option<String>,
    pub last_used_host: Option<String>,
    /// A Locked key's open unlock ends then (epoch ms)
    #[specta(type = Option<f64>)]
    pub unlocked_until: Option<i64>,
}

/// An entry to add: its value is typed once and goes straight into the
/// keychain
#[derive(Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct NewEntry {
    pub kind: EntryKind,
    /// An API key's or token's handle, an SSH key's name
    pub name: Option<String>,
    pub title: Option<String>,
    /// A login's username
    pub username: Option<String>,
    /// The password, key, private key or note text
    pub value: String,
    /// A login's address
    pub url: Option<String>,
    pub notes: Option<String>,
    pub rules: KeyRules,
}

impl std::fmt::Debug for NewEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NewEntry")
            .field("kind", &self.kind)
            .field("name", &self.name)
            .field("title", &self.title)
            .field("username", &"[hidden]")
            .field("value", &"[hidden]")
            .field("url", &self.url)
            .field("notes", &"[hidden]")
            .field("rules", &self.rules)
            .finish()
    }
}

/// What a person changed on an entry. A secret left out stays as it is:
/// `value` and `username` blank or missing; `notes` missing (a blank
/// `notes` removes them).
#[derive(Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct EntryChange {
    pub id: String,
    pub name: Option<String>,
    pub title: Option<String>,
    pub username: Option<String>,
    pub value: Option<String>,
    pub url: Option<String>,
    pub notes: Option<String>,
    pub rules: KeyRules,
}

impl std::fmt::Debug for EntryChange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EntryChange")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("title", &self.title)
            .field("username", &"[hidden]")
            .field("value", &"[hidden]")
            .field("url", &self.url)
            .field("notes", &"[hidden]")
            .field("rules", &self.rules)
            .finish()
    }
}

/// An entry's secrets, shown to the person on request
#[derive(Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RevealedEntry {
    pub value: String,
    pub notes: Option<String>,
}

impl std::fmt::Debug for RevealedEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RevealedEntry")
            .field("value", &"[hidden]")
            .field("notes", &"[hidden]")
            .finish()
    }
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

/// An entry's ID: `<kind>.<32 hex digits>`
fn new_id(kind: EntryKind) -> String {
    format!("{}.{}", kind.as_str(), uuid::Uuid::new_v4().simple())
}

/// A login's password is sealed as a password; every other value as a key
fn sealed_as(kind: EntryKind) -> SealedKind {
    match kind {
        EntryKind::Login => SealedKind::Password,
        _ => SealedKind::Key,
    }
}

fn kind_label(kind: EntryKind) -> &'static str {
    match kind {
        EntryKind::Login => "login",
        EntryKind::ApiKey => "API key",
        EntryKind::Token => "token",
        EntryKind::SshKey => "SSH key",
        EntryKind::Note => "note",
    }
}

/// The record's few words on an entry: never a value, a username or notes
fn describe(row: &EntryRow) -> String {
    let label = row
        .name
        .as_deref()
        .or(row.title.as_deref())
        .or_else(|| row.site())
        .unwrap_or(NO_LABEL);
    format!("{} '{label}'", kind_label(row.rules.kind))
}

fn list_or_none(items: &[String]) -> String {
    if items.is_empty() {
        "none".to_string()
    } else {
        items.join(", ")
    }
}

/// `describe`, with the rules of an entry an agent may use
fn describe_with_rules(row: &EntryRow) -> String {
    if matches!(row.rules.kind, EntryKind::ApiKey | EntryKind::Token)
        || row.rules.auth == KeyAuth::Basic
    {
        format!(
            "{}: sites {}; agents {}; {}",
            describe(row),
            list_or_none(&row.rules.hosts),
            list_or_none(&row.rules.agents),
            row.rules.lock.label()
        )
    } else {
        describe(row)
    }
}

/// Checks that every allowed agent exists
fn known_agents(state: &AppState, rules: &KeyRules) -> Result<(), String> {
    // `nandi:registries` is the proxy's package registries, not an agent
    let registries = crate::services::domain::lock_box::REGISTRIES_AGENT;
    for agent in rules.agents.iter().filter(|a| *a != registries) {
        state.store().require_agent(agent)?;
    }
    Ok(())
}

/// `text` trimmed; `None` when it is blank
fn optional(text: Option<&str>, max: usize, what: &str) -> Result<Option<String>, String> {
    let Some(text) = text.map(str::trim).filter(|t| !t.is_empty()) else {
        return Ok(None);
    };
    if text.chars().count() > max {
        return Err(format!("{what} is up to {max} characters"));
    }
    Ok(Some(text.to_string()))
}

/// A login's address as kept, and the one site it is bound to. `github.com`
/// and `https://github.com:8443/login` both mean `github.com`; `*.github.com`
/// is the name and every name under it.
fn login_site(address: &str) -> Result<(String, String), String> {
    let text = address.trim();
    let refused = || {
        "Type the site's address, like https://github.com: a login needs an https site".to_string()
    };
    if text.contains("://") && !text.to_ascii_lowercase().starts_with("https://") {
        return Err(refused());
    }
    let host = site_pattern::without_port(site_pattern::host_and_port(text));
    if host.starts_with("*.") {
        let site = rules::normalize_bound_host(host).map_err(|_| refused())?;
        return Ok((format!("https://{}", &site[2..]), site));
    }
    let site = password_csv::site_of(&format!("https://{host}")).map_err(|_| refused())?;
    let address = if text.contains("://") {
        text.to_string()
    } else {
        format!("https://{text}")
    };
    Ok((address, site))
}

/// The name an HTTP basic login goes by (agents and registries pick it
/// with `key:"<name>"`): the one typed, else the site's own address, which
/// is a valid name. A `*.` site, or an address too long to be a name, needs
/// one typed.
fn basic_name(typed: Option<&str>, hosts: &[String]) -> Result<String, String> {
    if let Some(typed) = typed.map(str::trim).filter(|n| !n.is_empty()) {
        return rules::validate_name(typed);
    }
    let site = hosts.first().map(String::as_str).unwrap_or_default();
    if site.starts_with("*.") {
        return Err(format!(
            "A login for {site} covers many sites: type a name for it, like the one site agents use it for"
        ));
    }
    if site.chars().count() > rules::MAX_NAME_CHARS {
        return Err(format!(
            "The site's address is too long to be its name: type a name of up to {} characters",
            rules::MAX_NAME_CHARS
        ));
    }
    rules::validate_name(site)
}

/// What a person typed for an entry, checked
struct Fields {
    name: Option<String>,
    title: Option<String>,
    url: Option<String>,
    rules: KeyRules,
}

/// What a person typed, before it is checked
struct Draft<'a> {
    kind: EntryKind,
    name: Option<&'a str>,
    title: Option<&'a str>,
    url: Option<&'a str>,
    rules: &'a KeyRules,
}

/// The fields of an entry of `kind`: what it needs, what it can't have
fn clean(state: &AppState, draft: &Draft<'_>) -> Result<Fields, String> {
    let title = optional(draft.title, MAX_LABEL_CHARS, "The title")?;
    let kind = draft.kind;
    match kind {
        EntryKind::ApiKey | EntryKind::Token => {
            let name = rules::validate_name(draft.name.unwrap_or_default())?;
            let mut chosen = draft.rules.clone();
            chosen.kind = kind;
            let chosen = chosen.validated()?;
            known_agents(state, &chosen)?;
            Ok(Fields {
                name: Some(name),
                title,
                url: None,
                rules: chosen,
            })
        }
        EntryKind::SshKey => Ok(Fields {
            name: Some(rules::validate_name(draft.name.unwrap_or_default())?),
            title,
            url: None,
            rules: KeyRules::plain(kind),
        }),
        EntryKind::Note => {
            if title.is_none() {
                return Err("Give the note a title".to_string());
            }
            Ok(Fields {
                name: None,
                title,
                url: None,
                rules: KeyRules::plain(kind),
            })
        }
        EntryKind::Login => {
            let mut chosen = KeyRules::plain(kind);
            let address = draft.url.map(str::trim).filter(|u| !u.is_empty());
            let url = match address {
                // A login with no site is kept, and never filled
                None => None,
                Some(address) => {
                    let (url, site) = login_site(address)?;
                    chosen.hosts = vec![site];
                    Some(url)
                }
            };
            if draft.rules.auth != KeyAuth::Basic {
                return Ok(Fields {
                    name: None,
                    title,
                    url,
                    rules: chosen,
                });
            }
            // Used by agents for HTTP basic: named, and bound to its one site
            if url.is_none() {
                return Err("HTTP basic needs the login's site: type its address".to_string());
            }
            let name = basic_name(draft.name, &chosen.hosts)?;
            chosen.auth = KeyAuth::Basic;
            chosen.agents = draft.rules.agents.clone();
            chosen.lock = draft.rules.lock;
            chosen.unlock_minutes = draft.rules.unlock_minutes;
            let chosen = chosen.validated()?;
            known_agents(state, &chosen)?;
            Ok(Fields {
                name: Some(name),
                title,
                url,
                rules: chosen,
            })
        }
    }
}

/// An entry's value, checked: one line for a password, key or token
fn clean_value(kind: EntryKind, value: &str) -> Result<Zeroizing<String>, String> {
    let multiline = matches!(kind, EntryKind::SshKey | EntryKind::Note);
    let text = if multiline {
        Zeroizing::new(value.replace("\r\n", "\n").trim().to_string())
    } else {
        Zeroizing::new(value.trim().to_string())
    };
    if text.is_empty() {
        return Err(match kind {
            EntryKind::Login => "Type the password",
            EntryKind::SshKey => "Paste the private key",
            EntryKind::Note => "Type the note",
            _ => "Type the key's value",
        }
        .to_string());
    }
    if !multiline && text.contains(['\r', '\n']) {
        return Err("A password, key or token is one line".to_string());
    }
    if text.chars().count() > MAX_VALUE_CHARS {
        return Err(format!("A value is up to {MAX_VALUE_CHARS} characters"));
    }
    // An OpenSSH key file ends with a newline
    Ok(if kind == EntryKind::SshKey {
        Zeroizing::new(format!("{}\n", text.as_str()))
    } else {
        text
    })
}

fn clean_username(text: Option<&str>) -> Result<Option<Zeroizing<String>>, String> {
    Ok(optional(text, MAX_LABEL_CHARS, "The username")?.map(Zeroizing::new))
}

/// What goes in for an entry: its value, and the secrets beside it
struct Prepared {
    kind: EntryKind,
    fields: Fields,
    value: Zeroizing<String>,
    username: Option<Zeroizing<String>>,
    notes: Option<Zeroizing<String>>,
}

/// Why a value can't be written to a keychain entry two entries share
const SHARED_SLOT: &str =
    "Another entry shares this one's keychain entry: delete this entry and add it again to change its value";

/// Whether another entry uses `row`'s keychain entry
async fn slot_is_shared(state: &AppState, row: &EntryRow) -> Result<bool, String> {
    let slot = row.keychain_id.clone();
    Ok(state
        .db()
        .call(move |conn| store::keychain_users(conn, &slot))
        .await?
        > 1)
}

async fn load(state: &AppState, id: &str) -> Result<EntryRow, String> {
    let id = id.to_string();
    state
        .db()
        .call(move |conn| store::get(conn, &id))
        .await?
        .ok_or_else(|| "There is no such entry in the Lock box".to_string())
}

/// The entry named `name`, if it isn't `except`
async fn name_taken(state: &AppState, name: &str, except: Option<&str>) -> Result<bool, String> {
    let name = name.to_string();
    let found = state
        .db()
        .call(move |conn| store::key_named(conn, &name))
        .await?;
    Ok(found.is_some_and(|row| Some(row.id.as_str()) != except))
}

fn taken(name: &str) -> String {
    format!("There is already an entry named '{name}'. Type a different name for this one")
}

/// Seals and stores a new entry: its value into the keychain, then its
/// row. Returns its ID.
async fn insert_prepared(
    state: &AppState,
    box_key: &BoxKey,
    prepared: Prepared,
) -> Result<String, String> {
    let Prepared {
        kind,
        fields,
        value,
        username,
        notes,
    } = prepared;
    let id = new_id(kind);
    let seal_as = sealed_as(kind);
    let entry = keychain_entry(&id);
    let sealed_value = vault::seal(box_key, &id, seal_as, &value)?;
    let sealed_username = username
        .as_ref()
        .map(|u| vault::seal(box_key, &id, SealedKind::Username, u))
        .transpose()?;
    let sealed_notes = notes
        .as_ref()
        .map(|n| vault::seal(box_key, &id, SealedKind::Notes, n))
        .transpose()?;
    state.secrets().set(&entry, &sealed_value)?;
    let now = db::now_ms();
    let row = EntryRow {
        id: id.clone(),
        keychain_id: id.clone(),
        name: fields.name,
        sealed_as: seal_as,
        title: fields.title,
        username: sealed_username,
        url: fields.url,
        notes: sealed_notes,
        rules: fields.rules,
        created_at: now,
        updated_at: now,
        last_used_at: None,
        last_used_by: None,
        last_used_host: None,
    };
    let shown = describe_with_rules(&row);
    let name = row.name.clone();
    let added = state.db().call(move |conn| store::insert(conn, &row)).await;
    let problem = match added {
        Ok(true) => {
            log::info!("Lock box: {} added", kind_label(kind));
            audit::record(
                state,
                Decided::new(RECORD_KIND, name.as_deref().unwrap_or(&id), "added").subject(shown),
            );
            return Ok(id);
        }
        Ok(false) => name.map_or_else(
            || "That entry is in the Lock box already".to_string(),
            |name| taken(&name),
        ),
        Err(e) => e,
    };
    // No row, so no value either
    let _ = state.secrets().delete(&entry);
    Err(problem)
}

/// Adds an entry: its value sealed into the keychain, its fields and rules
/// into state.db. The box must be set up and unlocked. Returns its ID.
pub async fn add_entry(state: &AppState, new: NewEntry) -> Result<String, String> {
    let fields = clean(
        state,
        &Draft {
            kind: new.kind,
            name: new.name.as_deref(),
            title: new.title.as_deref(),
            url: new.url.as_deref(),
            rules: &new.rules,
        },
    )?;
    let value = clean_value(new.kind, &new.value)?;
    let username = clean_username(new.username.as_deref())?;
    if new.kind == EntryKind::Login && username.is_none() {
        return Err("Type the username".to_string());
    }
    basic_username(&fields.rules, username.as_deref().map(String::as_str))?;
    basic_password(&fields.rules, Some(value.as_str()))?;
    let notes = clean_notes(new.kind, new.notes.as_deref())?;
    if let Some(name) = &fields.name {
        if name_taken(state, name, None).await? {
            return Err(taken(name));
        }
    }
    let box_key = vault::require_open(state).await?;
    insert_prepared(
        state,
        &box_key,
        Prepared {
            kind: new.kind,
            fields,
            value,
            username: if new.kind == EntryKind::Login {
                username
            } else {
                None
            },
            notes,
        },
    )
    .await
}

/// HTTP basic's user name holds no colon (RFC 7617)
fn basic_username(rules: &KeyRules, username: Option<&str>) -> Result<(), String> {
    if rules.auth == KeyAuth::Basic && username.is_some_and(|u| u.contains(':')) {
        return Err("A username used for HTTP basic can't hold a colon".to_string());
    }
    Ok(())
}

/// HTTP basic's password is long enough to be hidden in a reply
fn basic_password(rules: &KeyRules, password: Option<&str>) -> Result<(), String> {
    let short = password.is_some_and(|p| p.chars().count() < rules::MIN_BASIC_PASSWORD_CHARS);
    if rules.auth == KeyAuth::Basic && short {
        return Err(rules::basic_password_problem());
    }
    Ok(())
}

/// Notes (a note's text is its value, so it has none): `None` when blank
fn clean_notes(kind: EntryKind, text: Option<&str>) -> Result<Option<Zeroizing<String>>, String> {
    if kind == EntryKind::Note {
        return Ok(None);
    }
    Ok(optional(text, MAX_NOTES_CHARS, "The notes")?.map(Zeroizing::new))
}

/// New fields and rules for an entry; a secret changes only if it came
/// with the change. Renaming or new rules never touch the value. An entry
/// that is no longer Locked loses its open unlock.
pub async fn update_entry(state: &AppState, change: EntryChange) -> Result<(), String> {
    let row = load(state, &change.id).await?;
    let kind = row.rules.kind;
    let fields = clean(
        state,
        &Draft {
            kind,
            name: change.name.as_deref(),
            title: change.title.as_deref(),
            url: change.url.as_deref(),
            rules: &change.rules,
        },
    )?;
    if let Some(name) = &fields.name {
        if name_taken(state, name, Some(&row.id)).await? {
            return Err(taken(name));
        }
    }
    let value = match change.value.as_deref().filter(|v| !v.trim().is_empty()) {
        Some(value) => Some(clean_value(kind, value)?),
        None => None,
    };
    if value.is_some() && slot_is_shared(state, &row).await? {
        return Err(SHARED_SLOT.to_string());
    }
    let username = if kind == EntryKind::Login {
        clean_username(change.username.as_deref())?
    } else {
        None
    };
    if fields.rules.auth == KeyAuth::Basic && username.is_none() && row.username.is_none() {
        return Err("Type the username".to_string());
    }
    basic_username(&fields.rules, username.as_deref().map(String::as_str))?;
    basic_password(&fields.rules, value.as_deref().map(String::as_str))?;
    // `None` leaves the notes as they are; a blank removes them
    let notes = match (kind, change.notes.as_deref()) {
        (EntryKind::Note, _) | (_, None) => None,
        (_, Some(text)) => Some(clean_notes(kind, Some(text))?),
    };
    // Widening what a key reaches (its sites, agents or lock level) needs the
    // box unlocked, like a new secret
    let reach_changed = fields.rules.hosts != row.rules.hosts
        || fields.rules.agents != row.rules.agents
        || fields.rules.lock != row.rules.lock
        || fields.rules.auth != row.rules.auth;
    let needs_box =
        value.is_some() || username.is_some() || matches!(notes, Some(Some(_))) || reach_changed;
    let box_key = if needs_box {
        Some(vault::require_open(state).await?)
    } else {
        None
    };
    let seal = |plain: &str, kind: SealedKind| -> Result<String, String> {
        let key = box_key.as_ref().ok_or_else(|| vault::LOCKED.to_string())?;
        vault::seal(key, &row.keychain_id, kind, plain)
    };
    let sealed_value = value.as_ref().map(|v| seal(v, row.sealed_as)).transpose()?;
    let mut updated = row.clone();
    updated.name = fields.name;
    updated.title = fields.title;
    updated.url = fields.url;
    updated.rules = fields.rules;
    updated.updated_at = db::now_ms();
    if let Some(username) = &username {
        updated.username = Some(seal(username, SealedKind::Username)?);
    }
    match &notes {
        Some(Some(text)) => updated.notes = Some(seal(text, SealedKind::Notes)?),
        Some(None) => updated.notes = None,
        None => {}
    }
    let saved = updated.clone();
    let changed = state
        .db()
        .call(move |conn| store::update(conn, &saved))
        .await?;
    if !changed {
        return Err("There is no such entry in the Lock box".to_string());
    }
    if let Some(sealed) = sealed_value {
        state
            .secrets()
            .set(&keychain_entry(&row.keychain_id), &sealed)?;
    }
    // A new unlock time, lock level or name starts from locked
    for name in [row.name.as_deref(), updated.name.as_deref()]
        .into_iter()
        .flatten()
    {
        state.lock_box().lock(name);
    }
    audit::record(
        state,
        Decided::new(
            RECORD_KIND,
            updated.name.as_deref().unwrap_or(&updated.id),
            "changed",
        )
        .subject(describe_with_rules(&updated)),
    );
    Ok(())
}

/// An entry's value and notes, for the person who asks to see them: never
/// an agent (`agent` is the agent asking, if one is), and only while the
/// box is unlocked. It goes on the record.
pub async fn reveal_entry(
    state: &AppState,
    id: String,
    agent: Option<&str>,
) -> Result<RevealedEntry, String> {
    if let Some(agent) = agent {
        audit::record(
            state,
            Decided::new(RECORD_KIND, &id, "refused")
                .subject(format!("agent '{agent}' asked to see an entry's value"))
                .by("Lock box rules"),
        );
        return Err("Only the person can see a Lock box value".to_string());
    }
    let box_key = vault::require_open(state).await?;
    let row = load(state, &id).await?;
    let unreadable = || "Its value doesn't open with this Lock box".to_string();
    let value = match state.secrets().read(&keychain_entry(&row.keychain_id)) {
        Ok(Some(sealed)) => crypto::open(&box_key, &row.keychain_id, row.sealed_as, &sealed)
            .map_err(|_| unreadable())?,
        Ok(None) => return Err("Its value isn't in the keychain any more".to_string()),
        Err(_) => {
            return Err(format!(
                "{} couldn't read it",
                crate::services::secrets::keychain_name()
            ))
        }
    };
    let notes = row
        .notes
        .as_deref()
        .map(|sealed| {
            crypto::open(&box_key, &row.keychain_id, SealedKind::Notes, sealed)
                .map(|n| n.to_string())
                .map_err(|_| unreadable())
        })
        .transpose()?;
    audit::record(
        state,
        Decided::new(
            RECORD_KIND,
            row.name.as_deref().unwrap_or(&row.id),
            "revealed",
        )
        .subject(describe(&row))
        .by(crate::services::chat::decider(state)),
    );
    Ok(RevealedEntry {
        value: value.to_string(),
        notes,
    })
}

/// Removes an entry: its keychain entry first, then its row
pub async fn delete_entry(state: &AppState, id: String) -> Result<(), String> {
    let row = load(state, &id).await?;
    // A keychain entry another entry uses stays
    if !slot_is_shared(state, &row).await? {
        state.secrets().delete(&keychain_entry(&row.keychain_id))?;
    }
    let gone = row.id.clone();
    state
        .db()
        .call(move |conn| store::delete(conn, &gone))
        .await?;
    if let Some(name) = &row.name {
        state.lock_box().lock(name);
    }
    log::info!("Lock box: {} deleted", kind_label(row.rules.kind));
    audit::record(
        state,
        Decided::new(
            RECORD_KIND,
            row.name.as_deref().unwrap_or(&row.id),
            "deleted",
        )
        .subject(describe(&row)),
    );
    Ok(())
}

/// Every entry; a login's username only while the box is open
pub async fn list(state: &AppState) -> Result<Vec<EntryView>, String> {
    let rows = state.db().call(|conn| store::all(conn)).await?;
    let lock_box = state.lock_box();
    let box_key = lock_box.box_key();
    let secrets = state.secrets().clone();
    Ok(rows
        .into_iter()
        .map(|row| EntryView {
            stored: secrets
                .get(&keychain_entry(&row.keychain_id))
                .is_ok_and(|v| v.is_some()),
            unlocked_until: row
                .name
                .as_deref()
                .and_then(|name| lock_box.unlocked(name))
                .map(|u| u.until),
            username: box_key.as_ref().and_then(|key| {
                let sealed = row.username.as_deref()?;
                crypto::open(key, &row.keychain_id, SealedKind::Username, sealed)
                    .ok()
                    .map(|u| u.to_string())
            }),
            has_notes: row.notes.is_some(),
            id: row.id,
            kind: row.rules.kind,
            name: row.name,
            title: row.title,
            url: row.url,
            rules: row.rules,
            created_at: row.created_at,
            updated_at: row.updated_at,
            last_used_at: row.last_used_at,
            last_used_by: row.last_used_by,
            last_used_host: row.last_used_host,
        })
        .collect())
}

// --- Passwords from a CSV ----------------------------------------------------

/// A saved login's row, with its username opened
struct Saved {
    row: EntryRow,
    username: Option<Zeroizing<String>>,
}

/// Every saved login, with its username opened when `key` is given
async fn saved(state: &AppState, key: Option<&BoxKey>) -> Result<Vec<Saved>, String> {
    Ok(state
        .db()
        .call(|conn| store::logins(conn))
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

/// The saved login for `login`'s site and username
fn saved_for<'a>(saved: &'a [Saved], login: &CsvLogin) -> Option<&'a Saved> {
    saved.iter().find(|s| {
        s.row.site() == Some(login.site.as_str())
            && s.username.as_deref().map(String::as_str) == Some(login.username.as_str())
    })
}

/// What importing the CSV at `path` would add, and what it would skip.
/// The box must be open, to find the logins saved already.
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

/// Imports the CSV at `path` as Logins: each new site and username is
/// added; one saved already gets the file's password when `update_saved`,
/// else is kept as it was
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
                if slot_is_shared(state, &existing.row).await? {
                    return Err(SHARED_SLOT.to_string());
                }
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
                add_login(state, &key, login).await?;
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

/// One login from a CSV row
async fn add_login(state: &AppState, key: &BoxKey, login: &CsvLogin) -> Result<(), String> {
    let mut chosen = KeyRules::plain(EntryKind::Login);
    chosen.hosts = vec![login.site.clone()];
    insert_prepared(
        state,
        key,
        Prepared {
            kind: EntryKind::Login,
            fields: Fields {
                name: None,
                title: login.title.clone(),
                url: Some(format!("https://{}", login.site)),
                rules: chosen,
            },
            value: login.password.clone(),
            username: Some(login.username.clone()),
            notes: None,
        },
    )
    .await
    .map(|_| ())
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
