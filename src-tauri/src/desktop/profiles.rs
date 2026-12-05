//! Profiles from the UI (`utils::profiles` holds the list and its rules).
//! Desktop-only: opening a profile starts another Nandi process on this
//! computer, so there is no in-process switch and each home keeps its own
//! lock, keychain service and Docker names.

use std::path::PathBuf;

use serde::Serialize;
use tauri::{AppHandle, Manager};

use crate::utils::nandi_config::{canonical_home, nandi_dir, same_home, webview_data_dir};
use crate::utils::profiles::{name_of, Profile, ProfileStore, DEFAULT_NAME};

/// One profile, as the UI shows it
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProfileInfo {
    pub name: String,
    pub path: String,
    /// When a Nandi last started on it (RFC 3339)
    pub last_used: Option<String>,
    pub is_default: bool,
    /// This window's profile
    pub is_current: bool,
}

fn info(profile: Profile, store: &ProfileStore) -> ProfileInfo {
    let current = nandi_dir().ok();
    ProfileInfo {
        is_default: profile.is_default_in(store.default_home()),
        is_current: current.is_some_and(|home| same_home(&home, &profile.path)),
        path: profile.path.to_string_lossy().into_owned(),
        name: profile.name,
        last_used: profile.last_used,
    }
}

/// Every profile, `Default` first
#[tauri::command]
#[specta::specta]
pub fn list_profiles() -> Result<Vec<ProfileInfo>, String> {
    let store = ProfileStore::in_config_dir()?;
    Ok(store
        .list()
        .into_iter()
        .map(|profile| info(profile, &store))
        .collect())
}

/// Lists a new profile on `path` (created if it doesn't exist). It starts
/// with no secrets: the keychain service follows the folder.
#[tauri::command]
#[specta::specta]
pub fn create_profile(name: String, path: String) -> Result<ProfileInfo, String> {
    let store = ProfileStore::in_config_dir()?;
    let path = PathBuf::from(path);
    if path.as_os_str().is_empty() {
        return Err("Choose a folder for the profile".to_string());
    }
    let profile = store.add(&name, &path)?;
    Ok(info(profile, &store))
}

/// Renames a profile (not `Default`)
#[tauri::command]
#[specta::specta]
pub fn rename_profile(path: String, name: String) -> Result<(), String> {
    ProfileStore::in_config_dir()?.rename(&PathBuf::from(path), &name)
}

/// Takes a profile off the list (not `Default`); its folder stays
#[tauri::command]
#[specta::specta]
pub fn remove_profile(path: String) -> Result<(), String> {
    ProfileStore::in_config_dir()?.remove(&PathBuf::from(path))
}

/// Starts a new Nandi on a listed profile. If one is already open on it,
/// the new process exits at the home lock.
#[tauri::command]
#[specta::specta]
pub fn open_profile(path: String) -> Result<(), String> {
    let store = ProfileStore::in_config_dir()?;
    let profile = store
        .find(&canonical_home(&PathBuf::from(path)))
        .ok_or("That profile isn't on the list")?;
    let exe = std::env::current_exe().map_err(|e| format!("Couldn't find Nandi: {e}"))?;
    std::process::Command::new(exe)
        .arg("--home")
        .arg(&profile.path)
        .spawn()
        .map(drop)
        .map_err(|e| format!("Couldn't start Nandi on {}: {e}", profile.name))
}

/// Opens the windows tauri.conf.json declares. They are `"create": false`
/// there, so none exists until this home's lock is taken: a refused launch
/// shows only its message. A profile other than the default gets its own
/// webview storage, so profiles don't share UI settings.
pub fn open_windows(app: &AppHandle) -> tauri::Result<()> {
    let data_dir = webview_data_dir();
    for config in &app.config().app.windows {
        let mut window = tauri::WebviewWindowBuilder::from_config(app, config)?;
        if let Some(dir) = &data_dir {
            window = window.data_directory(dir.clone());
        }
        #[cfg(target_os = "macos")]
        if let Some(id) = crate::utils::nandi_config::webview_store_id() {
            window = window.data_store_identifier(id);
        }
        window.build()?;
    }
    Ok(())
}

/// Puts the profile's name in the main window's title, unless it is
/// `Default`
pub fn name_the_window(app: &AppHandle) {
    let (Ok(store), Ok(home)) = (ProfileStore::in_config_dir(), nandi_dir()) else {
        return;
    };
    let name = name_of(&store, &home);
    if name == DEFAULT_NAME {
        return;
    }
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.set_title(&format!("Nandi - {name}"));
    }
}
