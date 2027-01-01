//! What an agent may do: tools, pilots, network hosts, and AWS services.
//! Declared in agent.md frontmatter:
//!
//! ```yaml
//! allowed-tools: [shell, read_file]   # omitted: every runtime tool
//! requires_approval: [shell]          # omitted: nothing asks by default
//! pilots: [browser]
//! network:
//!   allow:
//!     - host: api.github.com
//!       methods: [GET]
//! aws:
//!   mode: proxy
//!   services:
//!     - service: s3
//!       actions: [GetObject]
//!       resources: ["arn:aws:s3:::reports/*"]
//! serves:                             # what it does for other agents
//!   - name: summarize-paper
//!     description: Summarizes an arXiv paper
//!     input_schema: { type: object }
//! accepts_delegation: true            # omitted: false
//! max_delegation_concurrent: 2        # omitted: 1 when accepting
//! ```
//!
//! The egress proxy enforces the network and AWS policies
//! (`services::egress::capabilities` converts from these types).

use serde::{Deserialize, Serialize};

use super::{site_pattern, DomainError, DomainResult, PilotRef};

// The wire shape lives in `nandi-protocol`
pub use nandi_protocol::ServesCapability;

/// Where a tool's effect lands. Approvals follow what crosses the sandbox
/// boundary, not every command (owner, 2027-01-01).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    /// Inside the agent's own container (internal network, the egress
    /// proxy its only way out, no capabilities, read-only root): commands,
    /// its work folder, packages through the registry proxy, a server on
    /// its own port. Runs without asking unless agent.md's
    /// `requires_approval` or a policy's `tools.ask` names it.
    Sandbox,
    /// Past the container: the person's accounts and folders, other
    /// people and agents, the host. Each such tool keeps its own gate
    /// (connector writes, pilots, delegation, sites, the Lock box,
    /// settings, a shared folder that isn't writable).
    Boundary,
}

/// The container runtime's own tools (`runtimes/nandi-runtime/app.py`)
pub const SANDBOX_TOOLS: &[&str] = &["shell", "read_file", "write_file", "list_dir"];

/// Where `tool` acts. Pure.
pub fn reach(tool: &str) -> Reach {
    if SANDBOX_TOOLS.contains(&tool) {
        Reach::Sandbox
    } else {
        Reach::Boundary
    }
}

/// The built-in tool an agent calls to delegate to another agent.
/// Cross-user calls need approval unless agent.md says otherwise.
pub const DELEGATION_TOOL: &str = "delegate_to_agent";

/// Concurrent delegated tasks an accepting agent runs when agent.md
/// doesn't set `max_delegation_concurrent`.
pub const DEFAULT_MAX_DELEGATION_CONCURRENT: u32 = 1;

/// What an agent may do with a pilot without asking, and what it fills
/// forms with (agent.md: a `pilots:` item written as a mapping,
/// `{id: browser, allow: [...], values: {...}, secrets: {...}}`)
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PilotOptions {
    /// Kinds of action that run without asking ([`PILOT_ALLOWS`])
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<String>,
    /// Plain values the agent may type into forms (it reads them)
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub values: std::collections::BTreeMap<String, String>,
    /// Secrets by the name the agent types (`SITE_PASSWORD`) → their
    /// keychain entry. The pilot puts the value in; the agent never sees it.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub secrets: std::collections::BTreeMap<String, super::settings::SecretRef>,
}

/// The keychain entry for a site secret the user adds to `agent`:
/// `nandi.pilot.<agent>.<name>`, the name in lowercase with `-` for `_`
/// (`SITE_PASSWORD` → `nandi.pilot.shopper.site-password`)
pub fn pilot_secret_ref(agent: &str, name: &str) -> DomainResult<super::settings::SecretRef> {
    super::settings::SecretRef::parse(format!(
        "nandi.pilot.{}.{}",
        agent.to_ascii_lowercase(),
        name.to_ascii_lowercase().replace('_', "-")
    ))
}

/// What `PilotOptions::allow` may list: clicking and typing, submitting a
/// form, typing a secret, uploading or downloading a file, paying
pub const PILOT_ALLOWS: &[&str] = &["interact", "submit", "secrets", "upload", "pay"];

impl PilotOptions {
    pub fn is_empty(&self) -> bool {
        self.allow.is_empty() && self.values.is_empty() && self.secrets.is_empty()
    }

    pub fn allows(&self, kind: &str) -> bool {
        self.allow.iter().any(|a| a == kind)
    }

    fn validated(mut self, pilot: &str) -> DomainResult<Self> {
        for kind in &mut self.allow {
            *kind = kind.trim().to_ascii_lowercase();
            if !PILOT_ALLOWS.contains(&kind.as_str()) {
                return Err(DomainError::invalid(
                    "capabilities",
                    "pilots",
                    format!(
                        "'{pilot}' allows '{kind}', which isn't one of: {}",
                        PILOT_ALLOWS.join(", ")
                    ),
                ));
            }
        }
        for name in self.secrets.keys() {
            let ok = name.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                && name
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
            if !ok {
                return Err(DomainError::invalid(
                    "capabilities",
                    "pilots",
                    format!("'{pilot}' names a secret '{name}': use capitals, digits and '_', like SITE_PASSWORD"),
                ));
            }
        }
        Ok(self)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CapabilitySet {
    tools: ToolPolicy,
    pilots: Vec<PilotRef>,
    /// Per pilot (by ID), for the ones agent.md gives options
    pilot_options: std::collections::BTreeMap<String, PilotOptions>,
    network: NetworkPolicy,
    aws: Option<AwsPolicy>,
    /// `None` when agent.md declares none of the delegation keys (boxed:
    /// most agents don't, and `Agent` stays small)
    delegation: Option<Box<Delegation>>,
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Delegation {
    /// What this agent does for other agents (`serves:`)
    serves: Vec<ServesCapability>,
    /// Whether remote agents may send it tasks
    accepts: bool,
    max_concurrent: Option<u32>,
    /// Capability IDs from the `provides:` shorthand that have no `serves:`
    /// entry of their own (they are in `serves` too, as bare entries; kept
    /// apart so agent.md is written back the way it was)
    provides: Vec<String>,
}

impl CapabilitySet {
    pub fn new(
        tools: ToolPolicy,
        pilots: Vec<PilotRef>,
        network: NetworkPolicy,
        aws: Option<AwsPolicy>,
    ) -> DomainResult<Self> {
        let mut seen = std::collections::HashSet::new();
        if let Some(dup) = pilots.iter().find(|p| !seen.insert(p.as_str())) {
            return Err(DomainError::invalid(
                "capabilities",
                "pilots",
                format!("lists '{dup}' twice"),
            ));
        }
        Ok(Self {
            tools,
            pilots,
            pilot_options: Default::default(),
            network: network.normalized()?,
            aws: aws.map(AwsPolicy::normalized).transpose()?,
            delegation: None,
        })
    }

    /// Adds what the agent serves and whether it accepts delegated tasks.
    pub fn with_delegation(
        mut self,
        serves: Vec<ServesCapability>,
        accepts_delegation: bool,
        max_delegation_concurrent: Option<u32>,
    ) -> DomainResult<Self> {
        let mut seen = std::collections::HashSet::new();
        let mut cleaned = Vec::with_capacity(serves.len());
        for mut capability in serves {
            capability.name = capability.name.trim().to_string();
            capability.description = capability.description.trim().to_string();
            if capability.name.is_empty() || capability.name.chars().any(char::is_whitespace) {
                return Err(DomainError::invalid(
                    "capabilities",
                    "serves",
                    format!("has an invalid name '{}'", capability.name),
                ));
            }
            if !seen.insert(capability.name.clone()) {
                return Err(DomainError::invalid(
                    "capabilities",
                    "serves",
                    format!("lists '{}' twice", capability.name),
                ));
            }
            cleaned.push(capability);
        }
        if max_delegation_concurrent == Some(0) {
            return Err(DomainError::invalid(
                "capabilities",
                "max_delegation_concurrent",
                "must be at least 1",
            ));
        }
        let delegation = Delegation {
            serves: cleaned,
            accepts: accepts_delegation,
            max_concurrent: max_delegation_concurrent,
            provides: Vec::new(),
        };
        self.delegation = (delegation != Delegation::default()).then(|| Box::new(delegation));
        Ok(self)
    }

    /// Adds the `provides: [id, ...]` shorthand: each ID not
    /// already in `serves:` becomes a bare serves entry (same name rules).
    pub fn with_provides(mut self, provides: Vec<String>) -> DomainResult<Self> {
        let mut delegation = self.delegation.take().map(|d| *d).unwrap_or_default();
        for id in provides {
            let id = id.trim().to_string();
            if id.is_empty() || id.chars().any(char::is_whitespace) {
                return Err(DomainError::invalid(
                    "capabilities",
                    "provides",
                    format!("has an invalid capability ID '{id}'"),
                ));
            }
            if delegation.provides.contains(&id) {
                return Err(DomainError::invalid(
                    "capabilities",
                    "provides",
                    format!("lists '{id}' twice"),
                ));
            }
            if delegation.serves.iter().any(|s| s.name == id) {
                continue;
            }
            delegation.serves.push(ServesCapability {
                name: id.clone(),
                description: String::new(),
                input_schema: None,
                output_schema: None,
            });
            delegation.provides.push(id);
        }
        self.delegation = (delegation != Delegation::default()).then(|| Box::new(delegation));
        Ok(self)
    }

    /// The `serves:` entries as written (without the `provides:` ones)
    pub fn declared_serves(&self) -> Vec<&ServesCapability> {
        let provides = self.provides();
        self.serves()
            .iter()
            .filter(|s| !provides.contains(&s.name))
            .collect()
    }

    /// The `provides:` IDs that have no `serves:` entry
    pub fn provides(&self) -> &[String] {
        self.delegation.as_ref().map_or(&[], |d| &d.provides)
    }

    pub fn tools(&self) -> &ToolPolicy {
        &self.tools
    }

    pub fn pilots(&self) -> &[PilotRef] {
        &self.pilots
    }

    /// Lists `pilot` (with no options). `false`: it was listed already
    pub fn add_pilot(&mut self, pilot: PilotRef) -> bool {
        if self.pilots.iter().any(|p| p == &pilot) {
            return false;
        }
        self.pilots.push(pilot);
        true
    }

    /// Stops listing `pilot`, and drops its options. `false`: it wasn't
    /// listed
    pub fn remove_pilot(&mut self, pilot: &str) -> bool {
        let before = self.pilots.len();
        self.pilots.retain(|p| p.as_str() != pilot);
        self.pilot_options.remove(pilot);
        self.pilots.len() != before
    }

    /// The options agent.md gives a pilot it lists, if any
    pub fn pilot_options(&self, pilot: &str) -> Option<&PilotOptions> {
        self.pilot_options.get(pilot)
    }

    /// Sets each listed pilot's options (empty ones are dropped)
    pub fn with_pilot_options(
        mut self,
        options: std::collections::BTreeMap<String, PilotOptions>,
    ) -> DomainResult<Self> {
        for (pilot, options) in options {
            if options.is_empty() {
                continue;
            }
            let options = options.validated(&pilot)?;
            self.pilot_options.insert(pilot, options);
        }
        Ok(self)
    }

    /// Names a secret `pilot` may type (`secrets: {NAME: entry}`), as when
    /// the user adds a site secret. The pilot must be listed. `false`: it
    /// was there already with this entry
    pub fn declare_pilot_secret(
        &mut self,
        pilot: &str,
        name: &str,
        entry: super::settings::SecretRef,
    ) -> DomainResult<bool> {
        if !self.pilots.iter().any(|p| p.as_str() == pilot) {
            return Err(DomainError::invalid(
                "capabilities",
                "pilots",
                format!("the agent doesn't list the pilot '{pilot}'"),
            ));
        }
        let mut options = self.pilot_options.get(pilot).cloned().unwrap_or_default();
        if options.secrets.get(name) == Some(&entry) {
            return Ok(false);
        }
        options.secrets.insert(name.to_string(), entry);
        let options = options.validated(pilot)?;
        self.pilot_options.insert(pilot.to_string(), options);
        Ok(true)
    }

    pub fn network(&self) -> &NetworkPolicy {
        &self.network
    }

    /// Adds `hosts` to `network.allow` (any method). `false`: each was
    /// there already
    pub fn allow_hosts(&mut self, hosts: &[String]) -> DomainResult<bool> {
        let mut network = self.network.clone();
        for host in hosts {
            let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
            if !network
                .allow
                .iter()
                .any(|rule| rule.host == host && rule.methods.is_empty())
            {
                network.allow.push(HostRule {
                    host,
                    methods: Vec::new(),
                });
            }
        }
        if network == self.network {
            return Ok(false);
        }
        self.network = network.normalized()?;
        Ok(true)
    }

    pub fn aws(&self) -> Option<&AwsPolicy> {
        self.aws.as_ref()
    }

    pub fn serves(&self) -> &[ServesCapability] {
        self.delegation.as_ref().map_or(&[], |d| &d.serves)
    }

    pub fn accepts_delegation(&self) -> bool {
        self.delegation.as_ref().is_some_and(|d| d.accepts)
    }

    /// As written in agent.md (`None` if the key was omitted).
    pub fn max_delegation_concurrent(&self) -> Option<u32> {
        self.delegation.as_ref().and_then(|d| d.max_concurrent)
    }

    /// Concurrent delegated tasks allowed, with the default applied
    pub fn delegation_limit(&self) -> u32 {
        self.max_delegation_concurrent()
            .unwrap_or(DEFAULT_MAX_DELEGATION_CONCURRENT)
    }
}

/// Which runtime tools the model is offered, and which need approval.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ToolPolicy {
    /// `None`: every runtime tool
    allowed: Option<Vec<String>>,
    /// `None`: nothing asks by default ([`Reach`]: the sandbox's tools
    /// run without asking, and the others have gates of their own)
    requires_approval: Option<Vec<String>>,
}

impl ToolPolicy {
    pub fn new(allowed: Option<Vec<String>>, requires_approval: Option<Vec<String>>) -> Self {
        let clean = |tools: Vec<String>| -> Vec<String> {
            tools
                .into_iter()
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
                .collect()
        };
        Self {
            allowed: allowed.map(clean),
            requires_approval: requires_approval.map(clean),
        }
    }

    pub fn allows(&self, tool: &str) -> bool {
        self.allowed
            .as_ref()
            .is_none_or(|allowed| allowed.iter().any(|t| t == tool))
    }

    #[cfg(test)]
    pub fn requires_approval_for(&self, tool: &str) -> bool {
        self.approval_list().iter().any(|t| t == tool)
    }

    /// The tools needing approval, with the default (none) applied.
    pub fn approval_list(&self) -> Vec<String> {
        self.requires_approval.clone().unwrap_or_default()
    }

    pub fn allowed(&self) -> Option<&[String]> {
        self.allowed.as_deref()
    }

    /// As written in agent.md (`None` if the key was omitted).
    pub fn declared_approvals(&self) -> Option<&[String]> {
        self.requires_approval.as_deref()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkPolicy {
    #[serde(default)]
    pub allow: Vec<HostRule>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostRule {
    /// `api.example.com`, `*.example.com` (the name and every name under it)
    /// or `*`. No `:port`: any port on those hosts (`*` alone: the default
    /// port only); with `:port`: that port only
    pub host: String,
    /// Empty means any method
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub methods: Vec<String>,
}

impl NetworkPolicy {
    /// Normalizes case and rejects rules that can never match as intended.
    pub fn normalized(mut self) -> DomainResult<Self> {
        for rule in &mut self.allow {
            // A pasted address is reduced to its host and port
            rule.host = site_pattern::host_and_port(&rule.host)
                .trim_end_matches('.')
                .to_ascii_lowercase();
            let (name, port) = split_port(&rule.host);
            let wildcard_ok = name == "*" || !name[name.starts_with("*.") as usize..].contains('*');
            if name.is_empty() || !wildcard_ok || port.is_some_and(|p| p.parse::<u16>().is_err()) {
                return Err(DomainError::invalid(
                    "capabilities",
                    "network.allow",
                    format!("has an invalid host '{}'", rule.host),
                ));
            }
            for method in &mut rule.methods {
                *method = method.trim().to_ascii_uppercase();
            }
        }
        Ok(self)
    }
}

pub use super::site_pattern::split_port;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AwsPolicy {
    #[serde(default)]
    pub mode: AwsMode,
    #[serde(default)]
    pub services: Vec<AwsGrant>,
    /// The AWS profile the agent's calls run as; `None`: the access key in
    /// Settings, else the sign-in profile there
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// A role (`arn:aws:iam::<account>:role/<name>`) to assume with the
    /// profile's keys, so temporary sign-in keys (SSO, `credential_process`)
    /// can be narrowed to the grants. A company fact the agent's Settings
    /// sets; marketplace agents never do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// How long a keys-mode session lasts, 30 to 60 minutes
    #[serde(
        default,
        rename = "session_minutes",
        skip_serializing_if = "Option::is_none"
    )]
    pub session_minutes: Option<u32>,
    /// Regions the agent's calls may go to; empty means any
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub regions: Vec<String>,
    /// Whether keys mode may include changing actions (read-only otherwise)
    #[serde(
        default,
        rename = "allow_changes",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub allow_changes: bool,
}

/// How an agent reaches AWS.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AwsMode {
    /// Only through the host's `/aws` proxy; no credentials in the container
    #[default]
    Proxy,
    /// The container fetches short-lived credentials scoped to the grants
    /// from the host as it needs them; none are stored in it
    Keys,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AwsGrant {
    pub service: String,
    #[serde(default)]
    pub actions: Vec<String>,
    #[serde(default)]
    pub resources: Vec<String>,
}

/// A keys-mode session lasts this many minutes at least and at most
/// (botocore refreshes at 15 minutes left and fails under 10, so shorter
/// sessions would break)
pub const MIN_SESSION_MINUTES: u32 = 30;
pub const MAX_SESSION_MINUTES: u32 = 60;

/// `arn:aws[-partition]:iam::<12 digits>:role/<path and name>`
fn is_role_arn(arn: &str) -> bool {
    let mut parts = arn.splitn(6, ':');
    let (Some("arn"), Some(partition), Some("iam"), Some(""), Some(account), Some(resource)) = (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) else {
        return false;
    };
    let name = resource.strip_prefix("role/").unwrap_or_default();
    partition.starts_with("aws")
        && partition
            .chars()
            .all(|c| c.is_ascii_lowercase() || c == '-')
        && account.len() == 12
        && account.chars().all(|c| c.is_ascii_digit())
        && !name.is_empty()
        && !name.ends_with('/')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+=,.@_-/".contains(c))
}

/// `us-east-1`, `eu-central-2`, `us-gov-west-1`
pub(crate) fn is_region(region: &str) -> bool {
    let parts: Vec<&str> = region.split('-').collect();
    parts.len() >= 3
        && parts.len() <= 4
        && parts
            .last()
            .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
        && parts[..parts.len() - 1]
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_lowercase()))
}

impl AwsPolicy {
    pub fn normalized(mut self) -> DomainResult<Self> {
        self.profile = self
            .profile
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty());
        if self
            .profile
            .as_deref()
            .is_some_and(|p| p.chars().any(char::is_whitespace))
        {
            return Err(DomainError::invalid(
                "capabilities",
                "aws.profile",
                "must be a profile name without spaces",
            ));
        }
        self.role = self
            .role
            .map(|r| r.trim().to_string())
            .filter(|r| !r.is_empty());
        if let Some(role) = &self.role {
            if !is_role_arn(role) {
                return Err(DomainError::invalid(
                    "capabilities",
                    "aws.role",
                    "must be a role ARN like arn:aws:iam::123456789012:role/name",
                ));
            }
        }
        if self
            .session_minutes
            .is_some_and(|m| !(MIN_SESSION_MINUTES..=MAX_SESSION_MINUTES).contains(&m))
        {
            return Err(DomainError::invalid(
                "capabilities",
                "aws.session_minutes",
                "must be between 30 and 60",
            ));
        }
        for region in &mut self.regions {
            *region = region.trim().to_ascii_lowercase();
            if !is_region(region) {
                return Err(DomainError::invalid(
                    "capabilities",
                    "aws.regions",
                    format!("has an invalid region '{region}'"),
                ));
            }
        }
        let mut seen = Vec::new();
        self.regions.retain(|region| {
            let new = !seen.contains(region);
            if new {
                seen.push(region.clone());
            }
            new
        });
        for grant in &mut self.services {
            grant.service = grant.service.trim().to_ascii_lowercase();
            if grant.service.is_empty() {
                return Err(DomainError::invalid(
                    "capabilities",
                    "aws.services",
                    "has an entry without 'service'",
                ));
            }
        }
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(host: &str) -> HostRule {
        HostRule {
            host: host.into(),
            methods: vec!["get".into()],
        }
    }

    #[test]
    fn normalizes_and_validates_hosts() {
        let policy = NetworkPolicy {
            allow: vec![rule(" API.Example.com. "), rule("*.example.com:8443")],
        }
        .normalized()
        .unwrap();
        assert_eq!(policy.allow[0].host, "api.example.com");
        assert_eq!(policy.allow[0].methods, ["GET"]);
        for bad in ["a.*.com", "", "host:99999", "*x.com"] {
            let policy = NetworkPolicy {
                allow: vec![rule(bad)],
            };
            assert!(policy.normalized().is_err(), "{bad}");
        }
    }

    #[test]
    fn tool_policy_defaults() {
        let default = ToolPolicy::default();
        assert!(default.allows("anything"));
        // Sandboxed tools run without asking by default
        assert!(!default.requires_approval_for("shell"));
        assert!(!default.requires_approval_for("write_file"));
        assert!(default.approval_list().is_empty());
        let explicit = ToolPolicy::new(Some(vec!["shell".into()]), Some(vec![]));
        assert!(explicit.allows("shell") && !explicit.allows("write_file"));
        assert!(!explicit.requires_approval_for("shell"));
        // The person's own choice still asks
        let chosen = ToolPolicy::new(None, Some(vec!["shell".into()]));
        assert!(chosen.requires_approval_for("shell"));
        assert!(!chosen.requires_approval_for("write_file"));
    }

    #[test]
    fn tools_are_classified_by_where_they_act() {
        let cases = [
            ("shell", Reach::Sandbox),
            ("read_file", Reach::Sandbox),
            ("write_file", Reach::Sandbox),
            ("list_dir", Reach::Sandbox),
            (DELEGATION_TOOL, Reach::Boundary),
            ("filesystem__write_file", Reach::Boundary),
            ("gmail__send", Reach::Boundary),
            ("pilot_browser__click", Reach::Boundary),
            ("settings_change", Reach::Boundary),
            ("find_people", Reach::Boundary),
            ("", Reach::Boundary),
        ];
        for (tool, expected) in cases {
            assert_eq!(reach(tool), expected, "{tool}");
        }
    }

    #[test]
    fn rejects_duplicate_pilots_and_empty_aws_services() {
        let pilot = PilotRef::parse("browser").unwrap();
        let dup = CapabilitySet::new(
            ToolPolicy::default(),
            vec![pilot.clone(), pilot],
            NetworkPolicy::default(),
            None,
        );
        assert!(dup.is_err());
        let aws = AwsPolicy {
            mode: AwsMode::Keys,
            services: vec![AwsGrant {
                service: " ".into(),
                actions: vec![],
                resources: vec![],
            }],
            ..AwsPolicy::default()
        };
        assert!(CapabilitySet::new(
            ToolPolicy::default(),
            vec![],
            NetworkPolicy::default(),
            Some(aws)
        )
        .is_err());
    }

    fn aws_with(edit: impl FnOnce(&mut AwsPolicy)) -> DomainResult<AwsPolicy> {
        let mut policy = AwsPolicy::default();
        edit(&mut policy);
        policy.normalized()
    }

    #[test]
    fn role_arn_validated() {
        let ok = "arn:aws:iam::123456789012:role/nandi-agents";
        let policy = aws_with(|p| p.role = Some(format!(" {ok} "))).unwrap();
        assert_eq!(policy.role.as_deref(), Some(ok));
        for good in [
            "arn:aws-us-gov:iam::123456789012:role/path/to/Name_1",
            "arn:aws-cn:iam::123456789012:role/a+b=c,d.e@f-g",
        ] {
            assert!(aws_with(|p| p.role = Some(good.into())).is_ok(), "{good}");
        }
        for bad in [
            "nandi-agents",
            "arn:aws:iam::12345:role/x",
            "arn:aws:iam::123456789012:user/x",
            "arn:aws:iam::123456789012:role/",
            "arn:aws:iam::123456789012:role/has space",
            "arn:aws:s3:::123456789012:role/x",
            "arn:other:iam::123456789012:role/x",
            "arn:aws:iam:us-east-1:123456789012:role/x",
        ] {
            assert!(aws_with(|p| p.role = Some(bad.into())).is_err(), "{bad}");
        }
        // Blank means none
        let blank = aws_with(|p| p.role = Some("  ".into())).unwrap();
        assert_eq!(blank.role, None);
    }

    #[test]
    fn agent_md_spells_the_new_fields_with_underscores() {
        let policy: AwsPolicy = serde_yaml::from_str(
            "mode: keys\nsession_minutes: 30\nallow_changes: true\nregions: [us-east-1]\n",
        )
        .unwrap();
        assert_eq!(policy.session_minutes, Some(30));
        assert!(policy.allow_changes);
        let written = serde_yaml::to_string(&policy).unwrap();
        assert!(written.contains("session_minutes: 30"), "{written}");
        assert!(written.contains("allow_changes: true"), "{written}");
    }

    #[test]
    fn session_minutes_and_regions_validated() {
        for minutes in [30, 45, 60] {
            assert!(aws_with(|p| p.session_minutes = Some(minutes)).is_ok());
        }
        for minutes in [0, 15, 29, 61, 720] {
            assert!(aws_with(|p| p.session_minutes = Some(minutes)).is_err());
        }
        let policy =
            aws_with(|p| p.regions = vec![" US-East-1 ".into(), "eu-west-2".into()]).unwrap();
        assert_eq!(policy.regions, ["us-east-1", "eu-west-2"]);
        // Duplicates go, even apart
        let policy = aws_with(|p| {
            p.regions = vec!["us-east-1".into(), "eu-west-2".into(), "US-EAST-1".into()]
        })
        .unwrap();
        assert_eq!(policy.regions, ["us-east-1", "eu-west-2"]);
        for bad in [
            "",
            "us",
            "useast1",
            "us-east",
            "us-east-x",
            "US EAST 1",
            "*",
        ] {
            assert!(aws_with(|p| p.regions = vec![bad.into()]).is_err(), "{bad}");
        }
    }

    fn serves(name: &str) -> ServesCapability {
        ServesCapability {
            name: name.into(),
            description: " Does it ".into(),
            input_schema: None,
            output_schema: None,
        }
    }

    #[test]
    fn delegation_defaults_off_and_validates() {
        let base = CapabilitySet::default();
        assert!(!base.accepts_delegation() && base.serves().is_empty());
        assert_eq!(base.delegation_limit(), DEFAULT_MAX_DELEGATION_CONCURRENT);

        let set = base
            .clone()
            .with_delegation(vec![serves(" summarize ")], true, Some(3))
            .unwrap();
        assert_eq!(set.serves()[0].name, "summarize");
        assert_eq!(set.serves()[0].description, "Does it");
        assert_eq!(set.delegation_limit(), 3);

        for (list, max) in [
            (vec![serves("a"), serves("a")], None),
            (vec![serves("two words")], None),
            (vec![serves(" ")], None),
            (vec![], Some(0)),
        ] {
            assert!(base.clone().with_delegation(list, true, max).is_err());
        }
    }
}
