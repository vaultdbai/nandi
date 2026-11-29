//! Signed updates of the tracker list, from the default registry.
//!
//! ```text
//! a registry refresh (`marketplace::indexes`), at most once an hour unless forced
//!   ─▶ fetch `trackers.json` from github.com/vaultdbai/nandi-registry
//!   ─▶ [`accept`]: at most [`MOST_BYTES`], parses, signed by the first-party
//!      key the app ships (`marketplace::trust::FIRST_PARTY_PUBLIC_KEY`),
//!      the signature names its domains' digest, every domain a plain host
//!      name, 1 to `MOST_DOMAINS` of them
//!        refused, or the registry unreachable ─▶ the list in use stays, logged
//!        newer than the list in use            ─▶ in use, and kept in
//!                                                 `~/.nandi/local/cache/trackers.json`
//!        not newer                              ─▶ nothing changes
//! ```
//!
//! At start the kept file is checked again the same way; the list in use is
//! the kept one when it checks out and is newer than the shipped copy, else
//! the shipped copy. Offline, nothing changes. A list only refuses sites: a
//! bad list can break a page, never let an agent reach one.
//!
//! The signature is the publisher statement packs use
//! (`marketplace::signature`): kind `trackers`, id `trackers`, the list's
//! version, and in place of a commit the list's digest
//! (`domain::trackers::digest`).

use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::services::domain::trackers::{digest, TrackerList};
use crate::services::marketplace::signature;

/// The list's file, at the registry's root and in the cache folder
pub const FILE: &str = "trackers.json";

/// What the signed statement names as its kind and id
pub const SIGNED_AS: &str = "trackers";

/// The largest list file read (the source list is about 100 KB)
pub const MOST_BYTES: usize = 4 * 1024 * 1024;

/// How long after one check the next refresh asks again (unless forced)
const RECHECK: Duration = Duration::from_secs(60 * 60);

/// `trackers.json` as the registry publishes it. Its `sources` (credits)
/// and anything else are not read.
#[derive(Debug, Deserialize)]
struct SignedFile {
    version: String,
    domains: Vec<String>,
    /// The digest the publisher signed; recomputed, and must match
    #[serde(default)]
    digest: Option<String>,
    #[serde(default)]
    signature: Option<String>,
}

/// A registry copy, checked: the list, or why it was refused
pub fn accept(bytes: &[u8], public_key: &str) -> Result<TrackerList, String> {
    if bytes.len() > MOST_BYTES {
        return Err(format!(
            "it is {} bytes, more than {MOST_BYTES}",
            bytes.len()
        ));
    }
    let file: SignedFile =
        serde_json::from_slice(bytes).map_err(|e| format!("it isn't a tracker list: {e}"))?;
    let signature = file
        .signature
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| "it isn't signed".to_string())?;
    let named = digest(&file.domains);
    if file.digest.as_deref().is_some_and(|d| d != named) {
        return Err("its digest doesn't match its domains".to_string());
    }
    let version = file.version.trim().trim_start_matches('v');
    if !signature::verify(public_key, signature, SIGNED_AS, SIGNED_AS, version, &named) {
        return Err("its signature doesn't check out".to_string());
    }
    TrackerList::from_signed(version, &file.domains)
}

/// What came of offering a registry copy
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Offered {
    /// Now in use, at this version
    Updated(String),
    /// Signed and good, but not newer than the list in use
    NotNewer,
    /// Refused, and why; the list in use stays
    Refused(String),
}

/// The list in use, and where the last good signed one is kept
pub struct TrackerLists {
    public_key: String,
    kept: PathBuf,
    in_use: RwLock<Arc<TrackerList>>,
    last_check: Mutex<Option<Instant>>,
}

static SHIPPED: LazyLock<Arc<TrackerList>> =
    LazyLock::new(|| Arc::new(TrackerList::shipped().clone()));

impl TrackerLists {
    /// Lists checked against `public_key`, kept in `cache_dir`. Reads the
    /// kept list now.
    pub fn new(public_key: &str, cache_dir: &Path) -> Self {
        let kept = cache_dir.join(FILE);
        let in_use = match std::fs::read(&kept) {
            Ok(bytes) => match accept(&bytes, public_key) {
                Ok(list) if list.version() > SHIPPED.version() => Arc::new(list),
                Ok(_) => SHIPPED.clone(),
                Err(why) => {
                    log::warn!(
                        "Using the shipped tracker list: the kept copy at {} was refused ({why})",
                        kept.display()
                    );
                    SHIPPED.clone()
                }
            },
            Err(_) => SHIPPED.clone(),
        };
        Self {
            public_key: public_key.to_string(),
            kept,
            in_use: RwLock::new(in_use),
            last_check: Mutex::new(None),
        }
    }

    /// The list in use now
    pub fn current(&self) -> Arc<TrackerList> {
        self.in_use
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Whether a refresh should ask the registry now; marks it asked
    pub fn due(&self, force: bool) -> bool {
        let mut last = self.last_check.lock().unwrap_or_else(|e| e.into_inner());
        let due = force || last.is_none_or(|at| at.elapsed() >= RECHECK);
        if due {
            *last = Some(Instant::now());
        }
        due
    }

    /// What the registry answered: a copy to check, or why it couldn't be
    /// read (offline, rate-limited, no such file). Never fails: the list in
    /// use stays unless a newer good one came.
    pub fn fetched(&self, result: Result<Vec<u8>, String>) -> Offered {
        let offered = match result {
            Ok(bytes) => self.offer(&bytes),
            Err(why) => Offered::Refused(why),
        };
        match &offered {
            Offered::Updated(version) => log::info!(
                "Tracker list updated to {version} ({} domains)",
                self.current().size()
            ),
            Offered::NotNewer => {}
            Offered::Refused(why) => log::info!(
                "Kept tracker list {}: the registry's copy wasn't used ({why})",
                self.current().version()
            ),
        }
        offered
    }

    fn offer(&self, bytes: &[u8]) -> Offered {
        let list = match accept(bytes, &self.public_key) {
            Ok(list) => list,
            Err(why) => return Offered::Refused(why),
        };
        let mut in_use = self.in_use.write().unwrap_or_else(|e| e.into_inner());
        if list.version() <= in_use.version() {
            return Offered::NotNewer;
        }
        // Kept first: a list that can't be kept is still used this session
        if let Err(e) = crate::services::repos::fs_atomic::write_atomic(&self.kept, bytes) {
            log::warn!(
                "Couldn't keep the tracker list at {}: {e}",
                self.kept.display()
            );
        }
        let version = list.version().to_string();
        *in_use = Arc::new(list);
        Offered::Updated(version)
    }
}

static LISTS: OnceLock<TrackerLists> = OnceLock::new();

/// Sets up the app's lists, checked against the first-party key, kept in
/// `cache_dir` (`~/.nandi/local/cache`). Once; later calls are ignored.
pub fn init(cache_dir: &Path) {
    LISTS.get_or_init(|| {
        TrackerLists::new(
            crate::services::marketplace::trust::FIRST_PARTY_PUBLIC_KEY,
            cache_dir,
        )
    });
}

/// The app's lists, once set up
pub fn lists() -> Option<&'static TrackerLists> {
    LISTS.get()
}

/// The list in use: the last good signed one, else the shipped copy
pub fn current() -> Arc<TrackerList> {
    lists().map_or_else(|| SHIPPED.clone(), TrackerLists::current)
}
