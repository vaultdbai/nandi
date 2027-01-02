//! Per-agent egress capabilities, declared in agent.md frontmatter:
//!
//! ```yaml
//! aws:
//!   mode: proxy            # or `keys`: the container gets scoped credentials
//!   profile: work          # optional: the AWS profile its calls run as
//!   services:
//!     - service: s3
//!       actions: [GetObject, ListObjects]
//!       resources: ["arn:aws:s3:::reports", "arn:aws:s3:::reports/*"]
//! network:
//!   allow:
//!     - host: api.github.com
//!       methods: [GET]
//!     - host: "*.example.com"
//! ```
//!
//! Everything not listed is denied. Omitting `methods` allows any method;
//! omitting `resources` allows any resource of the listed actions.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use specta::Type;

use crate::services::domain::site_pattern;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    #[serde(default)]
    pub aws: Option<AwsCapabilities>,
    #[serde(default)]
    pub network: NetworkCapabilities,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AwsCapabilities {
    #[serde(default)]
    pub mode: AwsMode,
    #[serde(default)]
    pub services: Vec<AwsServiceGrant>,
    /// The AWS profile its calls run as; `None`: Settings' access key,
    /// else the sign-in profile
    #[serde(default)]
    pub profile: Option<String>,
    /// A role to assume with the profile's keys (`arn:aws:iam::…:role/…`)
    #[serde(default)]
    pub role: Option<String>,
    /// Keys-mode session length, 30 to 60 minutes
    #[serde(default)]
    pub session_minutes: Option<u32>,
    /// Regions its calls may go to; empty means any
    #[serde(default)]
    pub regions: Vec<String>,
    /// Whether keys mode may include changing actions
    #[serde(default)]
    pub allow_changes: bool,
}

/// How an agent reaches AWS.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum AwsMode {
    /// Only through the host's `/aws` proxy; no credentials in the container
    #[default]
    Proxy,
    /// The container fetches short-lived credentials scoped to the grants
    /// from the host as it needs them; none are stored in it
    Keys,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AwsServiceGrant {
    /// e.g. `s3`
    pub service: String,
    /// API action names, e.g. `GetObject`; `*` for all
    #[serde(default)]
    pub actions: Vec<String>,
    /// ARN patterns (`*` wildcards); empty means any resource
    #[serde(default)]
    pub resources: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct NetworkCapabilities {
    #[serde(default)]
    pub allow: Vec<HostRule>,
    /// What each policy over the agent allows, one list per policy (none:
    /// no ceiling). Set from the policies, never from agent.md. A request
    /// needs a rule in `allow` and a rule in every one of these lists.
    #[serde(skip)]
    pub ceilings: Vec<Vec<HostRule>>,
}

/// What a request does, for a policy ceiling's `methods`
#[derive(Clone, Copy)]
enum Call<'a> {
    /// A method in a fetch
    Method(&'a str),
    /// A tunnel: methods can't be seen, so only an unlimited rule covers it
    Tunnel,
    /// Reaching an address a rule names (the methods are checked per fetch)
    Address,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct HostRule {
    /// `api.example.com`, `*.example.com` (the name and every name under it)
    /// or `*`. No `:port`: any port on those hosts (`*` alone: the default
    /// port only); with `:port`: that port only
    pub host: String,
    /// Empty means any method
    #[serde(default)]
    pub methods: Vec<String>,
}

/// An agent's declared capabilities (validated by the domain model) as the
/// policy the proxy enforces.
impl From<&crate::services::domain::CapabilitySet> for Capabilities {
    fn from(set: &crate::services::domain::CapabilitySet) -> Self {
        use crate::services::domain::capability as domain;
        Self {
            aws: set.aws().map(|aws| AwsCapabilities {
                mode: match aws.mode {
                    domain::AwsMode::Proxy => AwsMode::Proxy,
                    domain::AwsMode::Keys => AwsMode::Keys,
                },
                services: aws
                    .services
                    .iter()
                    .map(|grant| AwsServiceGrant {
                        service: grant.service.clone(),
                        actions: grant.actions.clone(),
                        resources: grant.resources.clone(),
                    })
                    .collect(),
                profile: aws.profile.clone(),
                role: aws.role.clone(),
                session_minutes: aws.session_minutes,
                regions: aws.regions.clone(),
                allow_changes: aws.allow_changes,
            }),
            network: NetworkCapabilities {
                allow: set
                    .network()
                    .allow
                    .iter()
                    .map(|rule| HostRule {
                        host: rule.host.clone(),
                        methods: rule.methods.clone(),
                    })
                    .collect(),
                ceilings: Vec::new(),
            },
        }
    }
}

impl Capabilities {
    /// Normalizes case and rejects rules that can never match as intended
    /// (the rules live in `domain::capability`).
    #[cfg(test)]
    pub fn validate(self) -> Result<Self, String> {
        use crate::services::domain::capability as domain;
        let network = domain::NetworkPolicy {
            allow: self
                .network
                .allow
                .into_iter()
                .map(|rule| domain::HostRule {
                    host: rule.host,
                    methods: rule.methods,
                })
                .collect(),
        };
        let aws = self.aws.map(|aws| domain::AwsPolicy {
            mode: match aws.mode {
                AwsMode::Proxy => domain::AwsMode::Proxy,
                AwsMode::Keys => domain::AwsMode::Keys,
            },
            services: aws
                .services
                .into_iter()
                .map(|grant| domain::AwsGrant {
                    service: grant.service,
                    actions: grant.actions,
                    resources: grant.resources,
                })
                .collect(),
            profile: aws.profile,
            role: aws.role,
            session_minutes: aws.session_minutes,
            regions: aws.regions,
            allow_changes: aws.allow_changes,
        });
        let set = domain::CapabilitySet::new(domain::ToolPolicy::default(), vec![], network, aws)?;
        Ok(Self::from(&set))
    }

    /// Whether a request to `host:port` with `method` is allowed. `port` is
    /// `None` for the scheme's default port.
    pub fn allows_request(&self, host: &str, port: Option<u16>, method: &str) -> bool {
        self.matching_rules(host, port).any(|rule| {
            rule.methods.is_empty() || rule.methods.iter().any(|m| m.eq_ignore_ascii_case(method))
        }) && self.ceilings_allow(host, port, Call::Method(method))
    }

    /// Whether every policy's network ceiling covers a request, by the same
    /// site pattern as the agent's own rules: a bare `*` ceiling covers the
    /// default port only, for an address too.
    fn ceilings_allow(&self, host: &str, port: Option<u16>, call: Call<'_>) -> bool {
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        self.network.ceilings.iter().all(|ceiling| {
            ceiling.iter().any(|rule| {
                let methods_ok = match call {
                    Call::Method(m) => {
                        rule.methods.is_empty()
                            || rule.methods.iter().any(|r| r.eq_ignore_ascii_case(m))
                    }
                    Call::Tunnel => rule.methods.is_empty(),
                    Call::Address => true,
                };
                methods_ok
                    && (site_pattern::rule_covers(&rule.host, &host, port)
                        || site_pattern::rule_covers(&rule.host, &Self::as_address(&host), port))
            })
        })
    }

    /// The name of this computer (`localhost`, `host.docker.internal`) as the
    /// one address a rule names it by; any other host as it is. The proxy
    /// dials the same address (`address::resolve`), so a rule for
    /// `127.0.0.1:3000` covers `localhost:3000` and nothing more.
    fn as_address(host: &str) -> String {
        if site_pattern::is_this_computer_name(host) {
            site_pattern::THIS_COMPUTER.to_string()
        } else {
            host.to_string()
        }
    }

    /// Whether a CONNECT tunnel to `host:port` is allowed. Methods inside a
    /// TLS tunnel can't be checked, so only rules without a `methods` limit
    /// allow tunnels; method-limited hosts must go through `/fetch`.
    pub fn allows_tunnel(&self, host: &str, port: u16) -> bool {
        let port = Self::tunnel_port(port);
        let aws_host = is_aws_host(host);
        match self.aws.as_ref().map(|aws| aws.mode) {
            // Keys agents call AWS directly with their scoped credentials,
            // still only where every company ceiling reaches
            Some(AwsMode::Keys) if aws_host && port.is_none() => {
                return self.ceilings_allow(host, port, Call::Tunnel)
            }
            // Proxy agents' AWS calls go through Nandi's endpoint only: an
            // SDK that ignores AWS_ENDPOINT_URL fails here instead of going
            // to AWS directly, whatever `network.allow` says
            Some(AwsMode::Proxy) if aws_host => return false,
            _ => {}
        }
        self.matching_rules(host, port)
            .any(|rule| rule.methods.is_empty())
            && self.ceilings_allow(host, port, Call::Tunnel)
    }

    /// A tunnel's port as rules name it: `None` for 443, which they leave out
    pub fn tunnel_port(port: u16) -> Option<u16> {
        (port != 443).then_some(port)
    }

    /// Whether a rule names `ip` itself for `port` (`None`: the default
    /// port), not by a name or a wildcard. The only way this computer is
    /// reached (`address::reachable`).
    pub fn names_address(&self, ip: std::net::IpAddr, port: Option<u16>) -> bool {
        let literal = ip.to_string();
        self.network
            .allow
            .iter()
            .any(|rule| site_pattern::names_exactly(&rule.host, &literal, port))
            && self.ceilings_allow(&literal, port, Call::Address)
    }

    /// Whether a rule that allows this use names `host` exactly, not by a
    /// `*` wildcard: `method` for a request, `None` for a tunnel (a rule
    /// without a `methods` limit). An exact name also reaches the private
    /// network addresses it resolves to (`address::reachable`), so every
    /// policy's ceiling must cover it too.
    pub fn names_host_exactly(&self, host: &str, port: Option<u16>, method: Option<&str>) -> bool {
        let name = host.trim_end_matches('.').to_ascii_lowercase();
        let named = self
            .matching_rules(host, port)
            .filter(|rule| site_pattern::without_port(&rule.host) == name)
            .any(|rule| match method {
                Some(method) => {
                    rule.methods.is_empty()
                        || rule.methods.iter().any(|m| m.eq_ignore_ascii_case(method))
                }
                None => rule.methods.is_empty(),
            });
        let call = match method {
            Some(method) => Call::Method(method),
            None => Call::Tunnel,
        };
        named && self.ceilings_allow(host, port, call)
    }

    /// The rules covering `host:port` (`site_pattern::rule_covers`: one
    /// definition of a site pattern for every place a site is authorised)
    fn matching_rules<'a>(
        &'a self,
        host: &str,
        port: Option<u16>,
    ) -> impl Iterator<Item = &'a HostRule> + 'a {
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        let address = Self::as_address(&host);
        self.network.allow.iter().filter(move |rule| {
            site_pattern::rule_covers(&rule.host, &host, port)
                || site_pattern::rule_covers(&rule.host, &address, port)
        })
    }

    /// Whether the agent may call `service:action` on `resource` (an ARN).
    /// Actions are case-insensitive globs, like IAM's (`Describe*`).
    pub fn allows_aws(&self, service: &str, action: &str, resource: &str) -> bool {
        let action = action.to_ascii_lowercase();
        self.aws.as_ref().is_some_and(|aws| {
            aws.services.iter().any(|grant| {
                grant.service.eq_ignore_ascii_case(service)
                    && grant
                        .actions
                        .iter()
                        .any(|a| glob_match(&a.to_ascii_lowercase(), &action))
                    && (grant.resources.is_empty()
                        || grant.resources.iter().any(|r| glob_match(r, resource)))
            })
        })
    }

    /// An IAM session policy granting exactly the AWS grants, or `None` if
    /// there are none. Used to scope STS credentials.
    pub fn session_policy(&self) -> Option<String> {
        self.build_session_policy(false)
    }

    /// The session policy for credentials that enter a container: without
    /// `allow_changes`, only reading actions (see [`aws_action_kind`]).
    pub fn container_session_policy(&self) -> Option<String> {
        let read_only = !self.aws.as_ref()?.allow_changes;
        self.build_session_policy(read_only)
    }

    fn build_session_policy(&self, read_only: bool) -> Option<String> {
        let aws = self.aws.as_ref()?;
        let mut statements: Vec<Value> = Vec::new();
        for grant in aws.services.iter().filter(|g| !g.actions.is_empty()) {
            let service = grant.service.to_ascii_lowercase();
            let actions: Vec<String> = if read_only {
                grant
                    .actions
                    .iter()
                    .flat_map(|action| read_only_actions(&service, action))
                    .collect()
            } else {
                grant.actions.clone()
            };
            let resources = if grant.resources.is_empty() {
                vec!["*".to_string()]
            } else {
                grant.resources.clone()
            };
            // Global and fixed-region calls carry no region of their own
            let (global, regional) = if aws.regions.is_empty() {
                (Vec::new(), actions)
            } else {
                split_global(&service, actions)
            };
            let mut push = |actions: Vec<String>, region_limited: bool| {
                let mut names: Vec<String> = actions
                    .iter()
                    .map(|action| iam_action(&service, action))
                    .collect();
                names.sort();
                names.dedup();
                if names.is_empty() {
                    return;
                }
                let mut statement =
                    json!({ "Effect": "Allow", "Action": names, "Resource": resources });
                if region_limited && !aws.regions.is_empty() {
                    statement["Condition"] =
                        json!({ "StringEquals": { "aws:RequestedRegion": aws.regions } });
                }
                statements.push(statement);
            };
            push(regional, true);
            push(global, false);
        }
        if statements.is_empty() {
            return None;
        }
        if read_only {
            // Reading actions that still hand out secrets or credentials
            statements.push(json!({
                "Effect": "Deny",
                "Action": ALWAYS_CHANGE_DENY,
                "Resource": "*"
            }));
        }
        Some(json!({ "Version": "2012-10-17", "Statement": statements }).to_string())
    }

    /// Drops what only the company can decide (`aws.profile`, `aws.role`):
    /// an agent installed from a pack or the registry never brings its own.
    pub fn without_company_identity(mut self) -> Self {
        if let Some(aws) = &mut self.aws {
            aws.profile = None;
            aws.role = None;
        }
        self
    }
}

/// Whether an AWS action only reads or can change things.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AwsActionKind {
    Read,
    Change,
}

/// Action-name prefixes that only read
const READ_PREFIXES: [&str; 11] = [
    "Describe", "Get", "List", "Head", "Lookup", "Search", "Scan", "Query", "BatchGet", "Select",
    "Filter",
];

/// Reading actions that don't start with a reading prefix: `(service, action)`
const READ_ACTIONS: [(&str, &str); 2] = [("logs", "StartQuery"), ("logs", "StopQuery")];

/// Denied next to a read-only grant, so a wildcard like `ssm:Get*` can't
/// reach them
const ALWAYS_CHANGE_DENY: [&str; 7] = [
    "sts:*",
    "iam:*",
    "kms:*",
    "secretsmanager:GetSecretValue",
    "ssm:GetParameter*",
    "ecr:GetAuthorizationToken",
    "cognito-identity:GetCredentialsForIdentity",
];

/// Services whose calls aren't tied to the region they're sent to
const GLOBAL_SERVICES: [&str; 14] = [
    "iam",
    "sts",
    "organizations",
    "ce",
    "cur",
    "budgets",
    "route53",
    "route53domains",
    "cloudfront",
    "account",
    "billing",
    "pricing",
    "support",
    "health",
];

/// Whether `service:action` reads or changes. Pure and fail-closed:
/// 1. Always a change: `sts:*`, `iam:*`, `kms:*`,
///    `secretsmanager:GetSecretValue`, `ssm:GetParameter*`,
///    `ecr:GetAuthorizationToken`, `cognito-identity:GetCredentialsForIdentity`,
///    and anything with `Credentials` or `Token` in its name.
/// 2. A read: a reading prefix (`Describe`, `Get`, `List`, `Head`, `Lookup`,
///    `Search`, `Scan`, `Query`, `BatchGet`, `Select`, `Filter`) or an
///    explicit reading action (`logs:StartQuery`, `logs:StopQuery`).
/// 3. Everything else changes.
pub fn aws_action_kind(service: &str, action: &str) -> AwsActionKind {
    let (service, action) = (service.to_ascii_lowercase(), action.to_ascii_lowercase());
    let always_change = matches!(service.as_str(), "sts" | "iam" | "kms")
        || (service == "secretsmanager" && action == "getsecretvalue")
        || (service == "ssm" && action.starts_with("getparameter"))
        || (service == "ecr" && action == "getauthorizationtoken")
        || (service == "cognito-identity" && action == "getcredentialsforidentity")
        || action.contains("credentials")
        || action.contains("token");
    let reads = READ_PREFIXES
        .iter()
        .any(|prefix| action.starts_with(&prefix.to_ascii_lowercase()))
        || READ_ACTIONS
            .iter()
            .any(|(s, a)| *s == service && a.to_ascii_lowercase() == action);
    if reads && !always_change {
        AwsActionKind::Read
    } else {
        AwsActionKind::Change
    }
}

/// The part of a grant's `action` (a name, or a `*` pattern) that only
/// reads. A pattern becomes reading patterns: `*` gives `Describe*`,
/// `Get*`, `List*` and so on, and `Get*` stays as it is. A pattern that
/// can't be narrowed this way (`*Instances`) gives nothing: it fails closed.
fn read_only_actions(service: &str, action: &str) -> Vec<String> {
    let Some(first_wildcard) = action.find(['*', '?']) else {
        return (aws_action_kind(service, action) == AwsActionKind::Read)
            .then(|| action.to_string())
            .into_iter()
            .collect();
    };
    if matches!(service, "sts" | "iam" | "kms") {
        return Vec::new();
    }
    let literal = action[..first_wildcard].to_ascii_lowercase();
    if READ_PREFIXES
        .iter()
        .any(|prefix| literal.starts_with(&prefix.to_ascii_lowercase()))
    {
        return vec![action.to_string()];
    }
    if &action[first_wildcard..] != "*" {
        return Vec::new();
    }
    let mut names: Vec<String> = READ_PREFIXES
        .iter()
        .filter(|prefix| prefix.to_ascii_lowercase().starts_with(&literal))
        .map(|prefix| format!("{prefix}*"))
        .collect();
    names.extend(
        READ_ACTIONS
            .iter()
            .filter(|(s, a)| *s == service && a.to_ascii_lowercase().starts_with(&literal))
            .map(|(_, a)| (*a).to_string()),
    );
    names
}

/// `(global, regional)`: the actions a region condition would break
/// (every action of a global service, and `s3:ListAllMyBuckets`, which
/// goes to one fixed endpoint) and the rest.
fn split_global(service: &str, actions: Vec<String>) -> (Vec<String>, Vec<String>) {
    if GLOBAL_SERVICES.contains(&service) {
        return (actions, Vec::new());
    }
    if service != "s3" {
        return (Vec::new(), actions);
    }
    const LIST_ALL: &str = "ListAllMyBuckets";
    // Its API name: grants may use either
    const LIST_BUCKETS: &str = "ListBuckets";
    let reaches_list_all = |action: &String| {
        let action = action.to_ascii_lowercase();
        [LIST_ALL, LIST_BUCKETS]
            .iter()
            .any(|name| glob_match(&action, &name.to_ascii_lowercase()))
    };
    let global: Vec<String> = actions
        .iter()
        .any(reaches_list_all)
        .then(|| LIST_ALL.to_string())
        .into_iter()
        .collect();
    let regional = actions
        .into_iter()
        .filter(|action| {
            !action.eq_ignore_ascii_case(LIST_ALL) && !action.eq_ignore_ascii_case(LIST_BUCKETS)
        })
        .collect();
    (global, regional)
}

/// The IAM action that authorizes an API action. Most share the name;
/// listing objects is authorized by `s3:ListBucket`.
fn iam_action(service: &str, action: &str) -> String {
    match (service, action) {
        ("s3", "ListObjects" | "ListObjectsV2" | "HeadBucket") => "s3:ListBucket".to_string(),
        ("s3", "ListBuckets") => "s3:ListAllMyBuckets".to_string(),
        // IAM has no s3:HeadObject: GetObject authorizes it
        ("s3", "HeadObject") => "s3:GetObject".to_string(),
        _ => format!("{service}:{action}"),
    }
}

/// An AWS endpoint host: `*.amazonaws.com`, `*.amazonaws.com.cn`, `*.api.aws`
fn is_aws_host(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    [".amazonaws.com", ".amazonaws.com.cn", ".api.aws"]
        .iter()
        .any(|suffix| host.ends_with(suffix))
}

/// `*` matches any run of characters (including `/`), like IAM ARNs.
fn glob_match(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };
    let parts: Vec<&str> = parts.collect();
    let Some((last, middle)) = parts.split_last() else {
        return rest.is_empty();
    };
    for part in middle {
        match rest.find(part) {
            Some(index) => rest = &rest[index + part.len()..],
            None => return false,
        }
    }
    rest.len() >= last.len() && rest.ends_with(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(yaml: &str) -> Capabilities {
        serde_yaml::from_str::<Capabilities>(yaml)
            .unwrap()
            .validate()
            .unwrap()
    }

    const SAMPLE: &str = r#"
aws:
  mode: keys
  services:
    - service: S3
      actions: [GetObject, ListObjects]
      resources: ["arn:aws:s3:::reports", "arn:aws:s3:::reports/*"]
network:
  allow:
    - host: API.GitHub.com
      methods: [get]
    - host: "*.example.com"
    - host: "localhost:8080"
"#;

    #[test]
    fn parses_and_normalizes() {
        let caps = parse(SAMPLE);
        let aws = caps.aws.as_ref().unwrap();
        assert_eq!(aws.mode, AwsMode::Keys);
        assert_eq!(aws.services[0].service, "s3");
        assert_eq!(caps.network.allow[0].host, "api.github.com");
        assert_eq!(caps.network.allow[0].methods, ["GET"]);
    }

    #[test]
    fn defaults_to_nothing_allowed_and_proxy_mode() {
        let caps = Capabilities::default();
        assert!(!caps.allows_request("example.com", None, "GET"));
        assert!(!caps.allows_aws("s3", "GetObject", "arn:aws:s3:::b/k"));
        assert!(caps.session_policy().is_none());

        let caps = parse("aws:\n  services: []\n");
        assert_eq!(caps.aws.unwrap().mode, AwsMode::Proxy);
    }

    #[test]
    fn matches_hosts_methods_and_ports() {
        let caps = parse(SAMPLE);
        assert!(caps.allows_request("api.github.com", None, "GET"));
        assert!(caps.allows_request("API.GITHUB.COM.", None, "get"));
        assert!(!caps.allows_request("api.github.com", None, "POST"));
        // A rule with no port covers any port
        assert!(caps.allows_request("api.github.com", Some(8443), "GET"));
        assert!(!caps.allows_request("github.com", None, "GET"));

        assert!(caps.allows_request("a.b.example.com", None, "DELETE"));
        assert!(!caps.allows_request("evilexample.com", None, "GET"));

        // A rule with a port covers only that port
        assert!(caps.allows_request("localhost", Some(8080), "GET"));
        assert!(!caps.allows_request("localhost", None, "GET"));
        assert!(!caps.allows_request("localhost", Some(9090), "GET"));
    }

    /// One definition of a site pattern: the name, every name under it, any
    /// port when the rule names none
    #[test]
    fn a_wildcard_covers_the_name_every_depth_and_any_port() {
        let caps = parse("network:\n  allow:\n    - host: '*.google.com'\n");
        for (host, port, expect) in [
            ("google.com", None, true),
            ("a.google.com", None, true),
            ("a.b.c.google.com", None, true),
            ("a.google.com", Some(8443), true),
            ("google.com", Some(8080), true),
            ("evilgoogle.com", None, false),
            ("google.com.evil.com", None, false),
            // A wildcard never reaches this computer or its network
            ("localhost", None, false),
            ("127.0.0.1", None, false),
            ("10.0.0.5", Some(8080), false),
        ] {
            assert_eq!(caps.allows_request(host, port, "GET"), expect, "{host}");
        }
        assert!(caps.allows_tunnel("google.com", 443));
        assert!(caps.allows_tunnel("a.b.google.com", 8443));
        assert!(!caps.allows_tunnel("evilgoogle.com", 443));
    }

    /// Bare `*` stays on the default port unless it names one
    #[test]
    fn a_bare_star_covers_only_the_default_port() {
        let caps = parse("network:\n  allow:\n    - host: '*'\n");
        assert!(caps.allows_request("example.com", None, "GET"));
        assert!(!caps.allows_request("example.com", Some(8443), "GET"));
        assert!(caps.allows_tunnel("example.com", 443));
        assert!(!caps.allows_tunnel("example.com", 8443));
        let named = parse("network:\n  allow:\n    - host: '*:8443'\n");
        assert!(named.allows_request("example.com", Some(8443), "GET"));
        assert!(!named.allows_request("example.com", None, "GET"));
    }

    /// An internal address is reached only by a rule naming it, on its exact
    /// port: no wildcard, no port left out
    #[test]
    fn an_address_is_named_with_its_exact_port() {
        use std::net::IpAddr;
        let loopback: IpAddr = "127.0.0.1".parse().unwrap();
        let caps =
            parse("network:\n  allow:\n    - host: '127.0.0.1'\n    - host: '10.0.0.5:8080'\n");
        assert!(caps.names_address(loopback, None));
        assert!(!caps.names_address(loopback, Some(8080)));
        let ten: IpAddr = "10.0.0.5".parse().unwrap();
        assert!(caps.names_address(ten, Some(8080)));
        assert!(!caps.names_address(ten, None));
        let wild = parse("network:\n  allow:\n    - host: '*'\n    - host: '*.0.0.1'\n");
        assert!(!wild.names_address(loopback, None));
        assert!(!wild.names_address(ten, None));
    }

    fn under(agent: &str, ceilings: &[&[&str]]) -> Capabilities {
        let mut caps = parse(&format!("network:\n  allow:\n    - host: '{agent}'\n"));
        caps.network.ceilings = ceilings
            .iter()
            .map(|list| {
                list.iter()
                    .map(|host| HostRule {
                        host: host.to_string(),
                        methods: Vec::new(),
                    })
                    .collect()
            })
            .collect();
        caps
    }

    /// A policy ceiling limits every request, ports included
    #[test]
    fn a_ceiling_limits_each_request_not_just_the_rule_text() {
        // `*` (default port) over `x.com` (any port): only the default port
        let caps = under("x.com", &[&["*"]]);
        assert!(caps.allows_request("x.com", None, "GET"));
        assert!(!caps.allows_request("x.com", Some(8443), "GET"));
        assert!(caps.allows_tunnel("x.com", 443));
        assert!(!caps.allows_tunnel("x.com", 8443));
        assert!(!caps.allows_request("y.com", None, "GET"));
        // A ceiling that names the port lets that port through
        let caps = under("x.com", &[&["*.x.com:8443", "x.com:8443"]]);
        assert!(caps.allows_request("x.com", Some(8443), "GET"));
        assert!(!caps.allows_request("x.com", None, "GET"));
        // Every policy's ceiling must cover it
        let caps = under("*", &[&["*.corp.example"], &["a.corp.example", "b.com"]]);
        assert!(caps.allows_request("a.corp.example", None, "GET"));
        assert!(!caps.allows_request("b.corp.example", None, "GET"));
        assert!(!caps.allows_request("b.com", None, "GET"));
    }

    /// An exact name reaches its private addresses only while every
    /// policy's ceiling covers it
    #[test]
    fn an_exact_name_is_limited_by_the_ceiling_too() {
        let caps = under("wiki.corp.example", &[]);
        assert!(caps.names_host_exactly("wiki.corp.example", None, Some("GET")));
        assert!(caps.names_host_exactly("wiki.corp.example", None, None));
        let caps = under("wiki.corp.example", &[&["*.corp.example"]]);
        assert!(caps.names_host_exactly("wiki.corp.example", None, Some("GET")));
        let caps = under("wiki.corp.example", &[&["*.other.example"]]);
        assert!(!caps.names_host_exactly("wiki.corp.example", None, Some("GET")));
        assert!(!caps.names_host_exactly("wiki.corp.example", None, None));
        // A wildcard never names a host exactly
        let caps = under("*.corp.example", &[]);
        assert!(!caps.names_host_exactly("wiki.corp.example", None, Some("GET")));
    }

    #[test]
    fn an_open_rule_under_a_domain_ceiling_reaches_only_that_domain() {
        let caps = under("*", &[&["*.corp.example"]]);
        assert!(caps.allows_request("corp.example", None, "GET"));
        assert!(caps.allows_request("a.b.corp.example", None, "GET"));
        assert!(caps.allows_tunnel("a.corp.example", 443));
        assert!(!caps.allows_request("evilcorp.example", None, "GET"));
        assert!(!caps.allows_tunnel("example.com", 443));
    }

    #[test]
    fn a_ceiling_with_methods_covers_those_methods_and_no_tunnel() {
        let mut caps = under("x.com", &[]);
        caps.network.ceilings = vec![vec![HostRule {
            host: "x.com".into(),
            methods: vec!["GET".into()],
        }]];
        assert!(caps.allows_request("x.com", None, "get"));
        assert!(!caps.allows_request("x.com", None, "POST"));
        assert!(!caps.allows_tunnel("x.com", 443));
    }

    /// One port on this computer: the rule names `127.0.0.1:3000`; the names
    /// for this computer reach that port, no other, and no wildcard does
    #[test]
    fn a_port_on_this_computer_is_named_by_address_and_port_only() {
        use std::net::IpAddr;
        let loopback: IpAddr = "127.0.0.1".parse().unwrap();
        let caps = under("127.0.0.1:3000", &[]);
        for host in ["127.0.0.1", "localhost", "host.docker.internal", "[::1]"] {
            assert!(caps.allows_request(host, Some(3000), "GET"), "{host}");
            assert!(caps.allows_tunnel(host, 3000), "{host}");
            assert!(!caps.allows_request(host, Some(3001), "GET"), "{host}");
            assert!(!caps.allows_request(host, None, "GET"), "{host}");
        }
        assert!(caps.names_address(loopback, Some(3000)));
        assert!(!caps.names_address(loopback, Some(3001)));
        assert!(!caps.names_address(loopback, None));
        // A rule that names this computer by Docker's name keeps working
        let docker = under("host.docker.internal:3000", &[]);
        assert!(docker.names_address(loopback, Some(3000)));
        assert!(!docker.names_address(loopback, Some(3001)));
        assert!(under("localhost:3000", &[]).names_address(loopback, Some(3000)));
        for wild in ["*", "*.localhost", "*:3000"] {
            let caps = under(wild, &[]);
            assert!(!caps.names_address(loopback, Some(3000)), "{wild}");
            assert!(!caps.names_address(loopback, None), "{wild}");
        }
    }

    /// A wildcard ceiling never makes an address reachable: only an agent
    /// rule naming it does; a ceiling can only take that away
    #[test]
    fn a_wildcard_ceiling_does_not_change_which_addresses_are_named() {
        use std::net::IpAddr;
        let loopback: IpAddr = "127.0.0.1".parse().unwrap();
        let ten: IpAddr = "10.0.0.5".parse().unwrap();
        // A bare `*` ceiling is the default port: it drops a rule's own port
        let naming = under("127.0.0.1:3000", &[&["*"]]);
        assert!(!naming.names_address(loopback, Some(3000)));
        assert!(under("127.0.0.1", &[&["*"]]).names_address(loopback, None));
        // A ceiling naming the address and port, or `*:3000`, lets it through
        assert!(under("127.0.0.1:3000", &[&["127.0.0.1:3000"]]).names_address(loopback, Some(3000)));
        assert!(under("127.0.0.1:3000", &[&["*:3000"]]).names_address(loopback, Some(3000)));
        assert!(!under("127.0.0.1:3000", &[&["*:3001"]]).names_address(loopback, Some(3000)));
        let none = under("*", &[&["*"], &["*.corp.example"]]);
        assert!(!none.names_address(loopback, None));
        assert!(!none.names_address(ten, None));
        // A ceiling that leaves the address out takes the naming away
        let cut = under("127.0.0.1:8080", &[&["*.corp.example"]]);
        assert!(!cut.names_address(loopback, Some(8080)));
        assert!(under("127.0.0.1:8080", &[&["127.0.0.1:8080"]]).names_address(loopback, Some(8080)));
    }

    /// A pasted address is reduced to its host and port
    #[test]
    fn a_pasted_address_is_reduced_to_its_host() {
        let caps = parse(
            "network:\n  allow:\n    - host: 'https://Foo.Google.com:8443/path?q=1'\n    - host: 'https://*.example.org/x'\n",
        );
        assert_eq!(caps.network.allow[0].host, "foo.google.com:8443");
        assert_eq!(caps.network.allow[1].host, "*.example.org");
        assert!(caps.allows_request("foo.google.com", Some(8443), "GET"));
        assert!(caps.allows_request("example.org", Some(8080), "GET"));
        for bad in ["a.*.example.com", "*example.com", "**.x.com", "a.com:http"] {
            let yaml = format!("network:\n  allow:\n    - host: '{bad}'\n");
            let caps: Capabilities = serde_yaml::from_str(&yaml).unwrap();
            assert!(caps.validate().is_err(), "{bad}");
        }
    }

    #[test]
    fn exact_names_are_told_from_wildcards() {
        let caps = parse(SAMPLE);
        assert!(caps.names_host_exactly("API.GitHub.com.", None, Some("GET")));
        // Its rule allows GET only: not a POST, not a tunnel
        assert!(!caps.names_host_exactly("api.github.com", None, Some("POST")));
        assert!(!caps.names_host_exactly("api.github.com", None, None));
        assert!(caps.names_host_exactly("localhost", Some(8080), None));
        assert!(!caps.names_host_exactly("localhost", None, None));
        // Allowed, but only by `*.example.com`
        assert!(caps.allows_request("wiki.example.com", None, "GET"));
        assert!(!caps.names_host_exactly("wiki.example.com", None, Some("GET")));
        let any = parse("network:\n  allow:\n    - host: \"*\"\n");
        assert!(!any.names_host_exactly("wiki.corp.local", None, Some("GET")));
    }

    #[test]
    fn tunnels_need_unrestricted_methods() {
        let caps = parse(SAMPLE);
        assert!(caps.allows_tunnel("www.example.com", 443));
        // A rule with a port allows a tunnel to that port only
        assert!(caps.allows_tunnel("localhost", 8080));
        assert!(!caps.allows_tunnel("localhost", 9090));
        assert!(!caps.allows_tunnel("localhost", 443));
        assert!(
            !caps.allows_tunnel("api.github.com", 443),
            "method-limited hosts go through /fetch"
        );

        // SAMPLE is an STS agent: AWS endpoints are reachable directly
        assert!(caps.allows_tunnel("s3.us-east-1.amazonaws.com", 443));
        assert!(!caps.allows_tunnel("s3.us-east-1.amazonaws.com", 80));
        let proxy_only = parse("aws:\n  mode: proxy\n");
        assert!(!proxy_only.allows_tunnel("s3.amazonaws.com", 443));
    }

    /// A Keys agent reaches AWS directly without a rule for it, but never
    /// past a company ceiling that leaves AWS out
    #[test]
    fn keys_agents_tunnel_to_aws_only_within_the_ceiling() {
        let keys = |ceilings: &[&[&str]]| {
            let mut caps = parse(SAMPLE);
            caps.network.ceilings = ceilings
                .iter()
                .map(|list| {
                    list.iter()
                        .map(|host| HostRule {
                            host: host.to_string(),
                            methods: Vec::new(),
                        })
                        .collect()
                })
                .collect();
            caps
        };
        let aws = "s3.us-east-1.amazonaws.com";
        assert!(keys(&[]).allows_tunnel(aws, 443));
        assert!(keys(&[&["*.amazonaws.com"]]).allows_tunnel(aws, 443));
        assert!(!keys(&[&["*.corp.example"]]).allows_tunnel(aws, 443));
        assert!(!keys(&[&["*.amazonaws.com"], &["*.corp.example"]]).allows_tunnel(aws, 443));
    }

    #[test]
    fn proxy_agents_never_tunnel_to_aws_even_when_allowed() {
        let proxy = parse(
            "aws:\n  mode: proxy\nnetwork:\n  allow:\n    - host: '*'\n    - host: '*.amazonaws.com'\n",
        );
        for host in [
            "s3.us-east-1.amazonaws.com",
            "EC2.us-east-1.amazonaws.com.",
            "s3.cn-north-1.amazonaws.com.cn",
            "s3.dualstack.us-east-1.api.aws",
        ] {
            assert!(!proxy.allows_tunnel(host, 443), "{host}");
        }
        // Everything else the rules allow
        assert!(proxy.allows_tunnel("api.github.com", 443));
        // An agent without AWS settings follows its rules alone
        let plain = parse("network:\n  allow:\n    - host: '*.amazonaws.com'\n");
        assert!(plain.allows_tunnel("s3.us-east-1.amazonaws.com", 443));
    }

    #[test]
    fn head_object_is_authorized_by_get_object() {
        let caps = parse(
            "aws:\n  mode: keys\n  services:\n    - service: s3\n      actions: [HeadObject, HeadBucket]\n",
        );
        let actions: Vec<String> = statements(caps.session_policy())
            .iter()
            .flat_map(|s| s["Action"].as_array().cloned().unwrap_or_default())
            .filter_map(|a| a.as_str().map(str::to_string))
            .collect();
        assert!(actions.contains(&"s3:GetObject".to_string()), "{actions:?}");
        assert!(
            actions.contains(&"s3:ListBucket".to_string()),
            "{actions:?}"
        );
        assert!(!actions.iter().any(|a| a.contains("Head")), "{actions:?}");
    }

    #[test]
    fn rejects_bad_hosts() {
        for host in ["", "a.*.com", "ex*.com", "host:port"] {
            let caps = Capabilities {
                network: NetworkCapabilities {
                    allow: vec![HostRule {
                        host: host.to_string(),
                        methods: vec![],
                    }],
                    ..Default::default()
                },
                ..Default::default()
            };
            assert!(caps.validate().is_err(), "{host:?}");
        }
    }

    #[test]
    fn checks_aws_actions_and_resources() {
        let caps = parse(SAMPLE);
        assert!(caps.allows_aws("s3", "GetObject", "arn:aws:s3:::reports/2026/q3.csv"));
        assert!(caps.allows_aws("s3", "listobjects", "arn:aws:s3:::reports"));
        assert!(!caps.allows_aws("s3", "PutObject", "arn:aws:s3:::reports/x"));
        assert!(!caps.allows_aws("s3", "GetObject", "arn:aws:s3:::reports-private/x"));
        assert!(!caps.allows_aws("sqs", "GetObject", "arn:aws:s3:::reports/x"));
    }

    #[test]
    fn builds_session_policy() {
        let policy: Value = serde_json::from_str(&parse(SAMPLE).session_policy().unwrap()).unwrap();
        let statement = &policy["Statement"][0];
        assert_eq!(
            statement["Action"],
            json!(["s3:GetObject", "s3:ListBucket"])
        );
        assert_eq!(statement["Resource"][1], "arn:aws:s3:::reports/*");
    }

    #[test]
    fn role_minutes_and_regions_come_through_validated() {
        let caps = parse(
            r#"
aws:
  mode: proxy
  role: " arn:aws:iam::123456789012:role/nandi-agents "
  sessionMinutes: 30
  regions: [US-East-1]
  services:
    - service: ec2
      actions: ["Describe*"]
"#,
        );
        let aws = caps.aws.as_ref().unwrap();
        assert_eq!(
            aws.role.as_deref(),
            Some("arn:aws:iam::123456789012:role/nandi-agents")
        );
        assert_eq!(aws.session_minutes, Some(30));
        assert_eq!(aws.regions, ["us-east-1"]);
        assert!(!aws.allow_changes);

        // The regions limit the session policy too
        let policy: Value = serde_json::from_str(&caps.session_policy().unwrap()).unwrap();
        assert_eq!(
            policy["Statement"][0]["Condition"],
            json!({ "StringEquals": { "aws:RequestedRegion": ["us-east-1"] } })
        );
        // Without regions there is no condition
        let plain: Value = serde_json::from_str(&parse(SAMPLE).session_policy().unwrap()).unwrap();
        assert!(plain["Statement"][0].get("Condition").is_none());

        for bad in [
            "role: not-an-arn",
            "sessionMinutes: 90",
            "regions: [nowhere]",
        ] {
            let yaml = format!(
                "aws:
  {bad}
  services: []
"
            );
            let parsed = serde_yaml::from_str::<Capabilities>(&yaml).unwrap();
            assert!(parsed.validate().is_err(), "{bad}");
        }
    }

    const MIXED: &str = r#"
aws:
  mode: keys
  services:
    - service: s3
      actions: [GetObject, PutObject, ListObjects, DeleteObject]
    - service: ec2
      actions: ["*"]
    - service: ssm
      actions: ["Get*"]
    - service: iam
      actions: ["*"]
    - service: logs
      actions: [StartQuery, PutLogEvents]
"#;

    fn statements(policy: Option<String>) -> Vec<Value> {
        let policy: Value = serde_json::from_str(&policy.unwrap()).unwrap();
        policy["Statement"].as_array().unwrap().clone()
    }

    fn allowed(statements: &[Value]) -> Vec<String> {
        statements
            .iter()
            .filter(|s| s["Effect"] == "Allow")
            .flat_map(|s| s["Action"].as_array().unwrap().clone())
            .map(|a| a.as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn keys_policy_without_allow_changes_has_no_change_actions() {
        let caps = parse(MIXED);
        let statements = statements(caps.container_session_policy());
        let allowed = allowed(&statements);
        // Reads stay
        for read in ["s3:GetObject", "s3:ListBucket", "logs:StartQuery"] {
            assert!(allowed.iter().any(|a| a == read), "{read} in {allowed:?}");
        }
        // The `*` grant becomes reading patterns only
        for read in ["ec2:Describe*", "ec2:Get*", "ec2:List*"] {
            assert!(allowed.iter().any(|a| a == read), "{read} in {allowed:?}");
        }
        // Changes and always-change services are gone
        for change in [
            "s3:PutObject",
            "s3:DeleteObject",
            "logs:PutLogEvents",
            "ec2:*",
        ] {
            assert!(
                !allowed.iter().any(|a| a == change),
                "{change} in {allowed:?}"
            );
        }
        assert!(
            allowed.iter().all(|a| !a.starts_with("iam:")),
            "{allowed:?}"
        );
        // Reading wildcards that reach secrets are denied
        let deny = statements.last().unwrap();
        assert_eq!(deny["Effect"], "Deny");
        let denied = deny["Action"].as_array().unwrap();
        assert!(denied.contains(&json!("ssm:GetParameter*")));
        assert!(denied.contains(&json!("secretsmanager:GetSecretValue")));
    }

    #[test]
    fn allow_changes_leaves_the_policy_unchanged() {
        let caps = parse(&MIXED.replace(
            "mode: keys",
            "mode: keys
  allowChanges: true",
        ));
        assert!(caps.aws.as_ref().unwrap().allow_changes);
        assert_eq!(caps.container_session_policy(), caps.session_policy());
        let allowed = allowed(&statements(caps.container_session_policy()));
        assert!(allowed.iter().any(|a| a == "s3:PutObject"));
        assert!(allowed.iter().any(|a| a == "ec2:*"));
        // Without it, the same grants lose their changing actions
        let reading = parse(SAMPLE);
        assert!(reading.container_session_policy().unwrap().contains("Deny"));
    }

    #[test]
    fn read_only_policy_is_none_when_nothing_reads() {
        let caps = parse(
            r#"
aws:
  mode: keys
  services:
    - service: s3
      actions: [PutObject]
"#,
        );
        assert!(caps.session_policy().is_some());
        assert!(caps.container_session_policy().is_none());
    }

    #[test]
    fn classifies_aws_actions() {
        use AwsActionKind::{Change, Read};
        for (service, action, kind) in [
            ("ec2", "DescribeInstances", Read),
            ("s3", "getobject", Read),
            ("s3", "ListObjectsV2", Read),
            ("dynamodb", "BatchGetItem", Read),
            ("dynamodb", "Query", Read),
            ("athena", "Select", Read),
            ("logs", "StartQuery", Read),
            ("logs", "StopQuery", Read),
            ("ec2", "TerminateInstances", Change),
            ("s3", "PutObject", Change),
            ("batch", "UnknownVerb", Change),
            ("sts", "GetCallerIdentity", Change),
            ("iam", "ListUsers", Change),
            ("kms", "Decrypt", Change),
            ("secretsmanager", "GetSecretValue", Change),
            ("secretsmanager", "ListSecrets", Read),
            ("ssm", "GetParameters", Change),
            ("ssm", "DescribeParameters", Read),
            ("ecr", "GetAuthorizationToken", Change),
            ("cognito-identity", "GetCredentialsForIdentity", Change),
            ("s3", "GetSessionToken", Change),
        ] {
            assert_eq!(aws_action_kind(service, action), kind, "{service}:{action}");
        }
    }

    #[test]
    fn region_limits_skip_global_services() {
        let caps = parse(
            r#"
aws:
  mode: keys
  allowChanges: true
  regions: [eu-west-1]
  services:
    - service: ec2
      actions: [DescribeInstances]
    - service: ce
      actions: [GetCostAndUsage]
    - service: iam
      actions: [GetRole]
    - service: s3
      actions: [ListAllMyBuckets, GetObject]
"#,
        );
        let statements = statements(caps.session_policy());
        let limited = |action: &str| -> Option<bool> {
            statements
                .iter()
                .find(|s| {
                    s["Action"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|a| a.as_str() == Some(action))
                })
                .map(|s| s.get("Condition").is_some())
        };
        assert_eq!(limited("ec2:DescribeInstances"), Some(true));
        assert_eq!(limited("s3:GetObject"), Some(true));
        assert_eq!(limited("ce:GetCostAndUsage"), Some(false));
        assert_eq!(limited("iam:GetRole"), Some(false));
        assert_eq!(limited("s3:ListAllMyBuckets"), Some(false));

        // A wildcard that reaches ListAllMyBuckets gets it without the limit
        let wild = parse(
            r#"
aws:
  mode: keys
  regions: [eu-west-1]
  services:
    - service: s3
      actions: ["List*"]
"#,
        );
        let wild_statements = self::statements(wild.container_session_policy());
        let global = wild_statements
            .iter()
            .find(|s| s["Action"] == json!(["s3:ListAllMyBuckets"]))
            .unwrap();
        assert!(global.get("Condition").is_none());
    }

    #[test]
    fn packs_bring_no_company_identity() {
        let caps = parse(
            r#"
aws:
  mode: proxy
  profile: corp-prod
  role: arn:aws:iam::123456789012:role/nandi-agents
  regions: [us-east-1]
  services:
    - service: ec2
      actions: [DescribeInstances]
"#,
        );
        let stripped = caps.clone().without_company_identity();
        let aws = stripped.aws.as_ref().unwrap();
        assert_eq!((aws.profile.as_deref(), aws.role.as_deref()), (None, None));
        // The rest of the grant stays
        assert_eq!(aws.regions, ["us-east-1"]);
        assert_eq!(aws.services, caps.aws.unwrap().services);
        assert_eq!(
            Capabilities::default().without_company_identity(),
            Capabilities::default()
        );
    }

    #[test]
    fn globs_like_iam() {
        assert!(glob_match("arn:aws:s3:::b/*", "arn:aws:s3:::b/a/c"));
        assert!(glob_match("*", ""));
        assert!(glob_match("a*b*c", "a-b-b-c"));
        assert!(!glob_match("a*b", "a-b-c"));
        assert!(!glob_match("abc", "abcd"));
        assert!(!glob_match("ab*ba", "aba"));
    }
}
