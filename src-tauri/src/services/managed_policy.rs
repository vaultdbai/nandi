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

use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::{LazyLock, RwLock};

use chrono::{DateTime, Utc};
use serde::Serialize;
use specta::Type;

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
        PathBuf::from("/etc/nandi").join(POLICY_FILE)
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
                lock_box_phrase: PhraseMode::Optional,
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

/// Loads and validates `policy_path` against `pinned_key` and `now`. With
/// no pinned key the file is never read.
pub fn load_from(policy_path: &Path, pinned_key: Option<&str>, now: DateTime<Utc>) -> LoadedPolicy {
    let Some(pubkey) = pinned_key else {
        return LoadedPolicy::Unmanaged;
    };
    let bytes = match std::fs::read(policy_path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return LoadedPolicy::Blocked {
                path: policy_path.to_path_buf(),
                reason: format!(
                    "Your organization's policy file is missing ({}). Ask IT to deploy {POLICY_FILE} and {SIG_FILE}.",
                    policy_path.display()
                ),
            };
        }
        Err(e) => {
            return LoadedPolicy::Blocked {
                path: policy_path.to_path_buf(),
                reason: format!(
                    "Couldn't read your organization's policy file ({}): {e}",
                    policy_path.display()
                ),
            };
        }
    };

    let sig_path = signature_path(policy_path);
    let Ok(sig) = std::fs::read_to_string(&sig_path) else {
        return LoadedPolicy::Blocked {
            path: policy_path.to_path_buf(),
            reason: format!(
                "Your organization's policy file is unsigned: missing {}",
                sig_path.display()
            ),
        };
    };
    if !signature::verify_policy(pubkey, sig.trim(), &bytes) {
        return LoadedPolicy::Blocked {
            path: policy_path.to_path_buf(),
            reason: format!(
                "Your organization's policy signature failed verification ({}). It may have been modified.",
                policy_path.display()
            ),
        };
    }

    let yaml = match std::str::from_utf8(&bytes) {
        Ok(text) => text,
        Err(_) => {
            return LoadedPolicy::Blocked {
                path: policy_path.to_path_buf(),
                reason: format!(
                    "Your organization's policy file ({}) isn't valid UTF-8",
                    policy_path.display()
                ),
            };
        }
    };
    let doc = match ManagedPolicyDoc::parse(yaml, now) {
        Ok(doc) => doc,
        Err(e) => {
            return LoadedPolicy::Blocked {
                path: policy_path.to_path_buf(),
                reason: e.to_string(),
            };
        }
    };
    LoadedPolicy::Active {
        doc: Box::new(doc),
        path: policy_path.to_path_buf(),
    }
}

#[cfg(test)]
static OVERRIDE: LazyLock<RwLock<Option<LoadedPolicy>>> = LazyLock::new(|| RwLock::new(None));

/// Reads the current managed policy from the OS-protected location (or the
/// test override inside unit tests). Read fresh so IT updates take effect
/// immediately without restarting Nandi.
pub fn current() -> LoadedPolicy {
    #[cfg(test)]
    if let Some(policy) = OVERRIDE.read().unwrap_or_else(|e| e.into_inner()).clone() {
        return policy;
    }
    load_from(&default_path(), pinned_pubkey(), Utc::now())
}

/// Replaces `current()` for the duration of a test (restored on drop)
#[cfg(test)]
pub struct TestGuard;

#[cfg(test)]
impl Drop for TestGuard {
    fn drop(&mut self) {
        *OVERRIDE.write().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

#[cfg(test)]
pub fn set_for_test(policy: LoadedPolicy) -> TestGuard {
    *OVERRIDE.write().unwrap_or_else(|e| e.into_inner()) = Some(policy);
    TestGuard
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
            "Public pack registries are disabled by your organization's policy".to_string(),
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

    #[test]
    fn unpinned_missing_file_is_unmanaged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(POLICY_FILE);
        assert_eq!(load_from(&path, None, now()), LoadedPolicy::Unmanaged);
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
        let planted = load_from(&path, None, now());
        assert_eq!(planted, LoadedPolicy::Unmanaged);
        assert_eq!(planted.dependency_install("docker", "windows"), None);
        assert_eq!(planted.settings(), ManagedSettings::unmanaged());
        let status = planted.status();
        assert!(!status.managed);
        assert_eq!(status.detail.as_deref(), Some(NOT_MANAGED));

        // A malformed file must not block every agent either
        std::fs::write(&path, "version: [not yaml").unwrap();
        let malformed = load_from(&path, None, now());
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

        // Missing file
        assert!(matches!(
            load_from(&path, Some(&public), now()),
            LoadedPolicy::Blocked { .. }
        ));

        // Unsigned file
        let yaml = b"version: 1\norg: Acme\n";
        std::fs::write(&path, yaml).unwrap();
        assert!(matches!(
            load_from(&path, Some(&public), now()),
            LoadedPolicy::Blocked { .. }
        ));

        // Signed valid file
        let sig = signature::sign_policy(&secret, yaml).unwrap();
        std::fs::write(&sig_path, &sig).unwrap();
        assert!(matches!(
            load_from(&path, Some(&public), now()),
            LoadedPolicy::Active { .. }
        ));

        // Tampered file fails verification
        std::fs::write(&path, b"version: 1\norg: Evil\n").unwrap();
        let tampered = load_from(&path, Some(&public), now());
        assert!(
            matches!(tampered, LoadedPolicy::Blocked { .. }),
            "{tampered:?}"
        );

        // Expired signed file fails closed
        let expired = b"version: 1\nexpires_at: '2026-01-01T00:00:00Z'\n";
        let expired_sig = signature::sign_policy(&secret, expired).unwrap();
        std::fs::write(&path, expired).unwrap();
        std::fs::write(&sig_path, expired_sig).unwrap();
        let result = load_from(&path, Some(&public), now());
        assert!(matches!(result, LoadedPolicy::Blocked { .. }), "{result:?}");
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
                agent: "nandi",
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
}
