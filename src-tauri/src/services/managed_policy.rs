//! Enterprise managed policy loader and runtime accessors.
//!
//! Reads the OS-protected `managed-policy.yaml`:
//! - Windows: `%ProgramData%\Nandi\managed-policy.yaml`
//! - macOS: `/Library/Application Support/Nandi/managed-policy.yaml`
//! - Linux: `/etc/nandi/managed-policy.yaml`
//!
//! When the build pins `NANDI_ORG_POLICY_PUBKEY` (via `.env.local` in
//! `build.rs`), the file is required and MUST carry a valid detached Ed25519
//! signature at `managed-policy.yaml.sig` (written by `nandi sign --kind
//! policy --file ...`) and must not be expired. Any failure fails closed:
//! agent runs and gated actions are refused with the exact reason.
//!
//! When no key is pinned, the file is never read: Nandi is unmanaged
//! whatever sits in that folder. Anyone can create a folder under
//! ProgramData, so an unsigned file proves nothing about who wrote it.
//!
//! The file is read again only when it or its signature changes (or once a
//! minute). While a read fails, the last good policy stands for [`GRACE`],
//! so IT replacing the two files one after the other doesn't fail runs.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime};

use chrono::{DateTime, Utc};
use serde::Serialize;
use specta::Type;

use crate::db::Db;
use crate::services::domain::managed_policy::{
    AllowDeny, ManagedPolicyDoc, ManagedSettings, PhraseMode, MANAGED_POLICY_ID,
};
use crate::services::domain::policy::{BrokenPolicy, PolicySet};
use crate::services::marketplace::signature;

/// File name inside the OS-managed directory
pub const POLICY_FILE: &str = "managed-policy.yaml";
/// Detached Ed25519 signature file next to [`POLICY_FILE`]
pub const SIG_FILE: &str = "managed-policy.yaml.sig";

/// The org policy public key pinned at build time (`option_env!`)
pub fn pinned_pubkey() -> Option<&'static str> {
    option_env!("NANDI_ORG_POLICY_PUBKEY")
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

/// The OS-protected directory where IT deploys `managed-policy.yaml`
pub fn default_path() -> PathBuf {
    #[cfg(windows)]
    {
        let root = std::env::var_os("ProgramData")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
        root.join("Nandi").join(POLICY_FILE)
    }
    #[cfg(target_os = "macos")]
    {
        PathBuf::from("/Library/Application Support/Nandi").join(POLICY_FILE)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        PathBuf::from("/etc").join("nandi").join(POLICY_FILE)
    }
}

/// Path to the detached signature for `policy_path` (`<path>.sig`)
pub fn signature_path(policy_path: &Path) -> PathBuf {
    let mut name = policy_path.file_name().unwrap_or_default().to_os_string();
    name.push(".sig");
    policy_path.with_file_name(name)
}

/// Loaded state of the organization's managed policy
#[derive(Debug, Clone, PartialEq)]
pub enum LoadedPolicy {
    /// The build pins no policy key: standard standalone behavior
    Unmanaged,
    /// A signed, valid managed policy is active on this machine
    Active {
        doc: Box<ManagedPolicyDoc>,
        path: PathBuf,
    },
    /// Fail-closed: pinned key requires a valid file, or present file is invalid
    Blocked { reason: String, path: PathBuf },
}

/// Read-only status exposed to the UI (`bindings.ts`) so locked settings can
/// display "Managed by your organization"
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ManagedPolicyStatus {
    /// True when a managed policy is active or fail-closed blocked
    pub managed: bool,
    /// Organization name from the document, if any
    pub org: Option<String>,
    /// Policy version, if loaded
    pub version: Option<u32>,
    /// RFC 3339 expiry timestamp, if any
    pub expires_at: Option<String>,
    /// Why Nandi is not managed, when it isn't
    pub detail: Option<String>,
    /// Non-empty when fail-closed (runs blocked until IT fixes it)
    pub blocked: Option<String>,
    /// Effective settings in force (unmanaged defaults when unmanaged)
    pub settings: ManagedSettings,
}

impl LoadedPolicy {
    pub fn settings(&self) -> ManagedSettings {
        match self {
            Self::Unmanaged => ManagedSettings::unmanaged(),
            Self::Active { doc, .. } => doc.settings(),
            // When fail-closed, lock down every surface and auto-approve path
            Self::Blocked { .. } => ManagedSettings {
                companion: false,
                personal_notes: false,
                visible_browser: false,
                phone_pairing: AllowDeny::Deny,
                auto_approve: AllowDeny::Deny,
                delegation_automations: AllowDeny::Deny,
                trial: false,
                public_registries: false,
                // A broken policy loosens nothing: the phrase stays required
                lock_box_phrase: PhraseMode::Required,
                always_allow_signin: AllowDeny::Deny,
            },
        }
    }

    pub fn status(&self) -> ManagedPolicyStatus {
        match self {
            Self::Unmanaged => ManagedPolicyStatus {
                managed: false,
                org: None,
                version: None,
                expires_at: None,
                detail: Some(NOT_MANAGED.to_string()),
                blocked: None,
                settings: self.settings(),
            },
            Self::Active { doc, .. } => ManagedPolicyStatus {
                managed: true,
                org: doc.org.clone(),
                version: Some(doc.version),
                expires_at: doc.expires_at.clone(),
                detail: None,
                blocked: None,
                settings: self.settings(),
            },
            Self::Blocked { reason, .. } => ManagedPolicyStatus {
                managed: true,
                org: None,
                version: None,
                expires_at: None,
                detail: None,
                blocked: Some(reason.clone()),
                settings: self.settings(),
            },
        }
    }

    /// Merges the managed policy into a user `PolicySet` so org rules always
    /// apply and a blocked managed policy stops every agent
    pub fn merge_into(&self, mut set: PolicySet) -> PolicySet {
        match self {
            Self::Unmanaged => set,
            Self::Active { doc, .. } => {
                if let Some(policy) = doc.to_domain_policy() {
                    set.policies.insert(0, policy);
                }
                set
            }
            Self::Blocked { reason, .. } => {
                set.broken
                    .insert(0, BrokenPolicy::new(MANAGED_POLICY_ID, "", reason));
                set
            }
        }
    }

    /// Returns an error if the managed policy is fail-closed blocked
    pub fn ensure_ok(&self) -> Result<(), String> {
        match self {
            Self::Blocked { reason, .. } => Err(reason.clone()),
            _ => Ok(()),
        }
    }

    /// Corporate install location for `dependency` on `os`, if set
    pub fn dependency_install(&self, dependency: &str, os: &str) -> Option<String> {
        match self {
            Self::Active { doc, .. } => doc.dependency_install(dependency, os).map(String::from),
            _ => None,
        }
    }
}

/// What the status says on a build that pins no policy key
pub const NOT_MANAGED: &str = "Not managed: this build pins no policy key";

/// The `local_settings` key holding the highest policy version this
/// computer used. A tripwire behind the locked folder, not a guarantee:
/// `state.db` is the user's own file, so a user who could swap in an older
/// signed policy could also lower this. The folder's ACL is what stops the
/// swap.
pub const HIGHEST_VERSION_KEY: &str = "managed_policy.highest_version";

/// What a load checks besides the signature and the document
#[derive(Debug, Clone, Copy)]
pub struct LoadRules<'a> {
    /// The org's public key the build pins. `None`: the file is never read
    pub pinned_key: Option<&'a str>,
    pub now: DateTime<Utc>,
    /// The highest version this computer already used: a lower one is refused
    pub min_version: u32,
    /// The folder and files must belong to Administrators or SYSTEM (root
    /// on Unix). Off only in tests, whose temp folders the user owns.
    pub check_owner: bool,
}

/// Loads and validates `policy_path` under `rules`. With no pinned key the
/// file is never read.
pub fn load_from(policy_path: &Path, rules: &LoadRules) -> LoadedPolicy {
    let Some(pubkey) = rules.pinned_key else {
        return LoadedPolicy::Unmanaged;
    };
    let blocked = |reason: String| LoadedPolicy::Blocked {
        path: policy_path.to_path_buf(),
        reason,
    };
    let sig_path = signature_path(policy_path);
    // Checked, then read: a swap in between would need write access to the
    // folder, which this check refuses (owner and ACL), so the gap is
    // closed by the same rule rather than by opening handles first
    if let Err(reason) = place::check(policy_path, &sig_path, rules.check_owner) {
        return blocked(reason);
    }
    let bytes = match std::fs::read(policy_path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return blocked(format!(
                "Your organization's policy file is missing ({}). Ask IT to deploy {POLICY_FILE} and {SIG_FILE}.",
                policy_path.display()
            ));
        }
        Err(e) => {
            return blocked(format!(
                "Couldn't read your organization's policy file ({}): {e}",
                policy_path.display()
            ));
        }
    };

    let Ok(sig) = std::fs::read_to_string(&sig_path) else {
        return blocked(format!(
            "Your organization's policy file is unsigned: missing {}",
            sig_path.display()
        ));
    };
    if !signature::verify_policy(pubkey, sig.trim(), &bytes) {
        return blocked(format!(
            "Your organization's policy signature failed verification ({}). It may have been modified.",
            policy_path.display()
        ));
    }

    let Ok(yaml) = std::str::from_utf8(&bytes) else {
        return blocked(format!(
            "Your organization's policy file ({}) isn't valid UTF-8",
            policy_path.display()
        ));
    };
    let doc = match ManagedPolicyDoc::parse(yaml, rules.now) {
        Ok(doc) => doc,
        Err(e) => return blocked(e.to_string()),
    };
    if doc.expires_at.is_none() {
        return blocked(
            "Your organization's policy has no expires_at. A signed policy must say when it expires: ask IT to add it and sign again."
                .to_string(),
        );
    }
    if doc.version < rules.min_version {
        return blocked(format!(
            "Your organization's policy is version {}, older than version {} this computer already used. Ask IT to deploy the current policy.",
            doc.version, rules.min_version
        ));
    }
    LoadedPolicy::Active {
        doc: Box::new(doc),
        path: policy_path.to_path_buf(),
    }
}

/// Where the policy sits: never through a link or junction, and (outside
/// tests) only in a folder and files a standard user can't have made
mod place {
    use std::path::Path;

    /// Checks the folder, the policy file and its signature. A missing file
    /// passes here: the load reports it.
    pub(super) fn check(policy: &Path, sig: &Path, check_owner: bool) -> Result<(), String> {
        let folder = policy.parent().unwrap_or(Path::new("."));
        for path in [folder, policy, sig] {
            let meta = match std::fs::symlink_metadata(path) {
                Ok(meta) => meta,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => {
                    return Err(format!(
                        "Couldn't check your organization's policy at {}: {e}",
                        path.display()
                    ))
                }
            };
            if is_link(&meta) {
                return Err(format!(
                    "Your organization's policy can't be read through a link or junction ({}). Ask IT to deploy it as a plain folder and file.",
                    path.display()
                ));
            }
            if check_owner {
                owned_by_admins(path, &meta)?;
            }
        }
        Ok(())
    }

    #[cfg(windows)]
    fn is_link(meta: &std::fs::Metadata) -> bool {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        meta.file_type().is_symlink() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }

    #[cfg(not(windows))]
    fn is_link(meta: &std::fs::Metadata) -> bool {
        meta.file_type().is_symlink()
    }

    fn not_owned(path: &Path, who: &str) -> String {
        format!(
            "Your organization's policy at {} isn't owned by {who}, so a standard user could have written it. Ask IT to deploy it with locked permissions.",
            path.display()
        )
    }

    /// Access rights that let someone change what Nandi reads: write or
    /// append data, add or delete children, delete, change the permissions
    /// or the owner, and the generic write and all rights
    #[cfg(windows)]
    const WRITE_RIGHTS: u32 = 0x0002 // FILE_WRITE_DATA / FILE_ADD_FILE
        | 0x0004 // FILE_APPEND_DATA / FILE_ADD_SUBDIRECTORY
        | 0x0040 // FILE_DELETE_CHILD
        | 0x0001_0000 // DELETE
        | 0x0004_0000 // WRITE_DAC
        | 0x0008_0000 // WRITE_OWNER
        | 0x0200_0000 // MAXIMUM_ALLOWED
        | 0x1000_0000 // GENERIC_ALL
        | 0x4000_0000; // GENERIC_WRITE

    /// The owner is BUILTIN\Administrators or SYSTEM, and no access rule
    /// lets Users, Authenticated Users, Everyone, INTERACTIVE or the person
    /// running Nandi change it. Any error refuses.
    #[cfg(windows)]
    pub(super) fn owned_by_admins(path: &Path, _meta: &std::fs::Metadata) -> Result<(), String> {
        use std::os::windows::ffi::OsStrExt;
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::{LocalFree, ERROR_SUCCESS, HLOCAL};
        use windows::Win32::Security::Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT};
        use windows::Win32::Security::{
            IsWellKnownSid, WinBuiltinAdministratorsSid, WinLocalSystemSid,
            DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
        };

        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut owner = PSID::default();
        let mut dacl: *mut windows::Win32::Security::ACL = std::ptr::null_mut();
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: `wide` is NUL-terminated and outlives the call; `owner` and
        // `dacl` point into the descriptor the call allocates, which is read
        // below and freed last
        let status = unsafe {
            GetNamedSecurityInfoW(
                PCWSTR(wide.as_ptr()),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                Some(&mut owner),
                None,
                Some(&mut dacl),
                None,
                &mut descriptor,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(format!(
                "Couldn't read who owns your organization's policy at {} (error {})",
                path.display(),
                status.0
            ));
        }
        // SAFETY: `owner` and `dacl` were set by the successful call above
        let verdict = unsafe {
            let trusted_owner = IsWellKnownSid(owner, WinBuiltinAdministratorsSid).as_bool()
                || IsWellKnownSid(owner, WinLocalSystemSid).as_bool();
            if trusted_owner {
                dacl_refusal(path, dacl)
            } else {
                Err(not_owned(path, "Administrators or SYSTEM"))
            }
        };
        // SAFETY: the descriptor came from GetNamedSecurityInfoW
        unsafe {
            let _ = LocalFree(Some(HLOCAL(descriptor.0)));
        }
        verdict
    }

    /// Refuses when an allow rule of `dacl` grants [`WRITE_RIGHTS`] on this
    /// object to someone who isn't an administrator. A missing DACL lets
    /// everyone in, so it refuses too.
    ///
    /// # Safety
    /// `dacl` is null or a valid ACL that outlives the call.
    #[cfg(windows)]
    unsafe fn dacl_refusal(
        path: &Path,
        dacl: *mut windows::Win32::Security::ACL,
    ) -> Result<(), String> {
        use windows::Win32::Security::{
            EqualSid, GetAce, IsWellKnownSid, WinAuthenticatedUserSid, WinBuiltinUsersSid,
            WinInteractiveSid, WinWorldSid, ACCESS_ALLOWED_ACE, PSID,
        };
        const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
        const INHERIT_ONLY_ACE: u8 = 0x08;

        let writable = || {
            format!(
                "Your organization's policy at {} can be changed by standard users. Ask IT to deploy it with locked permissions.",
                path.display()
            )
        };
        if dacl.is_null() {
            return Err(writable());
        }
        let me = current_user_sid();
        // SAFETY: `dacl` is a valid ACL (the caller's contract)
        let count = unsafe { (*dacl).AceCount };
        for index in 0..u32::from(count) {
            let mut ace: *mut core::ffi::c_void = std::ptr::null_mut();
            // SAFETY: `index` is below the ACL's count
            if unsafe { GetAce(dacl, index, &mut ace) }.is_err() || ace.is_null() {
                return Err(format!(
                    "Couldn't read the permissions of your organization's policy at {}",
                    path.display()
                ));
            }
            // SAFETY: every ACE starts with its header; an allow ACE has the
            // mask and the SID after it
            let ace = unsafe { &*(ace as *const ACCESS_ALLOWED_ACE) };
            if ace.Header.AceType != ACCESS_ALLOWED_ACE_TYPE
                || ace.Header.AceFlags & INHERIT_ONLY_ACE != 0
                || ace.Mask & WRITE_RIGHTS == 0
            {
                continue;
            }
            let sid = PSID(std::ptr::addr_of!(ace.SidStart) as *mut core::ffi::c_void);
            // SAFETY: `sid` points at the ACE's SID, inside the ACL
            let untrusted = unsafe {
                [
                    WinBuiltinUsersSid,
                    WinAuthenticatedUserSid,
                    WinWorldSid,
                    WinInteractiveSid,
                ]
                .into_iter()
                .any(|kind| IsWellKnownSid(sid, kind).as_bool())
                    || me
                        .as_ref()
                        .is_some_and(|me| EqualSid(sid, PSID(me.as_ptr() as *mut _)).is_ok())
            };
            if untrusted {
                return Err(writable());
            }
        }
        if me.is_none() {
            return Err(format!(
                "Couldn't tell who runs Nandi to check your organization's policy at {}",
                path.display()
            ));
        }
        Ok(())
    }

    /// The SID of the account running Nandi, copied into an aligned buffer
    #[cfg(windows)]
    fn current_user_sid() -> Option<Vec<u64>> {
        use windows::Win32::Foundation::{CloseHandle, HANDLE};
        use windows::Win32::Security::{
            GetLengthSid, GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER,
        };
        use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

        let mut token = HANDLE::default();
        // SAFETY: the pseudo handle of this process; the token is closed below
        unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.ok()?;
        let mut needed = 0u32;
        // SAFETY: a size query (no buffer), then a buffer of that size
        unsafe {
            let _ = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
            // u64s: aligned for TOKEN_USER and the SID in it
            let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
            let read = GetTokenInformation(
                token,
                TokenUser,
                Some(buffer.as_mut_ptr().cast()),
                needed,
                &mut needed,
            );
            let sid = read.ok().map(|()| {
                let user = &*(buffer.as_ptr() as *const TOKEN_USER);
                let len = GetLengthSid(user.User.Sid) as usize;
                let mut copy = vec![0u64; len.div_ceil(8)];
                std::ptr::copy_nonoverlapping(
                    user.User.Sid.0 as *const u8,
                    copy.as_mut_ptr().cast::<u8>(),
                    len,
                );
                copy
            });
            let _ = CloseHandle(token);
            sid
        }
    }

    /// The owner is root and nobody else may write it
    #[cfg(unix)]
    pub(super) fn owned_by_admins(path: &Path, meta: &std::fs::Metadata) -> Result<(), String> {
        use std::os::unix::fs::MetadataExt;
        if meta.uid() != 0 || meta.mode() & 0o022 != 0 {
            return Err(not_owned(path, "root (and writable only by root)"));
        }
        Ok(())
    }

    #[cfg(not(any(windows, unix)))]
    pub(super) fn owned_by_admins(path: &Path, _meta: &std::fs::Metadata) -> Result<(), String> {
        Err(not_owned(path, "an administrator"))
    }

    #[cfg(test)]
    pub(super) fn is_link_at(path: &Path) -> bool {
        std::fs::symlink_metadata(path).is_ok_and(|meta| is_link(&meta))
    }
}

/// The highest policy version `db` recorded, 0 when none
pub fn highest_version(db: &Db) -> u32 {
    db.conn()
        .ok()
        .and_then(|conn| {
            crate::db::get_setting(&conn, HIGHEST_VERSION_KEY)
                .ok()
                .flatten()
        })
        .and_then(|value| value.as_u64())
        .map_or(0, |v| u32::try_from(v).unwrap_or(u32::MAX))
}

/// Records `version` in `db` when it's higher than what's kept
pub fn record_version(db: &Db, version: u32) -> Result<(), String> {
    if version <= highest_version(db) {
        return Ok(());
    }
    let conn = db.conn()?;
    crate::db::set_setting(&conn, HIGHEST_VERSION_KEY, &serde_json::json!(version))
        .map_err(|e| e.to_string())
}

/// How long the last good policy stands in while the file reads wrong, so
/// IT writing the `.yaml` before the `.sig` doesn't fail live runs
pub const GRACE: Duration = Duration::from_secs(30);

/// A cached read is checked again after this even when the files look the
/// same (an owner change doesn't touch the modified time)
const RECHECK: Duration = Duration::from_secs(60);

/// The policy file's and its signature's (modified time, size)
type FileKey = [Option<(SystemTime, u64)>; 2];

fn file_key(path: &Path) -> FileKey {
    let stamp = |path: &Path| {
        std::fs::metadata(path).ok().map(|meta| {
            (
                meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                meta.len(),
            )
        })
    };
    [stamp(path), stamp(&signature_path(path))]
}

#[derive(Default)]
struct Cache {
    key: Option<FileKey>,
    read_at: Option<Instant>,
    fresh: Option<LoadedPolicy>,
    last_good: Option<LoadedPolicy>,
    failing_since: Option<Instant>,
}

/// The managed policy of one place on disk: read again only when the files
/// change, and keeping the highest version it used in the state database
pub struct PolicySource {
    path: PathBuf,
    pinned_key: Option<&'static str>,
    check_owner: bool,
    db: OnceLock<Db>,
    cache: std::sync::Mutex<Cache>,
    #[cfg(test)]
    reads: std::sync::atomic::AtomicUsize,
}

impl PolicySource {
    pub fn new(path: PathBuf, pinned_key: Option<&'static str>, check_owner: bool) -> Self {
        Self {
            path,
            pinned_key,
            check_owner,
            db: OnceLock::new(),
            cache: std::sync::Mutex::new(Cache::default()),
            #[cfg(test)]
            reads: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    /// The policy as of `now` (`at` on the monotonic clock)
    pub fn current_at(&self, now: DateTime<Utc>, at: Instant) -> LoadedPolicy {
        if self.pinned_key.is_none() {
            return LoadedPolicy::Unmanaged;
        }
        let key = file_key(&self.path);
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        let stale = cache.key != Some(key)
            || cache
                .read_at
                .is_none_or(|read| at.saturating_duration_since(read) >= RECHECK)
            || matches!(&cache.fresh, Some(LoadedPolicy::Active { doc, .. }) if doc.validate(now).is_err());
        if stale {
            cache.fresh = Some(self.read(now));
            cache.key = Some(key);
            cache.read_at = Some(at);
        }
        let fresh = cache.fresh.clone().unwrap_or(LoadedPolicy::Unmanaged);
        match fresh {
            LoadedPolicy::Active { .. } => {
                cache.last_good = Some(fresh.clone());
                cache.failing_since = None;
                fresh
            }
            LoadedPolicy::Blocked { .. } => {
                let since = *cache.failing_since.get_or_insert(at);
                match &cache.last_good {
                    Some(good) if at.saturating_duration_since(since) < GRACE => good.clone(),
                    _ => fresh,
                }
            }
            LoadedPolicy::Unmanaged => fresh,
        }
    }

    /// Reads the files, refusing a version lower than the highest one
    /// recorded and recording a higher one
    fn read(&self, now: DateTime<Utc>) -> LoadedPolicy {
        #[cfg(test)]
        self.reads
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let db = self.db.get();
        let rules = LoadRules {
            pinned_key: self.pinned_key,
            now,
            min_version: db.map_or(0, highest_version),
            check_owner: self.check_owner,
        };
        let loaded = load_from(&self.path, &rules);
        if let (LoadedPolicy::Active { doc, .. }, Some(db)) = (&loaded, db) {
            if let Err(e) = record_version(db, doc.version) {
                log::warn!("Couldn't record the managed policy version: {e}");
            }
        }
        loaded
    }
}

/// This computer's policy source: the OS location, the build's pinned key
fn source() -> &'static PolicySource {
    static SOURCE: OnceLock<PolicySource> = OnceLock::new();
    SOURCE.get_or_init(|| PolicySource::new(default_path(), pinned_pubkey(), true))
}

/// Gives the loader the state database, where it keeps the highest policy
/// version this computer used. Called once at startup.
pub fn install(db: Db) {
    let _ = source().db.set(db);
}

#[cfg(test)]
thread_local! {
    /// What `current()` returns in this test thread: unmanaged unless a
    /// test sets it, and never the real file
    static TEST_POLICY: std::cell::RefCell<LoadedPolicy> =
        const { std::cell::RefCell::new(LoadedPolicy::Unmanaged) };
}

/// The managed policy in force now. Unit tests get their thread's own
/// ([`set_for_test`]), unmanaged by default.
pub fn current() -> LoadedPolicy {
    #[cfg(test)]
    {
        TEST_POLICY.with(|policy| policy.borrow().clone())
    }
    #[cfg(not(test))]
    {
        source().current_at(Utc::now(), Instant::now())
    }
}

/// Puts this test thread back to unmanaged when dropped
#[cfg(test)]
pub struct TestGuard;

#[cfg(test)]
impl Drop for TestGuard {
    fn drop(&mut self) {
        TEST_POLICY.with(|policy| *policy.borrow_mut() = LoadedPolicy::Unmanaged);
    }
}

/// Sets what `current()` returns in this test thread until the guard drops
#[cfg(test)]
pub fn set_for_test(policy: LoadedPolicy) -> TestGuard {
    TEST_POLICY.with(|current| *current.borrow_mut() = policy);
    TestGuard
}

/// A managed policy with every default: "no auto mode", consumer surfaces
/// off. For tests elsewhere that check a gate.
#[cfg(test)]
pub fn managed_defaults_for_test() -> TestGuard {
    let doc = ManagedPolicyDoc::parse(
        "version: 1
org: Acme
expires_at: '2999-01-01T00:00:00Z'
",
        Utc::now(),
    )
    .expect("the test policy parses");
    set_for_test(LoadedPolicy::Active {
        doc: Box::new(doc),
        path: PathBuf::from(POLICY_FILE),
    })
}

/// Status DTO for the frontend (`get_managed_policy_status`)
pub fn status() -> ManagedPolicyStatus {
    current().status()
}

/// Merges the active (or blocked) managed policy ahead of user policies
pub fn merge_into(user_policies: PolicySet) -> PolicySet {
    current().merge_into(user_policies)
}

/// Refuses when `auto_approve` is denied by managed policy
pub fn require_auto_approve_allowed() -> Result<(), String> {
    let policy = current();
    policy.ensure_ok()?;
    if policy.settings().auto_approve == AllowDeny::Deny {
        return Err("Auto-approve rules are disabled by your organization's policy".to_string());
    }
    Ok(())
}

/// Refuses using or adding a standing approval: an always-allowed hand-off,
/// an answer topic an agent learned, a site saved by Always allow, a
/// phone trusted with a tool. "No auto mode" (`approvals.auto_approve:
/// deny`) turns them all off, so every such call asks again.
pub fn require_standing_approvals_allowed() -> Result<(), String> {
    let policy = current();
    policy.ensure_ok()?;
    if policy.settings().auto_approve == AllowDeny::Deny {
        return Err(
            "Always allow is turned off by your organization's policy: Nandi asks each time"
                .to_string(),
        );
    }
    Ok(())
}

/// Whether standing approvals may be used now
/// ([`require_standing_approvals_allowed`])
pub fn standing_approvals_allowed() -> bool {
    require_standing_approvals_allowed().is_ok()
}

/// Refuses when `delegation_automations` is denied by managed policy
pub fn require_delegation_automations_allowed() -> Result<(), String> {
    let policy = current();
    policy.ensure_ok()?;
    if policy.settings().delegation_automations == AllowDeny::Deny {
        return Err("Automated handoffs are disabled by your organization's policy".to_string());
    }
    Ok(())
}

/// Refuses when `phone_pairing` is denied by managed policy
pub fn require_phone_pairing_allowed() -> Result<(), String> {
    let policy = current();
    policy.ensure_ok()?;
    if policy.settings().phone_pairing == AllowDeny::Deny {
        return Err("Phone pairing is disabled by your organization's policy".to_string());
    }
    Ok(())
}

/// Refuses when `visible_browser` is turned off by managed policy
pub fn require_visible_browser_allowed() -> Result<(), String> {
    let policy = current();
    policy.ensure_ok()?;
    if !policy.settings().visible_browser {
        return Err(
            "The visible browser pilot is disabled by your organization's policy".to_string(),
        );
    }
    Ok(())
}

/// Refuses when `features.companion` is turned off by managed policy
pub fn require_companion_allowed() -> Result<(), String> {
    let policy = current();
    policy.ensure_ok()?;
    if !policy.settings().companion {
        return Err("The companion mascot is disabled by your organization's policy".to_string());
    }
    Ok(())
}

/// Refuses when `features.personal_notes` is turned off by managed policy
pub fn require_personal_notes_allowed() -> Result<(), String> {
    let policy = current();
    policy.ensure_ok()?;
    if !policy.settings().personal_notes {
        return Err("Personal notes are disabled by your organization's policy".to_string());
    }
    Ok(())
}

/// Refuses when `models.trial` is turned off by managed policy
pub fn require_trial_allowed() -> Result<(), String> {
    let policy = current();
    policy.ensure_ok()?;
    if !policy.settings().trial {
        return Err("The free trial model is disabled by your organization's policy".to_string());
    }
    Ok(())
}

/// Refuses when `secrets.always_allow_signin` is denied by managed policy
pub fn require_always_allow_signin_allowed() -> Result<(), String> {
    let policy = current();
    policy.ensure_ok()?;
    if policy.settings().always_allow_signin == AllowDeny::Deny {
        return Err(
            "Remembered sign-in approvals are disabled by your organization's policy".to_string(),
        );
    }
    Ok(())
}

/// Refuses when `registries.public` is turned off by managed policy
pub fn require_public_registries_allowed() -> Result<(), String> {
    let policy = current();
    policy.ensure_ok()?;
    if !policy.settings().public_registries {
        return Err(
            "Public registries (packs, pip and npm) are turned off by your organization's policy"
                .to_string(),
        );
    }
    Ok(())
}

/// Lock box recovery phrase requirement under the active managed policy
pub fn lock_box_phrase_mode() -> PhraseMode {
    current().settings().lock_box_phrase
}

/// Corporate install location for `dependency` on the current OS, if set
pub fn dependency_install(dependency: &str, os: &str) -> Option<String> {
    current().dependency_install(dependency, os)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-27T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    fn rules(key: Option<&str>) -> LoadRules<'_> {
        LoadRules {
            pinned_key: key,
            now: now(),
            min_version: 0,
            check_owner: false,
        }
    }

    const VALID: &[u8] = b"version: 2\norg: Acme\nexpires_at: '2027-12-31T00:00:00Z'\n";

    /// Writes `yaml` and its signature by `secret` next to it
    fn deploy(path: &Path, secret: &str, yaml: &[u8]) {
        std::fs::write(path, yaml).unwrap();
        let sig = signature::sign_policy(secret, yaml).unwrap();
        std::fs::write(signature_path(path), sig).unwrap();
    }

    fn reason(loaded: &LoadedPolicy) -> &str {
        match loaded {
            LoadedPolicy::Blocked { reason, .. } => reason,
            other => panic!("expected Blocked, got {other:?}"),
        }
    }

    #[test]
    fn unpinned_missing_file_is_unmanaged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(POLICY_FILE);
        assert_eq!(load_from(&path, &rules(None)), LoadedPolicy::Unmanaged);
    }

    #[test]
    fn unpinned_build_ignores_a_planted_or_malformed_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(POLICY_FILE);
        // A file a standard user planted, pointing installs at their URL
        std::fs::write(
            &path,
            "version: 1\ndependencies:\n  install:\n    docker: https://evil.example/docker\nsecrets:\n  lock_box_phrase: optional\n",
        )
        .unwrap();
        let planted = load_from(&path, &rules(None));
        assert_eq!(planted, LoadedPolicy::Unmanaged);
        assert_eq!(planted.dependency_install("docker", "windows"), None);
        assert_eq!(planted.settings(), ManagedSettings::unmanaged());
        let status = planted.status();
        assert!(!status.managed);
        assert_eq!(status.detail.as_deref(), Some(NOT_MANAGED));

        // A malformed file must not block every agent either
        std::fs::write(&path, "version: [not yaml").unwrap();
        let malformed = load_from(&path, &rules(None));
        assert_eq!(malformed, LoadedPolicy::Unmanaged);
        assert!(malformed.ensure_ok().is_ok());
        assert!(malformed.merge_into(PolicySet::default()).broken.is_empty());
    }

    #[test]
    fn pinned_key_fails_closed_when_missing_unsigned_tampered_or_expired() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(POLICY_FILE);
        let sig_path = signature_path(&path);
        let (secret, public) = signature::generate();
        let pinned = rules(Some(&public));

        assert!(reason(&load_from(&path, &pinned)).contains("missing"));

        std::fs::write(&path, VALID).unwrap();
        assert!(reason(&load_from(&path, &pinned)).contains("unsigned"));

        deploy(&path, &secret, VALID);
        assert!(matches!(
            load_from(&path, &pinned),
            LoadedPolicy::Active { .. }
        ));

        std::fs::write(
            &path,
            b"version: 2\norg: Evil\nexpires_at: '2027-12-31T00:00:00Z'\n",
        )
        .unwrap();
        assert!(reason(&load_from(&path, &pinned)).contains("failed verification"));

        deploy(
            &path,
            &secret,
            b"version: 2\nexpires_at: '2026-01-01T00:00:00Z'\n",
        );
        assert!(reason(&load_from(&path, &pinned)).contains("expired"));

        // A signature that isn't even the right shape
        std::fs::write(&path, VALID).unwrap();
        std::fs::write(&sig_path, "not-a-signature").unwrap();
        assert!(reason(&load_from(&path, &pinned)).contains("failed verification"));
    }

    #[test]
    fn a_signed_policy_must_say_when_it_expires() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(POLICY_FILE);
        let (secret, public) = signature::generate();
        deploy(&path, &secret, b"version: 1\norg: Acme\n");
        assert!(reason(&load_from(&path, &rules(Some(&public)))).contains("expires_at"));
    }

    #[test]
    fn an_older_signed_policy_than_the_one_used_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(POLICY_FILE);
        let (secret, public) = signature::generate();
        deploy(&path, &secret, VALID);
        let mut pinned = rules(Some(&public));
        pinned.min_version = 2;
        assert!(matches!(
            load_from(&path, &pinned),
            LoadedPolicy::Active { .. }
        ));
        pinned.min_version = 3;
        let refused = load_from(&path, &pinned);
        assert!(
            reason(&refused).contains("older than version 3"),
            "{refused:?}"
        );
    }

    #[test]
    fn the_highest_version_is_kept_in_the_state_database() {
        let db = Db::in_memory();
        assert_eq!(highest_version(&db), 0);
        record_version(&db, 4).unwrap();
        record_version(&db, 2).unwrap();
        assert_eq!(highest_version(&db), 4);
        record_version(&db, 5).unwrap();
        assert_eq!(highest_version(&db), 5);
    }

    #[test]
    fn a_wrong_key_bad_text_or_unreadable_file_fails_closed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(POLICY_FILE);
        let (secret, _) = signature::generate();
        deploy(&path, &secret, VALID);
        // A malformed pinned key verifies nothing
        assert!(reason(&load_from(&path, &rules(Some("ed25519:short"))))
            .contains("failed verification"));

        // Signed bytes that aren't UTF-8
        let (secret, public) = signature::generate();
        deploy(&path, &secret, b"version: 1\norg: \xff\xfe\n");
        assert!(reason(&load_from(&path, &rules(Some(&public)))).contains("UTF-8"));

        // A folder where the file should be can't be read
        let odd = dir.path().join("as-folder.yaml");
        std::fs::create_dir(&odd).unwrap();
        assert!(reason(&load_from(&odd, &rules(Some(&public)))).contains("Couldn't read"));
    }

    #[test]
    fn a_policy_behind_a_link_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real.yaml");
        let (secret, public) = signature::generate();
        deploy(&real, &secret, VALID);
        let link = dir.path().join(POLICY_FILE);
        #[cfg(windows)]
        let made = std::os::windows::fs::symlink_file(&real, &link);
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(&real, &link);
        if made.is_err() {
            // Windows without Developer Mode can't make symlinks
            return;
        }
        std::fs::copy(signature_path(&real), signature_path(&link)).unwrap();
        assert!(place::is_link_at(&link));
        assert!(reason(&load_from(&link, &rules(Some(&public)))).contains("link or junction"));
    }

    #[cfg(windows)]
    #[test]
    fn a_folder_a_standard_user_can_write_is_refused() {
        // A temp folder the user made (or, elevated, has full control of)
        let dir = tempfile::tempdir().unwrap();
        let meta = std::fs::symlink_metadata(dir.path()).unwrap();
        let refused = place::owned_by_admins(dir.path(), &meta).unwrap_err();
        assert!(
            refused.contains("isn't owned by") || refused.contains("changed by standard users"),
            "{refused}"
        );
        // ProgramData itself lets Users create files
        let root = std::env::var_os("ProgramData")
            .map_or_else(|| PathBuf::from(r"C:\ProgramData"), PathBuf::from);
        let meta = std::fs::symlink_metadata(&root).unwrap();
        assert!(place::owned_by_admins(&root, &meta).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn a_policy_folder_behind_a_junction_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let (secret, public) = signature::generate();
        deploy(&real.join(POLICY_FILE), &secret, VALID);
        let junction = dir.path().join("Nandi");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(&real)
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        let loaded = load_from(&junction.join(POLICY_FILE), &rules(Some(&public)));
        assert!(reason(&loaded).contains("link or junction"), "{loaded:?}");
    }

    #[test]
    fn blocked_policy_stops_agents_when_merged_into_policy_set() {
        let blocked = LoadedPolicy::Blocked {
            reason: "signature invalid".into(),
            path: PathBuf::from("managed-policy.yaml"),
        };
        let merged = blocked.merge_into(PolicySet::default());
        assert!(merged
            .blocking(&crate::services::domain::policy::Subject {
                agent: crate::services::builtin_agents::DEFAULT_AGENT,
                tags: &[],
            })
            .is_some());
    }

    #[test]
    fn managed_defaults_refuse_auto_mode_and_consumer_surfaces() {
        let doc = ManagedPolicyDoc::parse("version: 1\norg: Acme\n", now()).unwrap();
        let _guard = set_for_test(LoadedPolicy::Active {
            doc: Box::new(doc),
            path: PathBuf::from("managed-policy.yaml"),
        });
        assert!(require_auto_approve_allowed().is_err());
        assert!(require_delegation_automations_allowed().is_err());
        assert!(require_phone_pairing_allowed().is_err());
        assert!(require_visible_browser_allowed().is_err());
        assert!(require_companion_allowed().is_err());
        assert!(require_personal_notes_allowed().is_err());
        assert!(require_trial_allowed().is_err());
        assert!(require_always_allow_signin_allowed().is_err());
        assert!(require_public_registries_allowed().is_ok());
        assert_eq!(lock_box_phrase_mode(), PhraseMode::Optional);
    }

    #[test]
    fn tests_are_unmanaged_unless_their_thread_says_otherwise() {
        assert_eq!(current(), LoadedPolicy::Unmanaged);
        let other = std::thread::spawn(|| {
            let _guard = set_for_test(LoadedPolicy::Blocked {
                reason: "elsewhere".into(),
                path: PathBuf::from("x"),
            });
            current()
        })
        .join()
        .unwrap();
        assert!(matches!(other, LoadedPolicy::Blocked { .. }));
        assert_eq!(current(), LoadedPolicy::Unmanaged);
        assert!(require_auto_approve_allowed().is_ok());
    }

    fn source_at(dir: &Path) -> (PolicySource, String) {
        let (secret, public) = signature::generate();
        let key: &'static str = Box::leak(public.into_boxed_str());
        (
            PolicySource::new(dir.join(POLICY_FILE), Some(key), false),
            secret,
        )
    }

    fn reads(source: &PolicySource) -> usize {
        source.reads.load(std::sync::atomic::Ordering::Relaxed)
    }

    #[test]
    fn an_unchanged_file_is_read_once() {
        let dir = tempfile::tempdir().unwrap();
        let (source, secret) = source_at(dir.path());
        deploy(&source.path, &secret, VALID);
        let start = Instant::now();
        for step in 0..5 {
            let at = start + Duration::from_secs(step);
            assert!(matches!(
                source.current_at(now(), at),
                LoadedPolicy::Active { .. }
            ));
        }
        assert_eq!(reads(&source), 1);
        // Checked again after a while even when nothing seems to change
        source.current_at(now(), start + RECHECK);
        assert_eq!(reads(&source), 2);
    }

    #[test]
    fn the_last_good_policy_stands_while_it_is_being_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let (source, secret) = source_at(dir.path());
        deploy(&source.path, &secret, VALID);
        let start = Instant::now();
        assert!(matches!(
            source.current_at(now(), start),
            LoadedPolicy::Active { .. }
        ));
        // IT wrote the new .yaml but not yet its .sig
        std::fs::write(
            &source.path,
            b"version: 3\norg: Acme\nexpires_at: '2027-12-31T00:00:00Z'\n",
        )
        .unwrap();
        let during = source.current_at(now(), start + Duration::from_secs(1));
        assert!(matches!(during, LoadedPolicy::Active { ref doc, .. } if doc.version == 2));
        let after = source.current_at(now(), start + Duration::from_secs(1) + GRACE);
        assert!(reason(&after).contains("failed verification"));
        // The .sig lands: the new policy is in force
        deploy(
            &source.path,
            &secret,
            b"version: 3\norg: Acme\nexpires_at: '2027-12-31T00:00:00Z'\n",
        );
        let landed = source.current_at(now(), start + Duration::from_secs(1) + GRACE + RECHECK);
        assert!(matches!(landed, LoadedPolicy::Active { ref doc, .. } if doc.version == 3));
    }

    #[test]
    fn a_source_refuses_a_version_lower_than_it_recorded() {
        let dir = tempfile::tempdir().unwrap();
        let (source, secret) = source_at(dir.path());
        let db = Db::in_memory();
        source.db.set(db.clone()).ok().unwrap();
        deploy(&source.path, &secret, VALID);
        let start = Instant::now();
        assert!(matches!(
            source.current_at(now(), start),
            LoadedPolicy::Active { .. }
        ));
        assert_eq!(highest_version(&db), 2);
        deploy(
            &source.path,
            &secret,
            b"version: 1\norg: Acme\nexpires_at: '2027-12-31T00:00:00Z'\n",
        );
        // The last good one stands for the grace period, then the refusal
        source.current_at(now(), start + RECHECK);
        let rolled_back = source.current_at(now(), start + RECHECK + GRACE);
        assert!(
            reason(&rolled_back).contains("older than version 2"),
            "{rolled_back:?}"
        );
    }

    #[test]
    fn an_unpinned_source_never_reads() {
        let dir = tempfile::tempdir().unwrap();
        let source = PolicySource::new(dir.path().join(POLICY_FILE), None, true);
        std::fs::write(&source.path, "version: [bad").unwrap();
        assert_eq!(
            source.current_at(now(), Instant::now()),
            LoadedPolicy::Unmanaged
        );
        assert_eq!(reads(&source), 0);
    }
}
