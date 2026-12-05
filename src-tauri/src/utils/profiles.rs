//! Profiles: named Nandi homes, so one person can keep work and private
//! Nandis apart and run several at once (never two on one home).
//!
//! A profile is a `NANDI_HOME` folder with a name. The list lives in
//! `profiles.json` in the OS config folder, outside every home, because it
//! is read before any home is chosen. Removing a profile only removes it
//! from the list; its folder is never deleted. Each profile is fully
//! separate: its own folder, keychain service and Docker names
//! ([`super::nandi_config`]), and it starts with no secrets.
//!
//! Which home a launch uses ([`startup_home`]): `--home` or `--profile`,
//! then `NANDI_HOME`, then the last used profile, then `~/.nandi`.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::nandi_config::{canonical_home, same_home};

/// The name of `~/.nandi`, always listed first
pub const DEFAULT_NAME: &str = "Default";

const FILE_NAME: &str = "profiles.json";

/// One listed profile
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    pub path: PathBuf,
    /// When a Nandi last started on it (RFC 3339)
    #[serde(default)]
    pub last_used: Option<String>,
}

impl Profile {
    pub fn is_default_in(&self, default_home: &Path) -> bool {
        same_home(&self.path, default_home)
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct ProfilesFile {
    #[serde(default)]
    profiles: Vec<Profile>,
}

/// The list in `profiles.json`
#[derive(Debug, Clone)]
pub struct ProfileStore {
    file: PathBuf,
    default_home: PathBuf,
}

impl ProfileStore {
    /// The list in the OS config folder (`<config dir>/nandi/profiles.json`)
    pub fn in_config_dir() -> Result<Self, String> {
        let dir = dirs::config_dir().ok_or("Could not resolve the config directory")?;
        Ok(Self::at(
            dir.join(env!("CARGO_PKG_NAME")).join(FILE_NAME),
            super::nandi_config::default_home()?,
        ))
    }

    pub fn at(file: PathBuf, default_home: PathBuf) -> Self {
        Self { file, default_home }
    }

    pub fn default_home(&self) -> &Path {
        &self.default_home
    }

    /// What the file holds. A missing or unreadable file is an empty list:
    /// the profiles are a convenience, so Nandi still starts on `~/.nandi`.
    fn read(&self) -> Vec<Profile> {
        let Ok(text) = fs::read_to_string(&self.file) else {
            return Vec::new();
        };
        match serde_json::from_str::<ProfilesFile>(&text) {
            Ok(file) => file.profiles,
            Err(e) => {
                log::warn!("Ignoring unreadable {}: {e}", self.file.display());
                Vec::new()
            }
        }
    }

    fn write(&self, profiles: &[Profile]) -> Result<(), String> {
        if let Some(dir) = self.file.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let text = serde_json::to_string_pretty(&ProfilesFile {
            profiles: profiles.to_vec(),
        })
        .map_err(|e| e.to_string())?;
        let temp = self.file.with_extension("tmp");
        fs::write(&temp, text).map_err(|e| format!("{}: {e}", temp.display()))?;
        fs::rename(&temp, &self.file).map_err(|e| {
            let _ = fs::remove_file(&temp);
            format!("{}: {e}", self.file.display())
        })
    }

    /// Every profile, `Default` first, then the rest by name
    pub fn list(&self) -> Vec<Profile> {
        let stored = self.read();
        let last_used = stored
            .iter()
            .find(|p| p.is_default_in(&self.default_home))
            .and_then(|p| p.last_used.clone());
        let mut rest: Vec<Profile> = stored
            .into_iter()
            .filter(|p| !p.is_default_in(&self.default_home))
            .collect();
        rest.sort_by_key(|p| p.name.to_lowercase());
        let mut all = vec![Profile {
            name: DEFAULT_NAME.to_string(),
            path: self.default_home.clone(),
            last_used,
        }];
        all.extend(rest);
        all
    }

    /// The listed profile whose folder is `path`
    pub fn find(&self, path: &Path) -> Option<Profile> {
        self.list().into_iter().find(|p| same_home(&p.path, path))
    }

    /// Lists a new profile on `path` (canonical form), making the folder if
    /// it doesn't exist, and returns it. A folder that can't be made, or a
    /// path that isn't absolute (it would land wherever Nandi was started),
    /// lists nothing.
    pub fn add(&self, name: &str, path: &Path) -> Result<Profile, String> {
        let name = self.checked_name(name, None)?;
        if !path.is_absolute() {
            return Err("Choose the profile's folder by its full path".to_string());
        }
        let path = canonical_home(path);
        if self.find(&path).is_some() {
            return Err("That folder is already a profile".to_string());
        }
        fs::create_dir_all(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let profile = Profile {
            name,
            path,
            last_used: None,
        };
        let mut stored = self.read();
        stored.push(profile.clone());
        self.write(&stored)?;
        Ok(profile)
    }

    /// Renames the profile on `path`. `Default` keeps its name.
    pub fn rename(&self, path: &Path, name: &str) -> Result<(), String> {
        self.require_not_default(path, "rename")?;
        let name = self.checked_name(name, Some(path))?;
        let mut stored = self.read();
        let entry = stored
            .iter_mut()
            .find(|p| same_home(&p.path, path))
            .ok_or("No such profile")?;
        entry.name = name;
        self.write(&stored)
    }

    /// Takes the profile on `path` off the list; its folder stays
    pub fn remove(&self, path: &Path) -> Result<(), String> {
        self.require_not_default(path, "remove")?;
        let mut stored = self.read();
        let before = stored.len();
        stored.retain(|p| !same_home(&p.path, path));
        if stored.len() == before {
            return Err("No such profile".to_string());
        }
        self.write(&stored)
    }

    /// Records that a Nandi started on `path`. The default home is stored
    /// too, so it can be the last used.
    pub fn mark_used(&self, path: &Path, when: chrono::DateTime<chrono::Utc>) {
        let mut stored = self.read();
        let stamp = Some(when.to_rfc3339());
        match stored.iter_mut().find(|p| same_home(&p.path, path)) {
            Some(entry) => entry.last_used = stamp,
            None if same_home(path, &self.default_home) => stored.push(Profile {
                name: DEFAULT_NAME.to_string(),
                path: canonical_home(path),
                last_used: stamp,
            }),
            // An unlisted folder (a bare NANDI_HOME) isn't a profile
            None => return,
        }
        if let Err(e) = self.write(&stored) {
            log::warn!("Could not record the last used profile: {e}");
        }
    }

    /// The profile a Nandi started on most recently
    pub fn last_used(&self) -> Option<Profile> {
        self.list()
            .into_iter()
            .filter(|p| p.last_used.is_some())
            .max_by(|a, b| a.last_used.cmp(&b.last_used))
    }

    fn require_not_default(&self, path: &Path, verb: &str) -> Result<(), String> {
        if same_home(path, &self.default_home) {
            return Err(format!("The {DEFAULT_NAME} profile can't be {verb}d"));
        }
        Ok(())
    }

    /// A trimmed name that is not empty, not `Default`, and not another
    /// profile's (`own` is the profile being renamed)
    fn checked_name(&self, name: &str, own: Option<&Path>) -> Result<String, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Give the profile a name".to_string());
        }
        let taken = self.list().into_iter().any(|p| {
            p.name.eq_ignore_ascii_case(name) && own.is_none_or(|own| !same_home(&p.path, own))
        });
        if taken {
            return Err(format!("There is already a profile named {name}"));
        }
        Ok(name.to_string())
    }
}

/// What a launch asked for
#[derive(Debug, Default)]
pub struct StartupRequest {
    /// `--home <path>`
    pub home: Option<PathBuf>,
    /// `--profile <name>`
    pub profile: Option<String>,
    /// `NANDI_HOME` is set
    pub env_home: bool,
}

/// The home to run on, as set by the launch: the folder to use as
/// `NANDI_HOME`, or `None` to leave the environment as it is (`NANDI_HOME`
/// when set, else `~/.nandi`). An explicit request always names its folder,
/// so it wins over an inherited `NANDI_HOME`.
pub fn startup_home(
    request: &StartupRequest,
    store: &ProfileStore,
) -> Result<Option<PathBuf>, String> {
    if let Some(home) = &request.home {
        return Ok(Some(home.clone()));
    }
    if let Some(name) = &request.profile {
        return store
            .list()
            .into_iter()
            .find(|p| p.name.eq_ignore_ascii_case(name.trim()))
            .map(|p| Some(p.path))
            .ok_or_else(|| format!("No profile named {name}. Run nandi --help for usage."));
    }
    if request.env_home {
        return Ok(None);
    }
    Ok(store
        .last_used()
        .filter(|p| !p.is_default_in(&store.default_home))
        .map(|p| p.path))
}

/// The name of the profile on `home`, or its folder's name when `home`
/// isn't listed (a bare `NANDI_HOME`)
pub fn name_of(store: &ProfileStore, home: &Path) -> String {
    store.find(home).map(|p| p.name).unwrap_or_else(|| {
        home.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| home.display().to_string())
    })
}

/// Applies the launch's request: sets `NANDI_HOME` to the chosen home. Run
/// before anything reads [`super::nandi_config::nandi_dir`].
pub fn apply_startup(request: &StartupRequest) -> Result<(), String> {
    let store = ProfileStore::in_config_dir()?;
    if let Some(home) = startup_home(request, &store)? {
        std::env::set_var(super::nandi_config::HOME_ENV, home);
    }
    Ok(())
}

/// Records this process's home as the last used profile (a bare
/// `NANDI_HOME` that isn't a profile is left out)
pub fn remember_this_home() {
    if let (Ok(store), Ok(home)) = (
        ProfileStore::in_config_dir(),
        super::nandi_config::nandi_dir(),
    ) {
        store.mark_used(&home, chrono::Utc::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(dir: &Path) -> ProfileStore {
        ProfileStore::at(
            dir.join("cfg").join(FILE_NAME),
            dir.join("home").join(".nandi"),
        )
    }

    fn names(store: &ProfileStore) -> Vec<String> {
        store.list().into_iter().map(|p| p.name).collect()
    }

    #[test]
    fn default_is_always_listed_first_even_without_a_file() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store(tmp.path());
        assert_eq!(names(&store), ["Default"]);
        store.add("Work", &tmp.path().join("work")).unwrap();
        store.add("Art", &tmp.path().join("art")).unwrap();
        assert_eq!(names(&store), ["Default", "Art", "Work"]);
    }

    #[test]
    fn corrupt_file_is_an_empty_list_and_is_replaced_on_write() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store(tmp.path());
        fs::create_dir_all(tmp.path().join("cfg")).unwrap();
        fs::write(tmp.path().join("cfg").join(FILE_NAME), "{ not json").unwrap();
        assert_eq!(names(&store), ["Default"]);
        store.add("Work", &tmp.path().join("work")).unwrap();
        assert_eq!(names(&store), ["Default", "Work"]);
    }

    #[test]
    fn add_checks_the_name_and_the_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store(tmp.path());
        let work = tmp.path().join("work");
        store.add("  Work ", &work).unwrap();
        assert_eq!(names(&store), ["Default", "Work"]);
        assert!(store.add("", &tmp.path().join("a")).is_err());
        assert!(store.add("work", &tmp.path().join("b")).is_err());
        assert!(store.add("default", &tmp.path().join("c")).is_err());
        // The same folder, spelled another way
        let respelled = tmp.path().join("x").join("..").join("work");
        assert!(store.add("Other", &respelled).is_err());
        // The default home is already listed
        assert!(store
            .add("Home", &tmp.path().join("home").join(".nandi"))
            .is_err());
    }

    /// Seen live: a folder Windows refused (os error 123) still left the
    /// profile on the list, and a relative path was taken against the
    /// folder Nandi started in
    #[test]
    fn add_makes_the_folder_and_lists_nothing_when_it_cannot() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store(tmp.path());
        let work = tmp.path().join("new").join("work");
        store.add("Work", &work).unwrap();
        assert!(work.is_dir());

        let blocked = tmp.path().join("file");
        fs::write(&blocked, "not a folder").unwrap();
        assert!(store.add("Blocked", &blocked.join("inside")).is_err());
        assert!(store.add("Relative", Path::new("relative-folder")).is_err());
        assert_eq!(names(&store), ["Default", "Work"]);
    }

    #[test]
    fn rename_and_remove_keep_the_folder_and_protect_default() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store(tmp.path());
        let work = tmp.path().join("work");
        fs::create_dir_all(&work).unwrap();
        fs::write(work.join("keep.txt"), "x").unwrap();
        store.add("Work", &work).unwrap();
        store.add("Art", &tmp.path().join("art")).unwrap();

        store.rename(&work, "Job").unwrap();
        assert_eq!(names(&store), ["Default", "Art", "Job"]);
        assert!(store.rename(&work, "Art").is_err());
        // Renaming to its own name (another case) is fine
        store.rename(&work, "JOB").unwrap();
        assert!(store.rename(&store.default_home, "Mine").is_err());

        store.remove(&work).unwrap();
        assert_eq!(names(&store), ["Default", "Art"]);
        assert!(work.join("keep.txt").is_file());
        assert!(store.remove(&work).is_err());
        assert!(store.remove(&store.default_home).is_err());
    }

    #[test]
    fn mark_used_picks_the_last_used_and_ignores_unlisted_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store(tmp.path());
        let work = tmp.path().join("work");
        store.add("Work", &work).unwrap();
        assert!(store.last_used().is_none());

        let t0 = chrono::Utc::now();
        store.mark_used(&work, t0);
        assert_eq!(store.last_used().unwrap().name, "Work");
        store.mark_used(&store.default_home, t0 + chrono::Duration::seconds(5));
        assert_eq!(store.last_used().unwrap().name, "Default");
        store.mark_used(&tmp.path().join("bare"), t0 + chrono::Duration::seconds(9));
        assert_eq!(store.last_used().unwrap().name, "Default");
        assert_eq!(names(&store), ["Default", "Work"]);
    }

    #[test]
    fn startup_order_is_arg_then_env_then_last_used_then_default() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store(tmp.path());
        let work = tmp.path().join("work");
        let art = tmp.path().join("art");
        store.add("Work", &work).unwrap();
        store.add("Art", &art).unwrap();
        let none = StartupRequest::default();

        // Nothing used yet: ~/.nandi
        assert_eq!(startup_home(&none, &store).unwrap(), None);

        store.mark_used(&work, chrono::Utc::now());
        assert_eq!(
            startup_home(&none, &store).unwrap(),
            Some(canonical_home(&work))
        );

        // NANDI_HOME beats the last used profile
        let env = StartupRequest {
            env_home: true,
            ..Default::default()
        };
        assert_eq!(startup_home(&env, &store).unwrap(), None);

        // --profile and --home beat NANDI_HOME
        let by_name = StartupRequest {
            profile: Some("art".into()),
            env_home: true,
            ..Default::default()
        };
        assert_eq!(
            startup_home(&by_name, &store).unwrap(),
            Some(canonical_home(&art))
        );
        let by_path = StartupRequest {
            home: Some(tmp.path().join("elsewhere")),
            profile: Some("art".into()),
            env_home: true,
        };
        assert_eq!(
            startup_home(&by_path, &store).unwrap(),
            Some(tmp.path().join("elsewhere"))
        );

        // Default by name names its folder, so it wins over an inherited NANDI_HOME
        let default = StartupRequest {
            profile: Some("Default".into()),
            ..Default::default()
        };
        assert_eq!(
            startup_home(&default, &store).unwrap(),
            Some(store.default_home.clone())
        );
        let missing = StartupRequest {
            profile: Some("nope".into()),
            ..Default::default()
        };
        assert!(startup_home(&missing, &store).unwrap_err().contains("nope"));

        // Last used is the default home: leave the environment alone
        store.mark_used(
            &store.default_home,
            chrono::Utc::now() + chrono::Duration::seconds(5),
        );
        assert_eq!(startup_home(&none, &store).unwrap(), None);
    }

    #[test]
    fn names_a_home_by_its_profile_or_its_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store(tmp.path());
        let work = tmp.path().join("work");
        store.add("Work", &work).unwrap();
        assert_eq!(name_of(&store, &work), "Work");
        assert_eq!(name_of(&store, &store.default_home), "Default");
        assert_eq!(name_of(&store, &tmp.path().join("bare")), "bare");
    }
}
