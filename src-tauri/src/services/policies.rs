//! Policies applied to an agent's run config.
//!
//! `RepoStore::skill` sends every `SkillConfig` through [`narrow`], so the
//! orchestrator (tools, approvals), the egress proxy (network, AWS) and the
//! runtime container (shared folders) all see what the agent may do once
//! every applying policy in `.nandi/policies/` has narrowed its agent.md
//! (`domain::policy`). A broken policy that may cover the agent, or a model
//! a policy refuses, stops it: `skill` returns the reason.
//!
//! Policies are read from disk on every `skill`, so an edit applies to the
//! next model call; the file watcher reports changes ([`check_file`]).

use serde::Serialize;
use specta::Type;

use crate::services::agents::SkillConfig;
use crate::services::connectors::folders::{Access, SharedFolder};
use crate::services::domain::capability as domain_caps;
use crate::services::domain::policy::{
    Effective, FileMode, FolderRequest, Outcome, Policy, PolicySet, PolicySummary, Request, Subject,
};
use crate::services::domain::Agent;
use crate::services::egress::capabilities::{
    AwsCapabilities, AwsMode, AwsServiceGrant, Capabilities, HostRule, NetworkCapabilities,
};
use crate::services::repo_store::RepoStore;

/// `skill`, narrowed by `policies` for `agent`
pub fn narrow(
    agent: &Agent,
    skill: SkillConfig,
    policies: &PolicySet,
) -> Result<SkillConfig, String> {
    let effective = evaluate(agent, &skill, policies)?;
    Ok(apply(skill, &effective))
}

/// What `policies` leave `agent`, or why it can't run
fn evaluate(agent: &Agent, skill: &SkillConfig, policies: &PolicySet) -> Result<Effective, String> {
    let request = request(agent, skill);
    let tags = agent.tags();
    let subject = Subject {
        agent: &skill.id,
        tags: &tags,
    };
    let effective = policies.effective(&request, &subject)?;
    // A coding agent's model is its CLI's (`runtime_config.model`); the
    // gateway checks those
    let model = effective.allows_model(&skill.model);
    if let (true, Err(by)) = (agent.runtime().is_native(), model) {
        return Err(format!(
            "The policy '{by}' doesn't allow the model {} for agent '{}'",
            skill.model, skill.id
        ));
    }
    Ok(effective)
}

/// Whether the policies over agent `id` leave it every one of `hosts`
/// whole, so a person may be asked to allow them (a site its browser wants,
/// `pilots::sites`). A policy's network ceiling is never asked past.
pub fn admits_hosts(store: &RepoStore, id: &str, hosts: &[String]) -> bool {
    let (Ok((agent, skill)), Ok(policies)) = (store.declared_skill(id), store.policies()) else {
        return false;
    };
    let wanted: Vec<domain_caps::HostRule> = hosts
        .iter()
        .map(|host| domain_caps::HostRule {
            host: host.clone(),
            methods: Vec::new(),
        })
        .collect();
    let mut request = request(&agent, &skill);
    request.network = wanted.clone();
    let tags = agent.tags();
    let subject = Subject {
        agent: &skill.id,
        tags: &tags,
    };
    policies
        .effective(&request, &subject)
        .is_ok_and(|effective| effective.network == wanted)
}

/// Whether the policies over agent `id` let it write shared folder
/// `folder` (a `files` rule may keep it read-only), so a card never offers
/// a write a policy would refuse (`folder_writes`)
pub fn admits_folder_write(store: &RepoStore, id: &str, folder: &str) -> bool {
    let (Ok((agent, skill)), Ok(policies)) = (store.declared_skill(id), store.policies()) else {
        return false;
    };
    let mut request = request(&agent, &skill);
    let Some(wanted) = request.folders.iter_mut().find(|f| f.id == folder) else {
        return false;
    };
    wanted.mode = FileMode::Write;
    let tags = agent.tags();
    let subject = Subject {
        agent: &skill.id,
        tags: &tags,
    };
    policies
        .effective(&request, &subject)
        .is_ok_and(|effective| {
            effective
                .folders
                .iter()
                .any(|f| f.id == folder && f.mode == FileMode::Write)
        })
}

/// The most browsing that isn't agent `id`'s own may reach under the
/// policies over `id`, whatever its own list says (`*` when none has a
/// network ceiling). My Nandi browser's window: the person browses as
/// Nandi, and only Nandi's policies can block a site.
pub fn network_ceiling(store: &RepoStore, id: &str) -> Result<Capabilities, String> {
    let (agent, skill) = store.declared_skill(id)?;
    let policies = store.policies()?;
    let tags = agent.tags();
    let subject = Subject {
        agent: &skill.id,
        tags: &tags,
    };
    let hosts = policies.network_ceiling(&request(&agent, &skill), &subject)?;
    Ok(Capabilities {
        aws: None,
        network: NetworkCapabilities {
            allow: hosts
                .into_iter()
                .map(|rule| HostRule {
                    host: rule.host,
                    methods: rule.methods,
                })
                .collect(),
            ..Default::default()
        },
    })
}

/// The policies over one agent, for its Permissions panel
#[derive(Debug, Clone, Default, PartialEq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AgentPolicies {
    /// The policies that apply, by id
    pub policies: Vec<String>,
    /// Why the agent can't run (a broken policy, a refused model)
    pub blocked: Option<String>,
    /// What each policy changed
    pub changes: Vec<PolicyChange>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PolicyChange {
    /// `tool shell`, `folder reports`, `host api.github.com`, ...
    pub item: String,
    pub outcome: ChangeOutcome,
    /// For `narrowed`: what's left (`read only`, `api.github.com`)
    pub detail: Option<String>,
    /// The policy's id
    pub by: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ChangeOutcome {
    Removed,
    Narrowed,
    MustAsk,
    OnHost,
}

/// The policies over `agent` and what they change from what its own files
/// ask for
pub fn view(agent: &Agent, skill: &SkillConfig, policies: &PolicySet) -> AgentPolicies {
    match evaluate(agent, skill, policies) {
        Err(blocked) => AgentPolicies {
            blocked: Some(blocked),
            ..AgentPolicies::default()
        },
        Ok(effective) => AgentPolicies {
            policies: effective.policies,
            blocked: None,
            changes: effective
                .changes
                .into_iter()
                .map(|change| {
                    let (outcome, detail) = match change.outcome {
                        Outcome::Removed => (ChangeOutcome::Removed, None),
                        Outcome::Narrowed(left) => (ChangeOutcome::Narrowed, Some(left)),
                        Outcome::MustAsk => (ChangeOutcome::MustAsk, None),
                        Outcome::OnHost => (ChangeOutcome::OnHost, None),
                    };
                    PolicyChange {
                        item: change.item,
                        outcome,
                        detail,
                        by: change.by,
                    }
                })
                .collect(),
        },
    }
}

/// Records a call a policy refused in the decisions file, decided by the
/// policy that refused it. `item` is as in [`PolicyChange::item`] (`tool
/// shell`, `pilot browser`); `call_id` is the tool call it refused.
pub fn record_refused(store: &RepoStore, agent_id: &str, call_id: &str, item: &str) {
    let by = agent_policies(store, agent_id)
        .ok()
        .and_then(|view| view.changes.into_iter().find(|c| c.item == item))
        .map_or_else(
            || "a policy".to_string(),
            |change| format!("policy {}", change.by),
        );
    crate::services::inbox::audit::record_in(
        &store.repos().decisions,
        crate::services::inbox::audit::Decided::new(REFUSED_KIND, call_id, "refused")
            .subject(format!("{agent_id}: {item}"))
            .by(by),
    );
}

/// The decisions file's kind for a call a policy refused
pub const REFUSED_KIND: &str = "policy";

/// [`view`] for agent `id` in `store`
pub fn agent_policies(store: &RepoStore, id: &str) -> Result<AgentPolicies, String> {
    let (agent, skill) = store.declared_skill(id)?;
    Ok(view(&agent, &skill, &store.policies()?))
}

/// Every policy in `.nandi/policies/`, broken ones included, sorted by id
pub fn list(store: &RepoStore) -> Result<Vec<PolicySummary>, String> {
    store
        .repos()
        .policies
        .list()
        .map_err(|e| format!("Couldn't read the policies: {e}"))
}

/// What `.nandi/policies/<id>.md` holds after it changed on disk
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyFile {
    /// It parses, and applies from the next model call
    Valid,
    Removed,
    /// It doesn't parse (or read), so it blocks the agents it may cover
    Invalid(String),
}

/// Checks policy `id` as it is on disk now
pub fn check_file(store: &RepoStore, id: &str) -> PolicyFile {
    match store.repos().policies.read(id) {
        Ok(None) => PolicyFile::Removed,
        Ok(Some(text)) => match Policy::parse(id, &text) {
            Ok(_) => PolicyFile::Valid,
            Err(e) => PolicyFile::Invalid(e.to_string()),
        },
        Err(e) => PolicyFile::Invalid(e.to_string()),
    }
}

/// What the agent's agent.md asks for, as the policy evaluator reads it
fn request(agent: &Agent, skill: &SkillConfig) -> Request {
    let capabilities = agent.capabilities();
    Request {
        allowed_tools: skill.allowed_tools.clone(),
        approval: skill.requires_approval.clone(),
        network: capabilities.network().allow.clone(),
        aws: capabilities.aws().cloned(),
        model: Some(skill.model.clone()),
        folders: skill
            .folders
            .iter()
            .map(|folder| FolderRequest {
                id: folder.id.clone(),
                path: crate::services::connectors::expand_home(&folder.path)
                    .display()
                    .to_string(),
                mode: match folder.access {
                    Access::Read => FileMode::Read,
                    Access::Write => FileMode::Write,
                },
            })
            .collect(),
        connectors: skill.connectors.clone(),
        pilots: skill.pilots.clone(),
        home: dirs::home_dir().map(|home| home.display().to_string()),
    }
}

fn apply(mut skill: SkillConfig, effective: &Effective) -> SkillConfig {
    skill.allowed_tools = effective.allowed_tools.clone();
    skill.denied_tools = effective.denied_tools.keys().cloned().collect();
    skill.requires_approval = effective.approval.clone();
    skill.capabilities = Capabilities {
        aws: effective.aws.as_ref().map(aws),
        network: NetworkCapabilities {
            allow: effective
                .network
                .iter()
                .map(|rule| HostRule {
                    host: rule.host.clone(),
                    methods: rule.methods.clone(),
                })
                .collect(),
            // What every policy allows limits each request, ports included
            ceilings: effective
                .network_ceilings
                .iter()
                .map(|ceiling| {
                    ceiling
                        .iter()
                        .map(|rule| HostRule {
                            host: rule.host.clone(),
                            methods: rule.methods.clone(),
                        })
                        .collect()
                })
                .collect(),
        },
    };
    skill.folders = skill
        .folders
        .into_iter()
        .filter_map(|folder| {
            let allowed = effective.folders.iter().find(|f| f.id == folder.id)?;
            Some(SharedFolder {
                access: match allowed.mode {
                    FileMode::Read => Access::Read,
                    FileMode::Write => folder.access,
                },
                ..folder
            })
        })
        .collect();
    skill.connectors = effective.connectors.clone();
    skill.connectors_on_host = effective.connectors_on_host.clone();
    skill.pilots = effective.pilots.clone();
    skill.browser_refusals = effective.browser_refusals.clone();
    skill.policies = effective.policies.clone();
    skill.model_rules = effective.model_rules.clone();
    skill.connector_forbid = effective.connector_forbid.clone();
    skill.connector_ask = effective.connector_ask.clone();
    skill
}

fn aws(policy: &domain_caps::AwsPolicy) -> AwsCapabilities {
    AwsCapabilities {
        mode: match policy.mode {
            domain_caps::AwsMode::Proxy => AwsMode::Proxy,
            domain_caps::AwsMode::Keys => AwsMode::Keys,
        },
        services: policy
            .services
            .iter()
            .map(|grant| AwsServiceGrant {
                service: grant.service.clone(),
                actions: grant.actions.clone(),
                resources: grant.resources.clone(),
            })
            .collect(),
        profile: policy.profile.clone(),
        role: policy.role.clone(),
        session_minutes: policy.session_minutes,
        regions: policy.regions.clone(),
        allow_changes: policy.allow_changes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::domain::{AgentId, ModelRef};
    use std::path::PathBuf;

    fn agent(frontmatter: &str) -> Agent {
        Agent::from_agent_md(
            AgentId::parse("writer").unwrap(),
            &format!("---\nname: Writer\n{frontmatter}---\n\nYou write.\n"),
        )
        .unwrap()
    }

    fn skill_for(agent: &Agent) -> SkillConfig {
        let default = ModelRef::parse("claude:claude-sonnet-5").unwrap();
        SkillConfig {
            folders: vec![
                SharedFolder {
                    id: "reports".into(),
                    path: "/data/reports".into(),
                    access: Access::Write,
                },
                SharedFolder {
                    id: "photos".into(),
                    path: "/media/photos".into(),
                    access: Access::Read,
                },
            ],
            ..SkillConfig::from_agent(agent, PathBuf::from("/agents/writer"), &default)
        }
    }

    fn set(policies: &[(&str, &str)]) -> PolicySet {
        PolicySet::parse(policies.iter().copied())
    }

    /// Approvals follow what crosses the sandbox boundary (owner,
    /// 2027-01-01): each row is a call and whether it waits for the person
    #[test]
    fn approvals_follow_what_crosses_the_sandbox() {
        use crate::services::a2a::tool::{ToolGate, NAME as DELEGATE};
        use crate::services::folder_writes::{self, Earlier, Gate};
        use crate::services::pilots::browser::{self, Action};

        let plain = agent("");
        let skill = narrow(&plain, skill_for(&plain), &PolicySet::default()).unwrap();
        // The delegation gate as `a2a::tool::policy` builds it
        let delegation = ToolGate {
            offered: true,
            requires_approval: plain
                .capabilities()
                .tools()
                .declared_approvals()
                .is_none_or(|tools| tools.iter().any(|t| t == DELEGATE)),
        };
        let folder_write =
            |access: Access| folder_writes::gate(access, Earlier::default(), || true, || false);
        let rows: Vec<(&str, bool, bool)> = vec![
            // Runs without asking: inside the agent's own container
            ("shell command", skill.needs_approval("shell"), false),
            (
                "write in the work folder",
                skill.needs_approval("write_file"),
                false,
            ),
            ("read a file", skill.needs_approval("read_file"), false),
            ("list a folder", skill.needs_approval("list_dir"), false),
            (
                "write a folder shared writable",
                folder_write(Access::Write) != Gate::NotGated,
                false,
            ),
            // Still asks: crosses the boundary
            (
                "write a folder shared read-only",
                folder_write(Access::Read) == Gate::Ask,
                true,
            ),
            (
                "hand work to another agent",
                delegation.asks(DELEGATE, false, false, false),
                true,
            ),
            (
                "browser submit",
                browser::needs_approval(Action::Submit, None),
                true,
            ),
            (
                "browser pay",
                browser::needs_approval(Action::Pay, None),
                true,
            ),
            (
                "browser types a secret",
                browser::needs_approval(Action::Secret, None),
                true,
            ),
            (
                "browser upload",
                browser::needs_approval(Action::Upload, None),
                true,
            ),
        ];
        for (row, asks, expected) in rows {
            assert_eq!(asks, expected, "{row}");
        }

        // A company policy that asks first still wins over the new default
        let strict = set(&[(
            "ask-all",
            "---\napplies_to: ['*']\ntools: { ask: [shell, write_file, read_file, list_dir] }\n---\n",
        )]);
        let asked = narrow(&plain, skill_for(&plain), &strict).unwrap();
        for tool in ["shell", "write_file", "read_file", "list_dir"] {
            assert!(asked.needs_approval(tool), "the policy asks for {tool}");
        }

        // So does the person's own choice in the editor (agent.md)
        let chosen = agent("requires_approval: [shell]\n");
        let mine = narrow(&chosen, skill_for(&chosen), &PolicySet::default()).unwrap();
        assert!(mine.needs_approval("shell"));
        assert!(!mine.needs_approval("write_file"));
        // Listing only other tools keeps delegation from asking, as before
        let quiet = agent("requires_approval: [shell]\n");
        assert!(quiet
            .capabilities()
            .tools()
            .declared_approvals()
            .is_some_and(|tools| !tools.iter().any(|t| t == DELEGATE)));
    }

    #[test]
    fn a_policy_keeping_a_folder_read_only_refuses_the_folder_card() {
        let plain = agent("");
        let policies = set(&[(
            "read-only",
            "---\napplies_to: ['*']\nfiles: [{ folder: reports, mode: read }, { folder: photos, mode: read }]\n---\n",
        )]);
        let skill = narrow(&plain, skill_for(&plain), &policies).unwrap();
        let reports = skill.folders.iter().find(|f| f.id == "reports").unwrap();
        assert_eq!(reports.access, Access::Read, "the policy narrowed it");
        // The card is never offered: the policy doesn't admit the write
        let gate = crate::services::folder_writes::gate(
            reports.access,
            crate::services::folder_writes::Earlier::default(),
            || false,
            || false,
        );
        assert!(matches!(
            gate,
            crate::services::folder_writes::Gate::Refused(_)
        ));
    }

    #[test]
    fn no_policies_leave_agent_md_as_it_is() {
        let agent = agent("network: { allow: [{ host: api.github.com }] }\n");
        let skill = skill_for(&agent);
        let narrowed = narrow(&agent, skill.clone(), &PolicySet::default()).unwrap();
        assert_eq!(narrowed, skill);
    }

    #[test]
    fn policies_narrow_tools_network_and_folders() {
        let agent =
            agent("network: { allow: [{ host: '*.github.com' }, { host: example.com }] }\n");
        let policies = set(&[(
            "safe",
            "---\napplies_to: [agent:writer]\ntools: { deny: [shell], ask: [read_file] }\n\
             network: { allow: [{ host: api.github.com }] }\nfiles: [{ path: /data, mode: read }]\n---\n",
        )]);
        let skill = narrow(&agent, skill_for(&agent), &policies).unwrap();
        assert!(!skill.allows_tool("shell"));
        assert!(skill.allows_tool("write_file"));
        assert!(skill.needs_approval("read_file"));
        let hosts: Vec<&str> = skill
            .capabilities
            .network
            .allow
            .iter()
            .map(|r| r.host.as_str())
            .collect();
        assert_eq!(hosts, ["api.github.com"]);
        assert_eq!(skill.folders.len(), 1, "photos isn't under /data");
        assert_eq!(skill.folders[0].access, Access::Read);
        assert_eq!(skill.policies, ["safe"]);
    }

    #[test]
    fn the_view_says_what_each_policy_changed_or_why_it_is_blocked() {
        let agent = agent("network: { allow: [{ host: example.com }] }\n");
        let policies = set(&[(
            "safe",
            "---\napplies_to: ['*']\ntools: { deny: [shell], ask: [read_file] }\n\
             network: { allow: [{ host: api.github.com }] }\n---\n",
        )]);
        let shown = view(&agent, &skill_for(&agent), &policies);
        assert_eq!(shown.policies, ["safe"]);
        assert!(shown.blocked.is_none());
        let outcome = |item: &str| {
            shown
                .changes
                .iter()
                .find(|c| c.item == item)
                .map(|c| (c.outcome, c.by.clone()))
        };
        assert_eq!(
            outcome("tool shell"),
            Some((ChangeOutcome::Removed, "safe".into()))
        );
        assert_eq!(
            outcome("tool read_file"),
            Some((ChangeOutcome::MustAsk, "safe".into()))
        );
        assert_eq!(
            outcome("host example.com"),
            Some((ChangeOutcome::Removed, "safe".into()))
        );

        let broken = set(&[("oops", "---\napplies_to: ['*']\ntools: { nope: 1 }\n---\n")]);
        let blocked = view(&agent, &skill_for(&agent), &broken);
        assert!(blocked.blocked.unwrap().contains("'oops'"));
        assert!(blocked.changes.is_empty());
    }

    #[test]
    fn tags_in_agent_md_select_policies() {
        let tagged = agent("tags: [finance]\n");
        let untagged = agent("");
        let policies = set(&[(
            "finance",
            "---\napplies_to: [tag:finance]\ntools: { deny: [shell] }\n---\n",
        )]);
        let skill = narrow(&tagged, skill_for(&tagged), &policies).unwrap();
        assert!(!skill.allows_tool("shell"));
        let skill = narrow(&untagged, skill_for(&untagged), &policies).unwrap();
        assert!(skill.allows_tool("shell"));
    }

    #[test]
    fn a_refused_model_or_a_broken_policy_stops_the_agent() {
        let agent = agent("");
        let only_gpt = set(&[(
            "gpt-only",
            "---\napplies_to: ['*']\nmodels: { allow: ['gpt:*'] }\n---\n",
        )]);
        let error = narrow(&agent, skill_for(&agent), &only_gpt).unwrap_err();
        assert!(error.contains("'gpt-only'"), "{error}");

        let broken = set(&[("oops", "---\napplies_to: ['*']\ntools: { nope: 1 }\n---\n")]);
        let error = narrow(&agent, skill_for(&agent), &broken).unwrap_err();
        assert!(error.contains("'oops'"), "{error}");
    }
}
