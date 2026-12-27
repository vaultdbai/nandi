//! Enterprise managed policy file (`managed-policy.yaml`): pure types,
//! validation, defaults, and conversion to a [`Policy`] that merges ahead of
//! user `.nandi/policies/*.md` files.
//!
//! No I/O here. `services::managed_policy` reads the OS-protected file and
//! verifies its detached Ed25519 signature (`managed-policy.yaml.sig`).

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::policy::{Policy, Rules};
use super::{DomainError, DomainResult};

/// The policy ID used when merging the organization's rules into `PolicySet`
pub const MANAGED_POLICY_ID: &str = "managed-org-policy";

/// Whether a managed setting lets the user use a feature or blocks it
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum AllowDeny {
    Allow,
    Deny,
}

/// Whether the Lock box requires a 24-word recovery phrase during setup
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum PhraseMode {
    Required,
    Optional,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManagedFeatures {
    pub companion: Option<bool>,
    pub personal_notes: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManagedPilots {
    pub visible_browser: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManagedApprovals {
    pub phone_pairing: Option<AllowDeny>,
    /// Blocks `intake.autoApprove` rules (and refuses `set_auto_approve_rules`)
    pub auto_approve: Option<AllowDeny>,
    /// Blocks `delegation.automations` (automatic handoff rules)
    pub delegation_automations: Option<AllowDeny>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManagedModels {
    pub trial: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManagedRegistries {
    pub public: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManagedSecrets {
    pub lock_box_phrase: Option<PhraseMode>,
    /// Blocks always-allowed Lock box sign-ins (`lock_box_sign_ins`)
    pub always_allow_signin: Option<AllowDeny>,
}

/// Where IT wants users to install a dependency (such as `docker` or `wsl`)
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum DependencyInstall {
    /// One `https://` portal/mirror URL or absolute local installer path
    Single(String),
    /// Per-OS install locations
    ByOs {
        #[serde(default)]
        windows: Option<String>,
        #[serde(default)]
        macos: Option<String>,
        #[serde(default)]
        linux: Option<String>,
    },
}

impl DependencyInstall {
    /// Picks the target for `os` (`"windows"`, `"macos"`, or `"linux"`)
    pub fn for_os(&self, os: &str) -> Option<&str> {
        match self {
            Self::Single(target) => Some(target.as_str()),
            Self::ByOs {
                windows,
                macos,
                linux,
            } => match os {
                "windows" => windows.as_deref(),
                "macos" => macos.as_deref(),
                "linux" => linux.as_deref(),
                _ => None,
            },
        }
        .map(str::trim)
        .filter(|s| !s.is_empty())
    }

    fn all_targets(&self) -> Vec<&str> {
        match self {
            Self::Single(target) => vec![target.as_str()],
            Self::ByOs {
                windows,
                macos,
                linux,
            } => [windows, macos, linux]
                .into_iter()
                .filter_map(|v| v.as_deref())
                .collect(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManagedDependencies {
    /// Keyed by dependency name: `docker`, `wsl`, `git`, `node`, `aws_cli`, ...
    #[serde(default)]
    pub install: BTreeMap<String, DependencyInstall>,
}

/// Raw `managed-policy.yaml` document
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManagedPolicyDoc {
    pub version: u32,
    #[serde(default)]
    pub org: Option<String>,
    /// RFC 3339 timestamp after which the policy fails closed
    #[serde(default)]
    pub expires_at: Option<String>,
    #[serde(default)]
    pub features: ManagedFeatures,
    #[serde(default)]
    pub pilots: ManagedPilots,
    #[serde(default)]
    pub approvals: ManagedApprovals,
    #[serde(default)]
    pub models: ManagedModels,
    #[serde(default)]
    pub registries: ManagedRegistries,
    #[serde(default)]
    pub secrets: ManagedSecrets,
    #[serde(default)]
    pub dependencies: ManagedDependencies,
    /// Agent restriction rules merged through `domain::policy::PolicySet`
    #[serde(default)]
    pub rules: Option<Rules>,
}

/// Effective managed settings once defaults are applied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ManagedSettings {
    pub companion: bool,
    pub personal_notes: bool,
    pub visible_browser: bool,
    pub phone_pairing: AllowDeny,
    pub auto_approve: AllowDeny,
    pub delegation_automations: AllowDeny,
    pub trial: bool,
    pub public_registries: bool,
    pub lock_box_phrase: PhraseMode,
    pub always_allow_signin: AllowDeny,
}

impl ManagedSettings {
    /// Standard (unmanaged) defaults: everything behaves exactly as before
    pub fn unmanaged() -> Self {
        Self {
            companion: true,
            personal_notes: true,
            visible_browser: true,
            phone_pairing: AllowDeny::Allow,
            auto_approve: AllowDeny::Allow,
            delegation_automations: AllowDeny::Allow,
            trial: true,
            public_registries: true,
            lock_box_phrase: PhraseMode::Required,
            always_allow_signin: AllowDeny::Allow,
        }
    }
}

/// Validates a corporate install target from a signed managed policy:
/// accepts `https://...` URLs with a host, or absolute local/UNC installer paths.
/// Rejects `http://`, `javascript:`, `file:`, `data:`, relative paths, `..`, and
/// control characters.
pub fn validate_install_target(raw: &str) -> DomainResult<()> {
    let target = raw.trim();
    if target.is_empty() {
        return Err(DomainError::Rule(
            "Corporate install location can't be empty".to_string(),
        ));
    }
    if target.chars().any(char::is_control) {
        return Err(DomainError::Rule(format!(
            "Corporate install location '{target}' contains control characters"
        )));
    }
    if let Some(scheme_sep) = target.find("://") {
        let scheme = &target[..scheme_sep];
        if !scheme.eq_ignore_ascii_case("https") {
            return Err(DomainError::Rule(format!(
                "Corporate install URL '{target}' must use https://"
            )));
        }
        let rest = &target[scheme_sep + 3..];
        let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
        if host.is_empty() || target.chars().any(char::is_whitespace) {
            return Err(DomainError::Rule(format!(
                "Corporate install URL '{target}' isn't a valid https:// address"
            )));
        }
        return Ok(());
    }
    let lower = target.to_ascii_lowercase();
    if lower.starts_with("javascript:") || lower.starts_with("data:") || lower.starts_with("file:")
    {
        return Err(DomainError::Rule(format!(
            "Corporate install location '{target}' uses an unsupported scheme"
        )));
    }
    let bytes = target.as_bytes();
    let is_windows_abs = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/');
    let is_unc = target.starts_with("\\\\") && target.len() > 2;
    let is_unix_abs = target.starts_with('/');
    if !(is_windows_abs || is_unc || is_unix_abs) {
        return Err(DomainError::Rule(format!(
            "Corporate install location '{target}' must be an https:// URL or an absolute path"
        )));
    }
    if target.split(['/', '\\']).any(|segment| segment == "..") {
        return Err(DomainError::Rule(format!(
            "Corporate install path '{target}' can't contain '..'"
        )));
    }
    Ok(())
}

impl ManagedPolicyDoc {
    /// Parses and validates a `managed-policy.yaml` document against `now`
    pub fn parse(yaml: &str, now: DateTime<Utc>) -> DomainResult<Self> {
        let doc: Self = serde_yaml::from_str(yaml)
            .map_err(|e| DomainError::Rule(format!("Invalid managed-policy.yaml: {e}")))?;
        doc.validate(now)?;
        Ok(doc)
    }

    pub fn validate(&self, now: DateTime<Utc>) -> DomainResult<()> {
        if self.version == 0 {
            return Err(DomainError::Rule(
                "Managed policy version must be 1 or greater".to_string(),
            ));
        }
        if let Some(expires_at) = &self.expires_at {
            let parsed = DateTime::parse_from_rfc3339(expires_at.trim()).map_err(|_| {
                DomainError::Rule(format!(
                    "Managed policy expires_at '{expires_at}' isn't an RFC 3339 timestamp"
                ))
            })?;
            if parsed.with_timezone(&Utc) <= now {
                return Err(DomainError::Rule(format!(
                    "Your organization's policy expired on {expires_at}"
                )));
            }
        }
        for (dep, install) in &self.dependencies.install {
            let key = dep.trim();
            if key.is_empty()
                || !key
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            {
                return Err(DomainError::Rule(format!(
                    "Invalid dependency name '{dep}' in dependencies.install"
                )));
            }
            for target in install.all_targets() {
                validate_install_target(target)?;
            }
        }
        if let Some(rules) = &self.rules {
            rules.clone().validated(MANAGED_POLICY_ID)?;
        }
        Ok(())
    }

    /// Effective settings with secure managed defaults when a field is omitted
    pub fn settings(&self) -> ManagedSettings {
        ManagedSettings {
            companion: self.features.companion.unwrap_or(false),
            personal_notes: self.features.personal_notes.unwrap_or(false),
            visible_browser: self.pilots.visible_browser.unwrap_or(false),
            phone_pairing: self.approvals.phone_pairing.unwrap_or(AllowDeny::Deny),
            auto_approve: self.approvals.auto_approve.unwrap_or(AllowDeny::Deny),
            delegation_automations: self
                .approvals
                .delegation_automations
                .unwrap_or(AllowDeny::Deny),
            trial: self.models.trial.unwrap_or(false),
            public_registries: self.registries.public.unwrap_or(true),
            lock_box_phrase: self.secrets.lock_box_phrase.unwrap_or(PhraseMode::Optional),
            always_allow_signin: self.secrets.always_allow_signin.unwrap_or(AllowDeny::Deny),
        }
    }

    /// Looks up a corporate install location for `dependency` on `os`
    pub fn dependency_install(&self, dependency: &str, os: &str) -> Option<&str> {
        self.dependencies
            .install
            .get(dependency)
            .and_then(|install| install.for_os(os))
    }

    /// Converts the document's `rules` block into a domain `Policy` covering `*`
    pub fn to_domain_policy(&self) -> Option<Policy> {
        self.rules.clone().and_then(|rules| {
            rules
                .validated(MANAGED_POLICY_ID)
                .ok()
                .map(|r| Policy::managed(MANAGED_POLICY_ID.to_string(), r))
        })
    }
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
    fn managed_defaults_lock_down_consumer_and_auto_mode_surfaces() {
        let doc = ManagedPolicyDoc::parse("version: 1\norg: Acme Corp\n", now()).unwrap();
        let s = doc.settings();
        assert!(!s.companion);
        assert!(!s.personal_notes);
        assert!(!s.visible_browser);
        assert!(!s.trial);
        assert_eq!(s.phone_pairing, AllowDeny::Deny);
        assert_eq!(s.auto_approve, AllowDeny::Deny);
        assert_eq!(s.delegation_automations, AllowDeny::Deny);
        assert_eq!(s.always_allow_signin, AllowDeny::Deny);
        assert_eq!(s.lock_box_phrase, PhraseMode::Optional);
    }

    #[test]
    fn expired_or_zero_version_policy_is_refused() {
        let expired = "version: 1\nexpires_at: '2026-12-26T00:00:00Z'\n";
        let err = ManagedPolicyDoc::parse(expired, now()).unwrap_err();
        assert!(err.to_string().contains("expired"), "{err}");

        let zero = "version: 0\n";
        assert!(ManagedPolicyDoc::parse(zero, now()).is_err());
    }

    #[test]
    fn corporate_install_locations_accept_https_and_absolute_paths_only() {
        for good in [
            "https://portal.acme.example/docker",
            "https://intranet.acme.local/nandi/DockerDesktopInstaller.exe",
            r"C:\Installers\DockerDesktopInstaller.exe",
            r"\\fileserver\software\docker\DockerDesktopInstaller.exe",
            "/opt/acme/installers/docker.dmg",
        ] {
            assert_eq!(validate_install_target(good), Ok(()), "{good}");
        }
        for bad in [
            "",
            "http://portal.acme.example/docker",
            "javascript:alert(1)",
            "file:///C:/docker.exe",
            "data:text/plain,hi",
            "relative/docker.exe",
            r"C:\Installers\..\evil.exe",
            "https://portal.acme.example/a b",
        ] {
            assert!(validate_install_target(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn dependency_install_resolves_single_or_per_os() {
        let yaml = r#"
version: 1
dependencies:
  install:
    docker:
      windows: https://portal.acme.example/win/docker
      macos: https://portal.acme.example/mac/docker
    git: https://portal.acme.example/git
"#;
        let doc = ManagedPolicyDoc::parse(yaml, now()).unwrap();
        assert_eq!(
            doc.dependency_install("docker", "windows"),
            Some("https://portal.acme.example/win/docker")
        );
        assert_eq!(
            doc.dependency_install("docker", "macos"),
            Some("https://portal.acme.example/mac/docker")
        );
        assert_eq!(doc.dependency_install("docker", "linux"), None);
        assert_eq!(
            doc.dependency_install("git", "windows"),
            Some("https://portal.acme.example/git")
        );
    }

    #[test]
    fn unknown_keys_are_refused() {
        assert!(ManagedPolicyDoc::parse("version: 1\nbogus: true\n", now()).is_err());
    }
}
