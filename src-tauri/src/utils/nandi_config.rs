//! Paths under `~/.nandi/` and the local config file `~/.nandi/config.json`.
//!
//! `NANDI_HOME` replaces `~/.nandi` (e.g. `NANDI_HOME=~/.nandi-b`), so two
//! instances with separate state can run on one machine. Each home has one
//! process ([`lock_home`]), its own keychain service ([`keyring_service`])
//! and its own Docker names ([`per_home_name`]).
//!
//! The config holds non-secret settings only; credentials live in the OS
//! keychain.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::env;

const CONFIG_FILE: &str = "config.json";

/// Contents of `~/.nandi/config.json`. Unknown keys are preserved on save.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NandiConfig {
    /// The relay to connect to (`ws://host:8787/relay`), without any
    /// instance token (that stays in `relay_state`). `NANDI_RELAY_URL`
    /// overrides it; see `services::relay`
    #[serde(default, rename = "relay_url", skip_serializing_if = "Option::is_none")]
    pub relay_url: Option<String>,
    /// The git remote for `~/.nandi/repo`. No secrets: the credential is
    /// in the keychain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<crate::services::remote::RemoteConfig>,
    /// The GitHub sign-in's login, for display (the token is in the
    /// keychain; see `services::auth::github`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github_login: Option<String>,
    /// The last GitHub security check (`services::github_security`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github_security: Option<crate::services::github_security::GithubSecurityStatus>,
    /// Connected mailboxes and how often to check them (`services::email`;
    /// the tokens are in the keychain)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<crate::services::email::EmailSettings>,
    /// Connected calendars and drives (`services::workspace`; the tokens
    /// are in the keychain)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<crate::services::workspace::WorkspaceSettings>,
    /// This Nandi's person, locked from the first mailbox connected
    /// (`services::identity`); never edited in the UI
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<crate::services::identity::VerifiedIdentity>,
    /// Library › Connectors offered the MCP servers found in Claude Code
    /// once (`connectors::any_mcp`); the button stays
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub claude_import_offered: bool,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// Environment variable replacing `~/.nandi`
pub const HOME_ENV: &str = "NANDI_HOME";

/// The data folder in the user's home
const HOME_DIR: &str = ".nandi";

/// `~/.nandi`, or `NANDI_HOME` when set, in its [`canonical_home`] form:
/// `D:\x`, `D:/x` and `d:\x\` are one home, with one lock, one tag, one
/// keychain service and one set of Docker names
pub fn nandi_dir() -> Result<PathBuf, String> {
    resolve_nandi_dir(env::var_os(HOME_ENV), dirs::home_dir()).map(|dir| canonical_home(&dir))
}

/// Whether `NANDI_HOME` points somewhere other than `~/.nandi`
pub fn has_custom_home() -> bool {
    home_scope().is_some()
}

/// The instance tag when this home isn't `~/.nandi`, else `None`. Names
/// that must not cross homes (the keychain service, Docker names) carry
/// it; the default home keeps the names it always had.
fn home_scope() -> Option<&'static str> {
    static SCOPE: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    SCOPE
        .get_or_init(|| {
            let dir = nandi_dir().ok()?;
            let default = dirs::home_dir().map(|home| home.join(HOME_DIR));
            scope_of(&dir, default.as_deref())
        })
        .as_deref()
}

/// `dir`'s tag unless it is the `default` home, however either is spelled
fn scope_of(dir: &Path, default: Option<&Path>) -> Option<String> {
    (default.map(home_key) != Some(home_key(dir))).then(|| tag_for(dir))
}

/// The keychain service holding this home's secrets: the app identifier
/// for `~/.nandi`, `<identifier>.<instance tag>` for any other home, so a
/// second profile starts with no keys and never reads the first one's
pub fn keyring_service() -> String {
    keyring_service_in(home_scope())
}

fn keyring_service_in(scope: Option<&str>) -> String {
    let app = crate::services::APP_IDENTIFIER;
    match scope {
        None => app.to_string(),
        Some(tag) => format!("{app}.{tag}"),
    }
}

/// Whether this is the default home (`~/.nandi`), which keeps the Docker
/// names and ports it always had
pub fn is_default_home() -> bool {
    home_scope().is_none()
}

/// A Docker name shared by this home's containers (the agents' network,
/// the egress relay): `base` for `~/.nandi`, `base-<instance tag>` for any
/// other home
pub fn per_home_name(base: &str) -> String {
    per_home_name_in(base, home_scope())
}

fn per_home_name_in(base: &str, scope: Option<&str>) -> String {
    match scope {
        None => base.to_string(),
        Some(tag) => format!("{base}-{tag}"),
    }
}

/// Where this home's webview keeps its storage (`localStorage`, cookies):
/// `None` for `~/.nandi`, which keeps the OS app data folder it always had
/// (and so its UI settings), `<home>/local/webview` for any other home, so
/// profiles don't share UI settings. Windows and Linux; macOS takes
/// [`webview_store_id`].
pub fn webview_data_dir() -> Option<PathBuf> {
    webview_data_dir_in(&nandi_dir().ok()?, home_scope())
}

fn webview_data_dir_in(home: &Path, scope: Option<&str>) -> Option<PathBuf> {
    scope.map(|_| home.join("local").join("webview"))
}

/// The same for WKWebView, which names a data store instead of a folder:
/// `None` for `~/.nandi`, else an ID from the home's tag. Only macOS
/// builds call it.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn webview_store_id() -> Option<[u8; 16]> {
    home_scope().map(webview_store_id_for)
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn webview_store_id_for(tag: &str) -> [u8; 16] {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(format!("nandi-webview-{tag}").as_bytes());
    let mut id = [0u8; 16];
    id.copy_from_slice(&digest[..16]);
    id
}

/// An exclusive OS lock on `<home>/local/.lock`, held while this process
/// runs, so one home has one Nandi. The OS releases it when the process
/// ends, crash included.
#[derive(Debug)]
pub struct HomeLock {
    _file: fs::File,
}

/// Why [`lock_home`] failed
#[derive(Debug, PartialEq, Eq)]
pub enum HomeLockError {
    /// Another Nandi holds this home
    Held(PathBuf),
    /// The lock file couldn't be opened
    Io(String),
}

impl std::fmt::Display for HomeLockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Held(home) => write!(
                f,
                "Nandi is already open on this profile ({}). Switch to that window, or open a different profile from it.",
                home.display()
            ),
            Self::Io(e) => write!(f, "Could not lock the Nandi home: {e}"),
        }
    }
}

/// Takes the lock on `home`; fails at once if another process holds it
pub fn lock_home(home: &Path) -> Result<HomeLock, HomeLockError> {
    let local = home.join("local");
    fs::create_dir_all(&local)
        .map_err(|e| HomeLockError::Io(format!("{}: {e}", local.display())))?;
    let path = local.join(".lock");
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| HomeLockError::Io(format!("{}: {e}", path.display())))?;
    match file.try_lock() {
        Ok(()) => Ok(HomeLock { _file: file }),
        Err(fs::TryLockError::WouldBlock) => Err(HomeLockError::Held(home.to_path_buf())),
        Err(fs::TryLockError::Error(e)) => {
            Err(HomeLockError::Io(format!("{}: {e}", path.display())))
        }
    }
}

/// [`lock_home`] on this process's home
pub fn lock_this_home() -> Result<HomeLock, HomeLockError> {
    lock_home(&nandi_dir().map_err(HomeLockError::Io)?)
}

/// `nandi_home` (with a leading `~` expanded) if set, else the default
/// folder under `home`
fn resolve_nandi_dir(
    nandi_home: Option<std::ffi::OsString>,
    home: Option<PathBuf>,
) -> Result<PathBuf, String> {
    if let Some(value) = nandi_home.filter(|value| !value.is_empty()) {
        let path = PathBuf::from(value);
        if let Ok(rest) = path.strip_prefix("~") {
            let home = home.ok_or("Could not resolve the home directory for NANDI_HOME")?;
            return Ok(home.join(rest));
        }
        return Ok(path);
    }
    home.map(|home| home.join(HOME_DIR))
        .ok_or_else(|| "Could not resolve home directory".to_string())
}

/// Eight hex characters naming this Nandi on the machine, from its folder:
/// two Nandis with separate `NANDI_HOME`s get separate containers. Stable
/// while the folder stays put.
pub fn instance_tag() -> &'static str {
    static TAG: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TAG.get_or_init(|| {
        let dir = nandi_dir().unwrap_or_else(|_| PathBuf::from(HOME_DIR));
        tag_for(&dir)
    })
}

fn tag_for(dir: &Path) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(home_key(dir).as_bytes());
    digest[..4].iter().map(|b| format!("{b:02x}")).collect()
}

/// The text a home is known by: its [`canonical_home`] form, case-folded
/// on Windows, whose paths ignore case
fn home_key(dir: &Path) -> String {
    let text = canonical_home(dir).to_string_lossy().into_owned();
    if cfg!(windows) {
        text.to_lowercase()
    } else {
        text
    }
}

/// One spelling for one folder: absolute, `.` and `..` resolved, the
/// platform's separators, no trailing separator, and links resolved
/// through the deepest part that exists (without Windows' `\\?\` prefix).
/// Resolving only the existing part keeps the form the same before and
/// after the home is created.
pub fn canonical_home(dir: &Path) -> PathBuf {
    use std::path::Component;
    let absolute = if dir.is_absolute() {
        dir.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(dir))
            .unwrap_or_else(|_| dir.to_path_buf())
    };
    let mut lexical = PathBuf::new();
    for part in absolute.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                lexical.pop();
            }
            other => lexical.push(other.as_os_str()),
        }
    }
    let mut missing = Vec::new();
    let mut existing = lexical.as_path();
    loop {
        if let Ok(real) = fs::canonicalize(existing) {
            let mut out = strip_verbatim(real);
            out.extend(missing.iter().rev());
            return out;
        }
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                missing.push(name.to_os_string());
                existing = parent;
            }
            _ => return lexical,
        }
    }
}

/// `\\?\C:\x` as `C:\x`, and `\\?\UNC\host\share` as `\\host\share`
fn strip_verbatim(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path
    }
}

/// Whether two paths name one home, however either is spelled
pub fn same_home(a: &Path, b: &Path) -> bool {
    home_key(a) == home_key(b)
}

/// `~/.nandi`: the default home, also when `NANDI_HOME` or a profile
/// points elsewhere
pub fn default_home() -> Result<PathBuf, String> {
    resolve_nandi_dir(None, dirs::home_dir()).map(|dir| canonical_home(&dir))
}

/// Where this process keeps `preferences.json` and its machine-local
/// helpers: `shared` (the OS app data folder) for `~/.nandi`, which keeps
/// today's place so nobody loses settings, and the home itself for any
/// other home, so each profile has its own
pub fn app_data_dir_for(shared: PathBuf) -> PathBuf {
    if has_custom_home() {
        nandi_dir().unwrap_or(shared)
    } else {
        shared
    }
}

/// `~/.nandi/local` — machine-local state, never in git: the SQLite
/// projection, logs, agent workdirs, caches
pub fn local_dir() -> Result<PathBuf, String> {
    Ok(nandi_dir()?.join("local"))
}

/// `~/.nandi/local/state.db`
pub fn state_db_path() -> Result<PathBuf, String> {
    Ok(local_dir()?.join("state.db"))
}

/// `~/.nandi/local/logs` — audit logs (llm, egress, triggers)
pub fn logs_dir() -> Result<PathBuf, String> {
    Ok(local_dir()?.join("logs"))
}

/// `~/.nandi/local/work` — agents' ephemeral workdirs
pub fn work_dir() -> Result<PathBuf, String> {
    Ok(local_dir()?.join("work"))
}

/// Loads, applies `change`, and saves the config in `dir`
pub fn update_in(dir: &Path, change: impl FnOnce(&mut NandiConfig)) -> Result<(), String> {
    let mut config = load_from(dir)?;
    change(&mut config);
    save_to(dir, &config)
}

/// A missing config file yields the defaults.
pub fn load_from(dir: &Path) -> Result<NandiConfig, String> {
    let path = dir.join(CONFIG_FILE);
    let content = match fs::read_to_string(&path) {
        Ok(content) => content,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(NandiConfig::default()),
        Err(e) => {
            log::error!("Failed to read {}: {e}", path.display());
            return Err(format!("Failed to read config: {e}"));
        }
    };

    serde_json::from_str(&content).map_err(|e| {
        log::error!("Invalid config at {}: {e}", path.display());
        format!("Invalid config file {}: {e}", path.display())
    })
}

/// Writes via a temp file + rename so a crash never leaves a half-written config.
pub fn save_to(dir: &Path, config: &NandiConfig) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("Failed to create {}: {e}", dir.display()))?;

    let json = serde_json::to_string_pretty(config)
        .map_err(|e| format!("Failed to serialize config: {e}"))?;

    let path = dir.join(CONFIG_FILE);
    let tmp = dir.join(format!("{CONFIG_FILE}.tmp"));
    fs::write(&tmp, json).map_err(|e| format!("Failed to write config: {e}"))?;
    fs::rename(&tmp, &path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("Failed to save config: {e}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instance_tag_differs_per_folder_and_stays_put() {
        let a = tag_for(Path::new("/home/u/.nandi"));
        assert_eq!(a.len(), 8);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(a, tag_for(Path::new("/home/u/.nandi")));
        assert_ne!(a, tag_for(Path::new("/home/u/.nandi-b")));
    }

    #[test]
    fn only_a_home_other_than_the_default_is_scoped() {
        let default = Path::new("/home/u/.nandi");
        assert_eq!(scope_of(default, Some(default)), None);
        let other = Path::new("/home/u/.nandi-b");
        assert_eq!(scope_of(other, Some(default)), Some(tag_for(other)));
    }

    #[test]
    fn the_default_home_keeps_its_names_and_others_carry_their_tag() {
        assert_eq!(keyring_service_in(None), "com.nandi.app");
        assert_eq!(per_home_name_in("nandi-agents", None), "nandi-agents");
        assert_eq!(
            keyring_service_in(Some("ab12cd34")),
            "com.nandi.app.ab12cd34"
        );
        assert_eq!(
            per_home_name_in("nandi-egress", Some("ab12cd34")),
            "nandi-egress-ab12cd34"
        );
    }

    #[test]
    fn only_a_home_other_than_the_default_gets_its_own_webview_storage() {
        let home = Path::new("/home/u/.nandi-b");
        assert_eq!(webview_data_dir_in(home, None), None);
        assert_eq!(
            webview_data_dir_in(home, Some("ab12cd34")),
            Some(home.join("local").join("webview"))
        );
        assert_eq!(
            webview_store_id_for("ab12cd34"),
            webview_store_id_for("ab12cd34")
        );
        assert_ne!(
            webview_store_id_for("ab12cd34"),
            webview_store_id_for("ef56ab78")
        );
    }

    #[test]
    fn a_refused_launch_speaks_of_profiles() {
        let text = HomeLockError::Held(PathBuf::from("/home/u/.nandi-b")).to_string();
        assert!(text.contains("profile"), "{text}");
        assert!(!text.contains("NANDI_HOME"), "{text}");
    }

    #[test]
    fn two_homes_keep_their_secrets_in_different_keychain_services() {
        let default = Path::new("/home/u/.nandi");
        let service =
            |dir: &str| keyring_service_in(scope_of(Path::new(dir), Some(default)).as_deref());
        let (a, b) = (service("/home/u/.nandi-a"), service("/home/u/.nandi-b"));
        assert_ne!(a, b);
        assert_ne!(a, service("/home/u/.nandi"));
        assert_eq!(service("/home/u/.nandi"), "com.nandi.app");
    }

    #[test]
    fn one_folder_spelled_many_ways_is_one_home() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("nandi-home");
        let tag = tag_for(&home);
        // Not created yet, then created: the same
        let before = canonical_home(&home);
        std::fs::create_dir_all(&home).unwrap();
        assert_eq!(canonical_home(&home), before);
        assert_eq!(tag_for(&home), tag);
        let text = home.to_string_lossy().into_owned();
        let spellings = [
            format!("{text}{}", std::path::MAIN_SEPARATOR),
            format!("{text}/"),
            text.replace('\\', "/"),
            format!("{text}/./"),
            format!("{text}/../nandi-home"),
            format!("{}/./nandi-home", root.path().display()),
        ];
        for spelling in &spellings {
            let path = Path::new(spelling);
            assert_eq!(tag_for(path), tag, "{spelling}");
            assert_eq!(scope_of(path, Some(&home)), None, "{spelling}");
            assert!(!canonical_home(path).to_string_lossy().starts_with(r"\\?\"));
        }
        assert_ne!(tag_for(&root.path().join("other")), tag);
        // The lock follows: a second spelling finds the first one's lock
        let held = lock_home(&canonical_home(&home)).unwrap();
        assert!(matches!(
            lock_home(&canonical_home(Path::new(&spellings[1]))),
            Err(HomeLockError::Held(_))
        ));
        drop(held);
    }

    #[cfg(windows)]
    #[test]
    fn windows_homes_ignore_case() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("Nandi-Home");
        let upper = PathBuf::from(home.to_string_lossy().to_uppercase());
        let lower = PathBuf::from(home.to_string_lossy().to_lowercase());
        assert_eq!(tag_for(&upper), tag_for(&lower));
        std::fs::create_dir_all(&home).unwrap();
        assert_eq!(tag_for(&upper), tag_for(&home));
        assert_eq!(scope_of(&lower, Some(&upper)), None);
    }

    #[test]
    fn a_home_takes_one_lock_and_another_home_its_own() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let held = lock_home(a.path()).unwrap();
        assert!(a.path().join("local").join(".lock").exists());
        assert_eq!(
            lock_home(a.path()).unwrap_err(),
            HomeLockError::Held(a.path().to_path_buf())
        );
        let other = lock_home(b.path()).unwrap();
        drop(held);
        // Another test's child process can hold a copy of the lock's handle
        // for a moment between fork and exec, so allow it a few tries
        let again = (0..100)
            .find_map(|_| {
                lock_home(a.path()).ok().or_else(|| {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    None
                })
            })
            .expect("free once the holder ends");
        drop((other, again));
    }

    #[test]
    fn missing_file_yields_defaults() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(load_from(tmp.path()).unwrap(), NandiConfig::default());
    }

    #[test]
    fn round_trips_and_preserves_unknown_keys() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(
            tmp.path().join(CONFIG_FILE),
            r#"{"relay_url":"ws://10.0.0.5:8787/relay","futureSetting":42}"#,
        )
        .unwrap();

        let mut config = load_from(tmp.path()).unwrap();
        assert_eq!(
            config.relay_url.as_deref(),
            Some("ws://10.0.0.5:8787/relay")
        );
        config.relay_url = Some("ws://10.0.0.6:8787/relay".to_string());
        save_to(tmp.path(), &config).unwrap();

        let reloaded = load_from(tmp.path()).unwrap();
        assert_eq!(reloaded, config);
        assert_eq!(reloaded.extra["futureSetting"], 42);
    }

    #[test]
    fn nandi_home_replaces_the_default() {
        let home = Some(PathBuf::from("/home/ada"));
        assert_eq!(
            resolve_nandi_dir(None, home.clone()).unwrap(),
            PathBuf::from("/home/ada/.nandi")
        );
        assert_eq!(
            resolve_nandi_dir(Some("".into()), home.clone()).unwrap(),
            PathBuf::from("/home/ada/.nandi")
        );
        assert_eq!(
            resolve_nandi_dir(Some("/tmp/nandi-b".into()), home.clone()).unwrap(),
            PathBuf::from("/tmp/nandi-b")
        );
        assert_eq!(
            resolve_nandi_dir(Some("~/.nandi-a".into()), home).unwrap(),
            PathBuf::from("/home/ada/.nandi-a")
        );
        assert!(resolve_nandi_dir(None, None).is_err());
    }

    #[test]
    fn relay_url_uses_its_snake_case_key() {
        let tmp = tempfile::tempdir().unwrap();
        update_in(tmp.path(), |config| {
            config.relay_url = Some("ws://10.0.0.5:8787/relay".into());
        })
        .unwrap();
        let raw = fs::read_to_string(tmp.path().join(CONFIG_FILE)).unwrap();
        assert!(
            raw.contains(r#""relay_url": "ws://10.0.0.5:8787/relay""#),
            "{raw}"
        );
        assert_eq!(
            load_from(tmp.path()).unwrap().relay_url.as_deref(),
            Some("ws://10.0.0.5:8787/relay")
        );
    }

    #[test]
    fn rejects_invalid_json() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join(CONFIG_FILE), "{not json").unwrap();
        assert!(load_from(tmp.path()).is_err());
    }
}
