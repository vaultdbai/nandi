//! Portable settings: `.nandi/settings.yaml`. Safe to commit: secrets are
//! referenced by keyring entry, never stored.
//!
//! ```yaml
//! default_model:
//!   provider: deepseek
//!   name: deepseek-flash
//! theme: dark
//! language: en
//! notifications:
//!   enabled: true
//! agent_defaults:
//!   requires_approval: [shell, write_file]
//! secret_refs:
//!   deepseek_api_key: nandi.llm.deepseek
//! marketplace:
//!   registries:                       # omitted: the default public registry
//!     - url: github.com/vaultdbai/nandi-registry
//!       kind: public
//!     - url: github.com/acme/nandi-community-acme
//!       kind: community
//!       auth: nandi.marketplace.acme   # keyring entry with a GitHub token
//!   publisher_keys:                   # pinned on first install; a changed key is refused
//!     - registry: github.com/acme/nandi-community-acme
//!       publisher: alice
//!       public_key: ed25519:…
//! consent:                            # what the user approved per marketplace agent
//!   arxiv-researcher:
//!     tools: [shell, read_file]
//!     network: [export.arxiv.org]
//! delegation:
//!   preferred_providers:              # my pins: capability → provider card ID
//!     find-papers: inst-7f3a/papers
//!   automations:                      # my standing hand-offs (`automation.rs`)
//!     - { id: a1b2c3d4, work: Supplier invoices to pay, agent: bookkeeper }
//! connector_grants:                   # saved grants (`grant.rs`); local ones are in settings.local.yaml
//!   - { agent: writer, connector: outlook, access: read }
//! budget:                             # token caps (`Budget`); omitted: the defaults
//!   run_tokens: 5000000               # one run
//!   tree_tokens: 10000000             # a run and all its child chats
//! package_registries:                 # the company's own (`PackageRegistries`)
//!   docker: registry.example.com      # uses this computer's `docker login`
//!   pip: { url: "https://artifactory.example.com/api/pypi/pypi/simple", entry: artifactory }
//!   npm: { url: "https://artifactory.example.com/api/npm/npm/", entry: artifactory }
//! aws_login_helper:                   # renews an AWS profile (`LoginHelper`); no secrets
//!   name: AWS login
//!   program: aws
//!   args: [sso, login, --profile, "{profile}"]
//!   profile: dev
//! ```
//!
//! Machine-specific preferences (the quick pane shortcut) stay in the local
//! `preferences.json`.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};
use strum::{EnumString, IntoStaticStr};

use super::agent::{model_ref_mapping, ModelRef, Provider};
use super::automation::{self, Automation};
use super::grant::Grants;
use super::login_helper::LoginHelper;
use super::{DomainError, DomainResult};

/// The model agents use when agent.md doesn't name one.
#[cfg(test)]
pub const DEFAULT_MODEL: &str = "claude:claude-sonnet-5";

/// A keyring entry name, e.g. `nandi.llm.deepseek`. Never a secret itself.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct SecretRef(String);

impl SecretRef {
    pub fn parse(value: impl Into<String>) -> DomainResult<Self> {
        let value = value.into();
        let valid = value.starts_with("nandi.")
            && value.len() <= 128
            && value.chars().all(|c| {
                c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-')
            });
        if !valid {
            return Err(DomainError::InvalidId {
                kind: "secret ref",
                value,
                reason:
                    "must start with 'nandi.' and use only lowercase letters, digits, '.', '_', '-'",
            });
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for SecretRef {
    type Error = DomainError;
    fn try_from(value: String) -> DomainResult<Self> {
        Self::parse(value)
    }
}

impl From<SecretRef> for String {
    fn from(value: SecretRef) -> Self {
        value.0
    }
}

impl fmt::Display for SecretRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, EnumString, IntoStaticStr,
)]
#[serde(rename_all = "lowercase")]
#[strum(serialize_all = "snake_case")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

impl Theme {
    /// The name in settings
    pub fn as_str(self) -> &'static str {
        self.into()
    }

    pub fn parse(value: &str) -> DomainResult<Self> {
        value.parse().map_err(|_| {
            DomainError::invalid(
                "settings",
                "theme",
                format!("'{value}' is not system, light, or dark"),
            )
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NotificationPrefs {
    pub enabled: bool,
    /// Notify when an agent needs approval
    pub approvals: bool,
    /// Notify when a run fails
    pub failures: bool,
}

impl Default for NotificationPrefs {
    fn default() -> Self {
        Self {
            enabled: true,
            approvals: true,
            failures: true,
        }
    }
}

/// The public registry every install starts with.
pub const DEFAULT_REGISTRY: &str = "github.com/vaultdbai/nandi-registry";

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, EnumString, IntoStaticStr,
)]
#[serde(rename_all = "lowercase")]
#[strum(serialize_all = "snake_case")]
pub enum RegistryKind {
    /// The curated public registry
    Public,
    /// Shared within a GitHub org or group of collaborators
    Community,
    /// The user's own
    Personal,
}

impl RegistryKind {
    /// The name in settings
    pub fn as_str(self) -> &'static str {
        self.into()
    }

    pub fn parse(value: &str) -> DomainResult<Self> {
        value.parse().map_err(|_| {
            DomainError::invalid(
                "settings",
                "marketplace.registries.kind",
                format!("'{value}' is not public, community, or personal"),
            )
        })
    }
}

/// A marketplace registry: a git repo with `index.json` at its root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegistryConfig {
    /// `github.com/<owner>/<repo>`, an `https://` base URL, or a local
    /// `file://` folder
    pub url: String,
    pub kind: RegistryKind,
    /// Keyring entry holding a GitHub token for a private registry
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<SecretRef>,
}

impl RegistryConfig {
    pub fn new(url: &str, kind: RegistryKind, auth: Option<SecretRef>) -> DomainResult<Self> {
        let config = Self {
            url: normalize_registry_url(url),
            kind,
            auth,
        };
        config.check()?;
        Ok(config)
    }

    fn check(&self) -> DomainResult<()> {
        let invalid = |reason: &str| {
            Err(DomainError::invalid(
                "settings",
                "marketplace.registries.url",
                format!("'{}' {reason}", self.url),
            ))
        };
        if self.url.is_empty() || self.url.chars().any(char::is_whitespace) {
            return invalid("must be a URL without spaces");
        }
        let rest = self
            .url
            .split_once("://")
            .map_or(self.url.as_str(), |(_, r)| r);
        if rest.split('/').next().unwrap_or_default().contains('@') {
            return invalid("must not contain credentials");
        }
        if self.url.contains("://") {
            let scheme_ok = ["https://", "http://", "file://"]
                .iter()
                .any(|scheme| self.url.starts_with(scheme));
            if !scheme_ok {
                return invalid("must be github.com/<owner>/<repo>, https://, or file://");
            }
        } else {
            let parts: Vec<&str> = self.url.split('/').collect();
            let github = parts.len() == 3
                && parts[0] == "github.com"
                && !parts[1].is_empty()
                && !parts[2].is_empty();
            if !github {
                return invalid("must be github.com/<owner>/<repo>");
            }
        }
        Ok(())
    }
}

/// `https://github.com/o/r.git/` → `github.com/o/r`; other URLs lose a
/// trailing `/`.
pub fn normalize_registry_url(url: &str) -> String {
    let url = url.trim().trim_end_matches('/');
    let github = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    if let Some(path) = github.strip_prefix("github.com/") {
        let path = path.trim_end_matches(".git");
        return format!("github.com/{path}");
    }
    url.to_string()
}

/// A publisher's key, pinned the first time one of their releases was
/// installed from `registry` (trust on first use). A different key from the
/// same registry later is refused, never pinned over this one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PinnedPublisherKey {
    pub registry: String,
    /// GitHub handle (lowercase)
    pub publisher: String,
    /// `ed25519:<base64>`
    pub public_key: String,
}

impl PinnedPublisherKey {
    fn is_for(&self, registry: &str, publisher: &str) -> bool {
        self.registry == normalize_registry_url(registry)
            && self.publisher.eq_ignore_ascii_case(publisher)
    }

    fn check(&self) -> DomainResult<()> {
        if self.public_key.starts_with("ed25519:") && !self.publisher.trim().is_empty() {
            Ok(())
        } else {
            Err(DomainError::invalid(
                "settings",
                "marketplace.publisher_keys",
                format!(
                    "the key pinned for '{}' must be an 'ed25519:' key",
                    self.publisher
                ),
            ))
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MarketplaceSettings {
    /// `None`: just the default public registry
    #[serde(skip_serializing_if = "Option::is_none")]
    pub registries: Option<Vec<RegistryConfig>>,
    /// Keys of publishers other than the first party, pinned on first use
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub publisher_keys: Vec<PinnedPublisherKey>,
}

impl MarketplaceSettings {
    fn check(&self) -> DomainResult<()> {
        for pin in &self.publisher_keys {
            pin.check()?;
        }
        let Some(registries) = &self.registries else {
            return Ok(());
        };
        let mut seen = std::collections::HashSet::new();
        for registry in registries {
            registry.check()?;
            if !seen.insert(normalize_registry_url(&registry.url)) {
                return Err(DomainError::invalid(
                    "settings",
                    "marketplace.registries",
                    format!("'{}' is listed twice", registry.url),
                ));
            }
        }
        Ok(())
    }
}

/// What the user approved for a marketplace agent, by category. The items
/// are recorded (not just "yes"), so an update that asks for more needs
/// approval again.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AgentConsent {
    /// `*` means every runtime tool
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<String>,
    /// Hosts, `api.example.com` for any method or `api.example.com (GET,
    /// POST)` for only those methods
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub network: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub aws: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pilots: Vec<String>,
    /// Connector IDs from Library › Tools
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub connectors: Vec<String>,
    /// Shared folders with their access, `<id>:read` or `<id>:write`
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<String>,
    /// It takes tasks from other agents and teammates
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub accepts_delegation: bool,
}

/// My delegation preferences. Personal: they follow me across my devices
/// but are never shared with a team.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DelegationPrefs {
    /// Capability → the card ID (`<instance>/<agent>`) to send it to first
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub preferred_providers: BTreeMap<String, String>,
    /// Work like this goes to that agent without a yes each time
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub automations: Vec<Automation>,
}

impl DelegationPrefs {
    fn check(&self) -> DomainResult<()> {
        for (capability, card_id) in &self.preferred_providers {
            if capability.trim().is_empty() || capability.trim() != capability {
                return Err(DomainError::invalid(
                    "settings",
                    "delegation.preferred_providers",
                    format!("'{capability}' is not a capability name"),
                ));
            }
            let valid = card_id
                .split_once('/')
                .is_some_and(|(instance, agent)| !instance.is_empty() && !agent.is_empty());
            if !valid {
                return Err(DomainError::invalid(
                    "settings",
                    "delegation.preferred_providers",
                    format!("'{card_id}' is not a card ID (<instance>/<agent>)"),
                ));
            }
        }
        automation::check_all(&self.automations)
    }
}

/// A run's default token cap (`budget.run_tokens`): generous, so normal
/// use never meets it
pub const DEFAULT_RUN_TOKENS: u32 = 5_000_000;
/// A run tree's default token cap (`budget.tree_tokens`): the run and all
/// its child chats together
pub const DEFAULT_TREE_TOKENS: u32 = 10_000_000;
/// The largest cap the file takes (a typo with too many zeros is refused)
pub const MAX_BUDGET_TOKENS: u32 = 4_000_000_000;

/// Token caps (`budget:`): before each model call, a run that has used its
/// cap, or whose tree has, waits for the person to allow more or stop it.
/// An agent's agent.md may set its own (`max_run_tokens`, `max_tree_tokens`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Budget {
    /// Tokens one run may use (its compacted continuations count with it)
    pub run_tokens: u32,
    /// Tokens a run and every child chat under it may use together
    pub tree_tokens: u32,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            run_tokens: DEFAULT_RUN_TOKENS,
            tree_tokens: DEFAULT_TREE_TOKENS,
        }
    }
}

impl Budget {
    /// Both caps are whole token counts above zero, and not absurd
    pub fn check(&self) -> DomainResult<()> {
        for (field, value) in [
            ("budget.run_tokens", self.run_tokens),
            ("budget.tree_tokens", self.tree_tokens),
        ] {
            if value == 0 || value > MAX_BUDGET_TOKENS {
                return Err(DomainError::invalid(
                    "settings",
                    field,
                    format!("{value} must be between 1 and {MAX_BUDGET_TOKENS} tokens"),
                ));
            }
        }
        Ok(())
    }
}

fn is_default_budget(value: &Budget) -> bool {
    *value == Budget::default()
}

/// Defaults new agents start with.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AgentDefaults {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requires_approval: Option<Vec<String>>,
}

/// A company's own package registries (`package_registries:`). Each names
/// a Lock box entry, never a secret. Containers reach pip and npm through
/// the egress proxy (`egress::registry_proxy`), which adds the entry; Docker
/// uses the person's own `docker login` on this computer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(default, deny_unknown_fields)]
pub struct PackageRegistries {
    /// The Docker registry images come from: `host[:port][/path]`
    #[serde(skip_serializing_if = "Option::is_none")]
    pub docker: Option<String>,
    /// The pip index, e.g. `https://artifactory.example.com/api/pypi/pypi/simple`
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pip: Option<RegistryUpstream>,
    /// The npm registry, e.g. `https://artifactory.example.com/api/npm/npm/`
    #[serde(skip_serializing_if = "Option::is_none")]
    pub npm: Option<RegistryUpstream>,
    /// The company CA file (PEM, certificates only) the registries' https
    /// certificates are signed by. Set only to override what this computer's
    /// own config names (`cafile`, `cert`, `SSL_CERT_FILE`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ca_file: Option<String>,
}

/// One registry the proxy forwards to, and the Lock box entry it adds
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(deny_unknown_fields)]
pub struct RegistryUpstream {
    /// `https://` on the default port, no user name, query or fragment
    pub url: String,
    /// The Lock box entry (an API key, a token or an HTTP basic login), by name
    pub entry: String,
}

impl PackageRegistries {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The registries as kept: trimmed, blanks dropped, each URL and host
    /// checked
    pub fn validated(self) -> DomainResult<Self> {
        let docker = match self.docker.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(host) => Some(docker_registry(host)?),
        };
        let ca_file = match self.ca_file.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(path) if path.contains('\0') => {
                return Err(DomainError::invalid(
                    "settings",
                    "package_registries.ca_file",
                    "isn't a file path".to_string(),
                ))
            }
            Some(path) => Some(path.to_string()),
        };
        Ok(Self {
            docker,
            pip: self
                .pip
                .map(|u| u.validated("package_registries.pip"))
                .transpose()?
                .flatten(),
            npm: self
                .npm
                .map(|u| u.validated("package_registries.npm"))
                .transpose()?
                .flatten(),
            ca_file,
        })
    }
}

impl RegistryUpstream {
    /// A registry found in this computer's own npm, pip or uv config
    /// ([`super::host_registries`]). It names no Lock box entry: the proxy
    /// uses the login the host file holds, if any. Never saved.
    pub fn from_host(url: &str) -> Self {
        Self {
            url: url.to_string(),
            entry: String::new(),
        }
    }

    /// Whether this registry came from the host's own config
    pub fn found_on_host(&self) -> bool {
        self.entry.is_empty()
    }

    /// `None` when both fields are blank (the registry is off)
    fn validated(self, field: &'static str) -> DomainResult<Option<Self>> {
        let (url, entry) = (self.url.trim(), self.entry.trim());
        if url.is_empty() && entry.is_empty() {
            return Ok(None);
        }
        let parsed = reqwest::Url::parse(url)
            .map_err(|_| DomainError::invalid("settings", field, format!("'{url}' isn't a URL")))?;
        if parsed.scheme() != "https"
            || parsed.port().is_some()
            || parsed.domain().is_none()
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.query().is_some()
            || parsed.fragment().is_some()
        {
            return Err(DomainError::invalid(
                "settings",
                field,
                format!(
                    "'{url}' must be https on the default port, with no user name, query or fragment: a Lock box entry goes only over https on 443"
                ),
            ));
        }
        if entry.is_empty() {
            return Err(DomainError::invalid(
                "settings",
                field,
                "pick the Lock box entry the registry needs".to_string(),
            ));
        }
        let entry = super::lock_box::validate_name(entry)
            .map_err(|e| DomainError::invalid("settings", field, e))?;
        Ok(Some(Self {
            url: url.to_string(),
            entry,
        }))
    }
}

/// A Docker registry as `docker login` names it: `host[:port][/path]`
fn docker_registry(text: &str) -> DomainResult<String> {
    let refuse = || {
        DomainError::invalid(
            "settings",
            "package_registries.docker",
            format!("'{text}' isn't a registry host: write it as docker login does, like registry.example.com"),
        )
    };
    let text = text.trim_end_matches('/');
    let host = text.split('/').next().unwrap_or_default();
    let name = host.split(':').next().unwrap_or_default();
    let valid_chars = text
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '/'));
    if text.is_empty() || text.len() > 255 || text.contains("://") || !valid_chars {
        return Err(refuse());
    }
    if name.is_empty() || name.starts_with('-') || name.starts_with('.') {
        return Err(refuse());
    }
    if let Some(port) = host.split_once(':').map(|(_, port)| port) {
        if !port.parse::<u16>().is_ok_and(|p| p != 0) {
            return Err(refuse());
        }
    }
    Ok(text.to_ascii_lowercase())
}

fn is_default_package_registries(value: &PackageRegistries) -> bool {
    value.is_empty()
}

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    default_model: ModelRef,
    theme: Theme,
    /// Colour palette ID (e.g. "coordinator", "aurora"); `None` is the default
    palette: Option<String>,
    language: Option<String>,
    notifications: NotificationPrefs,
    agent_defaults: AgentDefaults,
    /// Setting name → keyring entry. BTreeMap so the file's order is stable.
    secret_refs: BTreeMap<String, SecretRef>,
    marketplace: MarketplaceSettings,
    /// Agent ID → what the user approved for it
    consent: BTreeMap<String, AgentConsent>,
    delegation: DelegationPrefs,
    /// Saved connector grants: they travel with the repo
    connector_grants: Grants,
    budget: Budget,
    package_registries: PackageRegistries,
    /// The person approves it in Settings; the approval is kept outside
    /// this file (`harness::login_helper`)
    aws_login_helper: Option<StoredHelper>,
}

/// The `aws_login_helper:` the file holds. One that doesn't check out is
/// kept as written (so saving other settings doesn't drop it) but never
/// used: a bad helper must not stop the rest of the settings loading.
#[derive(Debug, Clone, PartialEq)]
enum StoredHelper {
    Valid(Box<LoginHelper>),
    Invalid(Box<serde_yaml::Value>),
}

impl StoredHelper {
    fn from_file(value: serde_yaml::Value) -> Self {
        let helper = serde_yaml::from_value::<LoginHelper>(value.clone())
            .map_err(|e| e.to_string())
            .and_then(|h| h.validated().map_err(|e| e.to_string()));
        match helper {
            Ok(helper) => Self::Valid(Box::new(helper)),
            Err(e) => {
                log::warn!("settings.yaml: the AWS login helper is ignored: {e}");
                Self::Invalid(Box::new(value))
            }
        }
    }

    fn to_file(&self) -> Option<serde_yaml::Value> {
        match self {
            Self::Valid(helper) => serde_yaml::to_value(helper).ok(),
            Self::Invalid(value) => Some((**value).clone()),
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            default_model: ModelRef::new(Provider::Anthropic, "claude-sonnet-5")
                .expect("the default model is valid"),
            theme: Theme::default(),
            palette: None,
            language: None,
            notifications: NotificationPrefs::default(),
            agent_defaults: AgentDefaults::default(),
            secret_refs: BTreeMap::new(),
            marketplace: MarketplaceSettings::default(),
            consent: BTreeMap::new(),
            delegation: DelegationPrefs::default(),
            connector_grants: Grants::default(),
            budget: Budget::default(),
            package_registries: PackageRegistries::default(),
            aws_login_helper: None,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsFile {
    #[serde(default = "default_model", with = "model_ref_mapping")]
    default_model: ModelRef,
    #[serde(default)]
    theme: Theme,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    palette: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    language: Option<String>,
    #[serde(default)]
    notifications: NotificationPrefs,
    #[serde(default, skip_serializing_if = "is_default_agent_defaults")]
    agent_defaults: AgentDefaults,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    secret_refs: BTreeMap<String, SecretRef>,
    #[serde(default, skip_serializing_if = "is_default_marketplace")]
    marketplace: MarketplaceSettings,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    consent: BTreeMap<String, AgentConsent>,
    #[serde(default, skip_serializing_if = "is_default_delegation")]
    delegation: DelegationPrefs,
    #[serde(default, skip_serializing_if = "Grants::is_empty")]
    connector_grants: Grants,
    #[serde(default, skip_serializing_if = "is_default_budget")]
    budget: Budget,
    #[serde(default, skip_serializing_if = "is_default_package_registries")]
    package_registries: PackageRegistries,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    aws_login_helper: Option<serde_yaml::Value>,
}

fn is_default_delegation(value: &DelegationPrefs) -> bool {
    *value == DelegationPrefs::default()
}

fn is_default_marketplace(value: &MarketplaceSettings) -> bool {
    *value == MarketplaceSettings::default()
}

fn default_model() -> ModelRef {
    Settings::default().default_model
}

fn is_default_agent_defaults(value: &AgentDefaults) -> bool {
    *value == AgentDefaults::default()
}

impl Settings {
    pub fn from_yaml(content: &str) -> DomainResult<Self> {
        if content.trim().is_empty() {
            return Ok(Self::default());
        }
        let file: SettingsFile =
            serde_yaml::from_str(content).map_err(|e| DomainError::parse("settings.yaml", e))?;
        let settings = Self {
            default_model: file.default_model,
            theme: file.theme,
            palette: file.palette,
            language: file.language,
            notifications: file.notifications,
            agent_defaults: file.agent_defaults,
            secret_refs: file.secret_refs,
            marketplace: file.marketplace,
            consent: file.consent,
            delegation: file.delegation,
            connector_grants: Grants::new(file.connector_grants.iter().cloned().collect())?,
            budget: file.budget,
            package_registries: file.package_registries.validated()?,
            aws_login_helper: file.aws_login_helper.map(StoredHelper::from_file),
        };
        settings.check()?;
        Ok(settings)
    }

    fn check(&self) -> DomainResult<()> {
        self.marketplace.check()?;
        self.budget.check()?;
        self.delegation.check()?;
        if let Some(id) = self
            .consent
            .keys()
            .find(|id| super::AgentId::parse(id.as_str()).is_err())
        {
            return Err(DomainError::invalid(
                "settings",
                "consent",
                format!("'{id}' is not an agent ID"),
            ));
        }
        if let Some(palette) = &self.palette {
            let valid = (1..=32).contains(&palette.len())
                && palette
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
            if !valid {
                return Err(DomainError::invalid(
                    "settings",
                    "palette",
                    format!("'{palette}' is not a palette ID"),
                ));
            }
        }
        if let Some(language) = &self.language {
            let valid = (2..=16).contains(&language.len())
                && language
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
            if !valid {
                return Err(DomainError::invalid(
                    "settings",
                    "language",
                    format!("'{language}' is not a language code"),
                ));
            }
        }
        if let Some(key) = self.secret_refs.keys().find(|k| {
            k.is_empty()
                || !k
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        }) {
            return Err(DomainError::invalid(
                "settings",
                "secret_refs",
                format!("key '{key}' must use lowercase letters, digits, and '_'"),
            ));
        }
        Ok(())
    }

    pub fn to_yaml(&self) -> String {
        let file = SettingsFile {
            default_model: self.default_model.clone(),
            theme: self.theme,
            palette: self.palette.clone(),
            language: self.language.clone(),
            notifications: self.notifications.clone(),
            agent_defaults: self.agent_defaults.clone(),
            secret_refs: self.secret_refs.clone(),
            marketplace: self.marketplace.clone(),
            consent: self.consent.clone(),
            delegation: self.delegation.clone(),
            connector_grants: self.connector_grants.clone(),
            budget: self.budget,
            package_registries: self.package_registries.clone(),
            aws_login_helper: self
                .aws_login_helper
                .as_ref()
                .and_then(StoredHelper::to_file),
        };
        serde_yaml::to_string(&file).unwrap_or_default()
    }

    /// The token caps runs get unless their agent.md sets its own
    pub fn budget(&self) -> Budget {
        self.budget
    }

    /// The company's own pip, npm and Docker registries
    pub fn package_registries(&self) -> &PackageRegistries {
        &self.package_registries
    }

    /// Replaces the package registries; refused (and unchanged) when one is
    /// invalid
    pub fn set_package_registries(&mut self, registries: PackageRegistries) -> DomainResult<()> {
        self.package_registries = registries.validated()?;
        Ok(())
    }

    /// The AWS login helper, as the file holds it (approved or not); `None`
    /// when the file's one doesn't check out
    pub fn aws_login_helper(&self) -> Option<&LoginHelper> {
        match &self.aws_login_helper {
            Some(StoredHelper::Valid(helper)) => Some(helper),
            _ => None,
        }
    }

    /// Replaces the AWS login helper (`None` removes it); refused (and
    /// unchanged) when it is invalid
    pub fn set_aws_login_helper(&mut self, helper: Option<LoginHelper>) -> DomainResult<()> {
        self.aws_login_helper = helper
            .map(LoginHelper::validated)
            .transpose()?
            .map(|h| StoredHelper::Valid(Box::new(h)));
        Ok(())
    }

    /// Sets the token caps; refused (and unchanged) when one is invalid
    pub fn set_budget(&mut self, budget: Budget) -> DomainResult<()> {
        let previous = std::mem::replace(&mut self.budget, budget);
        self.check().inspect_err(|_| self.budget = previous)
    }

    pub fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
    }

    pub fn set_palette(&mut self, palette: Option<String>) -> DomainResult<()> {
        let previous = std::mem::replace(&mut self.palette, palette);
        self.check().inspect_err(|_| self.palette = previous)
    }

    pub fn set_language(&mut self, language: Option<String>) -> DomainResult<()> {
        let previous = std::mem::replace(&mut self.language, language);
        self.check().inspect_err(|_| self.language = previous)
    }

    pub fn set_default_model(&mut self, model: ModelRef) {
        self.default_model = model;
    }

    /// Points a setting at a keyring entry. The secret itself is written to
    /// the keyring by the caller; it never passes through here.
    pub fn set_secret_ref(&mut self, key: &str, secret_ref: SecretRef) -> DomainResult<()> {
        let previous = self.secret_refs.insert(key.to_string(), secret_ref);
        self.check().inspect_err(|_| match previous {
            Some(previous) => {
                self.secret_refs.insert(key.to_string(), previous);
            }
            None => {
                self.secret_refs.remove(key);
            }
        })
    }

    pub fn default_model(&self) -> &ModelRef {
        &self.default_model
    }

    pub fn theme(&self) -> Theme {
        self.theme
    }

    pub fn palette(&self) -> Option<&str> {
        self.palette.as_deref()
    }

    pub fn language(&self) -> Option<&str> {
        self.language.as_deref()
    }

    #[cfg(test)]
    pub fn secret_refs(&self) -> &BTreeMap<String, SecretRef> {
        &self.secret_refs
    }

    /// The configured registries, or just the default public one.
    pub fn registries(&self) -> Vec<RegistryConfig> {
        self.marketplace.registries.clone().unwrap_or_else(|| {
            vec![RegistryConfig {
                url: DEFAULT_REGISTRY.to_string(),
                kind: RegistryKind::Public,
                auth: None,
            }]
        })
    }

    /// The saved connector grants
    pub fn connector_grants(&self) -> &Grants {
        &self.connector_grants
    }

    pub fn connector_grants_mut(&mut self) -> &mut Grants {
        &mut self.connector_grants
    }

    /// What the user approved for agent `id`, if anything.
    pub fn consent(&self, id: &str) -> Option<&AgentConsent> {
        self.consent.get(id)
    }

    /// Records (replaces) what the user approved for agent `id`; an empty
    /// consent forgets it.
    pub fn set_consent(&mut self, id: &str, consent: AgentConsent) -> DomainResult<()> {
        super::AgentId::parse(id)?;
        if consent == AgentConsent::default() {
            self.consent.remove(id);
        } else {
            self.consent.insert(id.to_string(), consent);
        }
        Ok(())
    }

    /// The card I pinned for `capability`, if any
    pub fn preferred_provider(&self, capability: &str) -> Option<&str> {
        self.delegation
            .preferred_providers
            .get(capability)
            .map(String::as_str)
    }

    /// Every pin, capability → card ID
    pub fn preferred_providers(&self) -> &BTreeMap<String, String> {
        &self.delegation.preferred_providers
    }

    /// Pins `card_id` for `capability`, or unpins it with `None`.
    pub fn set_preferred_provider(
        &mut self,
        capability: &str,
        card_id: Option<&str>,
    ) -> DomainResult<()> {
        let previous = match card_id {
            Some(card_id) => self
                .delegation
                .preferred_providers
                .insert(capability.to_string(), card_id.to_string()),
            None => self.delegation.preferred_providers.remove(capability),
        };
        self.check().inspect_err(|_| match previous {
            Some(previous) => {
                self.delegation
                    .preferred_providers
                    .insert(capability.to_string(), previous);
            }
            None => {
                self.delegation.preferred_providers.remove(capability);
            }
        })
    }

    /// The person's standing hand-offs, in the order they added them
    pub fn automations(&self) -> &[Automation] {
        &self.delegation.automations
    }

    /// Adds a standing hand-off. Only the person's own action calls this.
    pub fn add_automation(&mut self, rule: Automation) -> DomainResult<()> {
        self.delegation.automations.push(rule);
        self.check().inspect_err(|_| {
            self.delegation.automations.pop();
        })
    }

    /// Removes the rule `id`; whether it was there
    pub fn remove_automation(&mut self, id: &str) -> bool {
        let before = self.delegation.automations.len();
        self.delegation.automations.retain(|rule| rule.id != id);
        self.delegation.automations.len() != before
    }

    /// Replaces the registry list (an empty list is kept: no registries).
    /// The keys pinned for a registry that is no longer listed are
    /// forgotten, so removing a registry and adding it again is how a user
    /// trusts a publisher's new key.
    pub fn set_registries(&mut self, registries: Vec<RegistryConfig>) -> DomainResult<()> {
        let previous = self.marketplace.registries.replace(registries);
        self.check()
            .inspect_err(|_| self.marketplace.registries = previous)?;
        let listed: Vec<String> = self.registries().into_iter().map(|r| r.url).collect();
        self.marketplace
            .publisher_keys
            .retain(|pin| listed.contains(&pin.registry));
        Ok(())
    }

    /// The key pinned for `publisher` in `registry`, if any.
    pub fn pinned_publisher_key(&self, registry: &str, publisher: &str) -> Option<&str> {
        self.marketplace
            .publisher_keys
            .iter()
            .find(|pin| pin.is_for(registry, publisher))
            .map(|pin| pin.public_key.as_str())
    }

    /// Pins `public_key` for `publisher` in `registry`. Pinning the key
    /// already pinned changes nothing; a different one is refused: a pinned
    /// key is never replaced.
    pub fn pin_publisher_key(
        &mut self,
        registry: &str,
        publisher: &str,
        public_key: &str,
    ) -> DomainResult<()> {
        if let Some(pinned) = self.pinned_publisher_key(registry, publisher) {
            if pinned == public_key {
                return Ok(());
            }
            return Err(DomainError::invalid(
                "settings",
                "marketplace.publisher_keys",
                format!("a different key is already pinned for '{publisher}' in {registry}"),
            ));
        }
        let pin = PinnedPublisherKey {
            registry: normalize_registry_url(registry),
            publisher: publisher.to_ascii_lowercase(),
            public_key: public_key.to_string(),
        };
        pin.check()?;
        self.marketplace.publisher_keys.push(pin);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOCUMENTED: &str = r#"
default_model:
  provider: deepseek
  name: deepseek-chat
theme: dark
secret_refs:
  deepseek_api_key: nandi.llm.deepseek
  aws_access_key: nandi.aws.access_key
  aws_secret_key: nandi.aws.secret_key
"#;

    #[test]
    fn mail_grants_from_nandi_0_2_cover_every_mailbox() {
        // settings.yaml as Nandi 0.2 wrote it, before grants named mailboxes
        let yaml = "default_model: claude:claude-sonnet-4-5\nconnector_grants:\n  - agent: coordinator\n    connector: gmail\n    access: read\n";
        let settings = Settings::from_yaml(yaml).unwrap();
        let grants = settings.connector_grants();
        let read = super::super::grant::GrantAccess::Read;
        assert!(grants.covers("coordinator", "gmail", read, "first@gmail.com"));
        assert!(grants.covers("coordinator", "gmail", read, "second@gmail.com"));
        // Saved again unchanged: the file needs no format step
        let again = settings.to_yaml();
        assert!(!again.contains("mailboxes"), "{again}");
        assert_eq!(Settings::from_yaml(&again).unwrap(), settings);
    }

    #[test]
    fn automations_round_trip_and_are_validated() {
        let mut settings = Settings::default();
        let rule = Automation::new("a1", "Supplier invoices to pay", "bookkeeper").unwrap();
        settings.add_automation(rule.clone()).unwrap();
        assert!(settings.add_automation(rule.clone()).is_err(), "unique IDs");
        assert_eq!(settings.automations(), std::slice::from_ref(&rule));
        let yaml = settings.to_yaml();
        assert!(yaml.contains("automations:"), "{yaml}");
        assert_eq!(Settings::from_yaml(&yaml).unwrap(), settings);
        assert!(settings.remove_automation("a1"));
        assert!(!settings.remove_automation("a1"));
        assert!(!settings.to_yaml().contains("automations"));
        let bad = "delegation:\n  automations:\n    - { id: a1, work: '', agent: x }\n";
        assert!(Settings::from_yaml(bad).is_err());
    }

    #[test]
    fn provider_pins_round_trip_and_are_validated() {
        let mut settings = Settings::default();
        settings
            .set_preferred_provider("find-papers", Some("inst-1/papers"))
            .unwrap();
        let yaml = settings.to_yaml();
        assert!(yaml.contains("preferred_providers"), "{yaml}");
        let back = Settings::from_yaml(&yaml).unwrap();
        assert_eq!(
            back.preferred_provider("find-papers"),
            Some("inst-1/papers")
        );

        assert!(settings
            .set_preferred_provider("find-papers", Some("no-slash"))
            .is_err());
        // A rejected pin leaves the old one
        assert_eq!(
            settings.preferred_provider("find-papers"),
            Some("inst-1/papers")
        );
        assert!(settings.set_preferred_provider(" ", Some("a/b")).is_err());

        settings
            .set_preferred_provider("find-papers", None)
            .unwrap();
        assert_eq!(settings.preferred_provider("find-papers"), None);
        assert!(!settings.to_yaml().contains("delegation"));
    }

    #[test]
    fn consent_round_trips_and_needs_agent_ids() {
        let mut settings = Settings::default();
        let consent = AgentConsent {
            tools: vec!["shell".into()],
            network: vec!["export.arxiv.org".into()],
            folders: vec!["docs:write".into()],
            accepts_delegation: true,
            ..Default::default()
        };
        settings.set_consent("arxiv", consent.clone()).unwrap();
        let reloaded = Settings::from_yaml(&settings.to_yaml()).unwrap();
        assert_eq!(reloaded.consent("arxiv"), Some(&consent));
        assert!(settings.set_consent("Bad Id", consent).is_err());
        settings
            .set_consent("arxiv", AgentConsent::default())
            .unwrap();
        assert!(!settings.to_yaml().contains("consent"));
        assert!(Settings::from_yaml("consent:\n  '../x': {tools: [shell]}\n").is_err());
    }

    #[test]
    fn registries_default_validate_and_round_trip() {
        let mut settings = Settings::default();
        assert_eq!(settings.registries()[0].url, DEFAULT_REGISTRY);
        assert!(!settings.to_yaml().contains("marketplace"));

        let mut list = settings.registries();
        list.push(
            RegistryConfig::new(
                "https://github.com/acme/nandi-community-acme.git/",
                RegistryKind::Community,
                Some(SecretRef::parse("nandi.marketplace.acme").unwrap()),
            )
            .unwrap(),
        );
        assert_eq!(list[1].url, "github.com/acme/nandi-community-acme");
        settings.set_registries(list.clone()).unwrap();
        let reloaded = Settings::from_yaml(&settings.to_yaml()).unwrap();
        assert_eq!(reloaded.registries(), list);

        list.push(list[1].clone());
        assert!(settings.set_registries(list).is_err(), "duplicates");
        assert_eq!(settings.registries().len(), 2, "unchanged after a failure");
        for bad in [
            "https://user:tok@github.com/a/b",
            "github.com/only-owner",
            "ssh://git@github.com/a/b",
            "has space",
        ] {
            assert!(
                RegistryConfig::new(bad, RegistryKind::Personal, None).is_err(),
                "{bad}"
            );
        }
        assert!(RegistryConfig::new("file:///tmp/registry", RegistryKind::Personal, None).is_ok());
        settings.set_registries(Vec::new()).unwrap();
        assert!(Settings::from_yaml(&settings.to_yaml())
            .unwrap()
            .registries()
            .is_empty());
    }

    #[test]
    fn a_publisher_key_is_pinned_once_and_never_replaced() {
        const COMMUNITY: &str = "github.com/acme/nandi-community-acme";
        let mut settings = Settings::default();
        let mut list = settings.registries();
        list.push(RegistryConfig::new(COMMUNITY, RegistryKind::Community, None).unwrap());
        settings.set_registries(list).unwrap();
        assert_eq!(settings.pinned_publisher_key(COMMUNITY, "alice"), None);

        settings
            .pin_publisher_key(COMMUNITY, "Alice", "ed25519:first")
            .unwrap();
        let reloaded = Settings::from_yaml(&settings.to_yaml()).unwrap();
        assert_eq!(
            reloaded.pinned_publisher_key(&format!("https://{COMMUNITY}.git"), "alice"),
            Some("ed25519:first"),
            "the same registry and handle, however they're written"
        );
        assert_eq!(
            reloaded.pinned_publisher_key(DEFAULT_REGISTRY, "alice"),
            None
        );

        // Pinning the same key again is fine; another key is refused
        settings
            .pin_publisher_key(COMMUNITY, "alice", "ed25519:first")
            .unwrap();
        assert!(settings
            .pin_publisher_key(COMMUNITY, "alice", "ed25519:second")
            .is_err());
        assert!(settings
            .pin_publisher_key(COMMUNITY, "bob", "rsa:not-ed25519")
            .is_err());
        assert_eq!(
            settings.pinned_publisher_key(COMMUNITY, "alice"),
            Some("ed25519:first")
        );
    }

    #[test]
    fn removing_a_registry_forgets_the_keys_pinned_for_it() {
        const COMMUNITY: &str = "github.com/acme/nandi-community-acme";
        let mut settings = Settings::default();
        let mut list = settings.registries();
        list.push(RegistryConfig::new(COMMUNITY, RegistryKind::Community, None).unwrap());
        settings.set_registries(list.clone()).unwrap();
        settings
            .pin_publisher_key(COMMUNITY, "alice", "ed25519:first")
            .unwrap();
        settings
            .pin_publisher_key(DEFAULT_REGISTRY, "bob", "ed25519:bob")
            .unwrap();

        list.pop();
        settings.set_registries(list).unwrap();
        assert_eq!(settings.pinned_publisher_key(COMMUNITY, "alice"), None);
        assert_eq!(
            settings.pinned_publisher_key(DEFAULT_REGISTRY, "bob"),
            Some("ed25519:bob"),
            "the registries still listed keep their pins"
        );
    }

    #[test]
    fn preserves_secret_refs_without_resolving_them() {
        let settings = Settings::from_yaml(DOCUMENTED).unwrap();
        assert_eq!(
            settings.default_model().to_string(),
            "deepseek:deepseek-chat"
        );
        assert_eq!(settings.theme(), Theme::Dark);
        assert_eq!(
            settings.secret_refs()["aws_secret_key"].as_str(),
            "nandi.aws.secret_key"
        );
        let yaml = settings.to_yaml();
        assert!(
            yaml.contains("deepseek_api_key: nandi.llm.deepseek"),
            "{yaml}"
        );
        assert!(yaml.contains("provider: deepseek"), "{yaml}");
        assert_eq!(Settings::from_yaml(&yaml).unwrap(), settings);
    }

    #[test]
    fn empty_file_is_defaults() {
        assert_eq!(Settings::from_yaml("").unwrap(), Settings::default());
        assert_eq!(
            Settings::default().default_model().to_string(),
            DEFAULT_MODEL
        );
    }

    #[test]
    fn rejects_secrets_and_bad_values() {
        for (yaml, expected) in [
            (
                "secret_refs:\n  deepseek_api_key: sk-live-abc123",
                "secret ref",
            ),
            ("deepseek_api_key: sk-live-abc123", "unknown field"),
            ("theme: neon", "theme"),
            ("language: 'not a code'", "language"),
            ("default_model: {provider: gemini, name: pro}", "provider"),
            ("secret_refs:\n  Bad-Key: nandi.x", "secret_refs"),
        ] {
            let error = Settings::from_yaml(yaml).unwrap_err().to_string();
            assert!(error.contains(expected), "{yaml}: {error}");
        }
    }

    #[test]
    fn mutations_keep_invariants() {
        let mut settings = Settings::default();
        assert!(settings.set_language(Some("x y".into())).is_err());
        assert!(settings.set_palette(Some("Not Valid".into())).is_err());
        assert_eq!(settings.palette(), None);
        settings.set_palette(Some("aurora".into())).unwrap();
        assert_eq!(settings.palette(), Some("aurora"));
        assert_eq!(settings.language(), None);
        settings
            .set_secret_ref(
                "openai_api_key",
                SecretRef::parse("nandi.llm.openai").unwrap(),
            )
            .unwrap();
        assert!(settings
            .set_secret_ref("BAD", SecretRef::parse("nandi.x").unwrap())
            .is_err());
        assert_eq!(settings.secret_refs().len(), 1);
    }

    #[test]
    fn the_budget_defaults_on_reads_back_and_refuses_zero() {
        let settings = Settings::from_yaml(
            "theme: dark
",
        )
        .unwrap();
        assert_eq!(settings.budget(), Budget::default());
        assert!(
            !settings.to_yaml().contains("budget"),
            "defaults aren't written"
        );

        let settings = Settings::from_yaml(
            "budget:
  run_tokens: 1000
  tree_tokens: 3000
",
        )
        .unwrap();
        assert_eq!(
            settings.budget(),
            Budget {
                run_tokens: 1000,
                tree_tokens: 3000
            }
        );
        let again = Settings::from_yaml(&settings.to_yaml()).unwrap();
        assert_eq!(again.budget(), settings.budget());

        // Only one key: the other keeps its default
        let one = Settings::from_yaml(
            "budget:
  run_tokens: 7
",
        )
        .unwrap();
        assert_eq!(one.budget().tree_tokens, DEFAULT_TREE_TOKENS);

        assert!(Settings::from_yaml(
            "budget:
  run_tokens: 0
"
        )
        .is_err());
        assert!(Settings::from_yaml(
            "budget:
  per_day: 5
"
        )
        .is_err());
        let mut settings = Settings::default();
        let refused = settings.set_budget(Budget {
            run_tokens: 10,
            tree_tokens: 0,
        });
        assert!(refused.is_err());
        assert_eq!(settings.budget(), Budget::default(), "unchanged");
    }

    fn upstream(url: &str, entry: &str) -> Option<RegistryUpstream> {
        Some(RegistryUpstream {
            url: url.into(),
            entry: entry.into(),
        })
    }

    #[test]
    fn package_registries_round_trip_and_name_entries_only() {
        let mut settings = Settings::default();
        settings
            .set_package_registries(PackageRegistries {
                docker: Some(" Registry.Example.com:5000/team ".into()),
                pip: upstream(
                    " https://artifactory.example.com/api/pypi/pypi/simple ",
                    " Artifactory ",
                ),
                npm: upstream("", ""),
                ..Default::default()
            })
            .unwrap();
        let kept = settings.package_registries().clone();
        assert_eq!(
            kept.docker.as_deref(),
            Some("registry.example.com:5000/team")
        );
        assert_eq!(
            kept.pip,
            upstream(
                "https://artifactory.example.com/api/pypi/pypi/simple",
                "artifactory"
            )
        );
        assert_eq!(kept.npm, None, "blank is off");

        let yaml = settings.to_yaml();
        assert!(yaml.contains("package_registries:"), "{yaml}");
        assert!(!yaml.contains("npm"), "{yaml}");
        let loaded = Settings::from_yaml(&yaml).unwrap();
        assert_eq!(loaded.package_registries(), &kept);
        assert!(!Settings::default().to_yaml().contains("package_registries"));
    }

    #[test]
    fn aws_login_helper_round_trips_and_is_checked() {
        use super::super::login_helper::LoginValues;
        let mut settings = Settings::default();
        let helper = LoginHelper {
            name: "AWS login".into(),
            program: "aws".into(),
            args: vec![
                "sso".into(),
                "login".into(),
                "--profile".into(),
                "{profile}".into(),
            ],
            profile: "dev".into(),
            visible: true,
            timeout_secs: 300,
            values: LoginValues::default(),
        };
        settings.set_aws_login_helper(Some(helper.clone())).unwrap();
        let yaml = settings.to_yaml();
        assert!(yaml.contains("aws_login_helper:"), "{yaml}");
        let loaded = Settings::from_yaml(&yaml).unwrap();
        assert_eq!(loaded.aws_login_helper(), Some(&helper));
        assert!(!Settings::default().to_yaml().contains("aws_login_helper"));

        let mut bad = helper;
        bad.program = "run.cmd".into();
        assert!(settings.set_aws_login_helper(Some(bad)).is_err());
        assert!(settings.aws_login_helper().is_some(), "unchanged");
        settings.set_aws_login_helper(None).unwrap();
        assert!(settings.aws_login_helper().is_none());
    }

    #[test]
    fn a_bad_aws_login_helper_never_stops_settings_loading() {
        for helper in [
            "aws_login_helper:\n  name: x\n  program: C:\\t\\login.cmd\n  profile: dev\n",
            "aws_login_helper:\n  name: x\n  program: aws\n  profile: dev\n  later: 1\n",
            "aws_login_helper:\n  name: x\n  args: 5\n",
        ] {
            let yaml = format!("theme: dark\n{helper}");
            let loaded = Settings::from_yaml(&yaml).unwrap();
            assert_eq!(loaded.theme(), Theme::Dark, "{helper}");
            if helper.contains("later") {
                assert!(
                    loaded.aws_login_helper().is_some(),
                    "an unknown field is fine"
                );
            } else {
                assert!(loaded.aws_login_helper().is_none(), "{helper}");
                // Kept as written, so another save doesn't drop it
                assert!(loaded.to_yaml().contains("aws_login_helper:"));
            }
        }
    }

    #[test]
    fn package_registries_refuse_what_a_key_can_t_go_to() {
        for url in [
            "http://artifactory.example.com/simple",
            "https://artifactory.example.com:8443/simple",
            "https://user:pw@artifactory.example.com/simple",
            "https://artifactory.example.com/simple?token=x",
            "https://10.0.0.5/simple",
            "artifactory.example.com/simple",
        ] {
            let mut settings = Settings::default();
            let refused = settings.set_package_registries(PackageRegistries {
                pip: upstream(url, "artifactory"),
                ..Default::default()
            });
            assert!(refused.is_err(), "{url}");
            assert!(settings.package_registries().is_empty(), "unchanged");
        }
        let no_entry = PackageRegistries {
            npm: upstream("https://npm.example.com/", ""),
            ..Default::default()
        };
        assert!(no_entry.validated().is_err());
        for host in ["https://registry.example.com", "a b", "host:0", "-x"] {
            let docker = PackageRegistries {
                docker: Some(host.into()),
                ..Default::default()
            };
            assert!(docker.validated().is_err(), "{host}");
        }
    }
}
