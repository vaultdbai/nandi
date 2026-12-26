//! An agent's delegation settings, kept in its agent.md (the gold copy):
//!
//! ```yaml
//! accepts_delegation: true          # inbound (CapabilitySet)
//! max_delegation_concurrent: 2
//! delegation_outbound: true         # may call `delegate_to_agent`
//! delegation_allowed_targets: [papers]  # hands work to these without asking
//! delegation_overrides:             # per-capability inbound exceptions
//!   summarize-paper: allow
//!   translate: deny
//! ```
//!
//! `delegation_outbound`, `delegation_allowed_targets` and
//! `delegation_overrides` are frontmatter keys the domain keeps as unknown
//! keys (written back unchanged), so this
//! module reads and writes them through the agent.md text. Listing
//! `delegate_to_agent` in `allowed-tools` also allows outbound calls.
//!
//! Overrides, per capability: `allow` takes the capability's tasks even
//! when `accepts_delegation` is off (an explicit `deny` trust rule still
//! wins); `deny` rejects them; `ask` defers to the agent's setting.
//!
//! `delegation_allowed_targets` is the user's standing yes ("Always allow
//! handing work to X"): a call of this agent to a listed local agent runs
//! without the approval card, except in an unattended run (`tool`).
//! [`covered_target`] decides which agent a call hands work to.

use std::collections::BTreeMap;
use std::time::SystemTime;

use serde_json::Value;

use serde_yaml::{Mapping, Value as Yaml};

use super::children::ChatChoice;
use super::{AgentDelegationSettings, DelegationOverride};
use crate::model::STUDIO_AGENT_ID;
use crate::services::domain::agent::split_frontmatter;
use crate::services::domain::capability::DELEGATION_TOOL;
use crate::services::domain::{Agent, AgentId};
use crate::services::gateway::GATEWAY_AGENT_ID;
use crate::services::trust::TrustPolicy;

pub const OUTBOUND_KEY: &str = "delegation_outbound";
pub const OVERRIDES_KEY: &str = "delegation_overrides";
pub const ALLOWED_TARGETS_KEY: &str = "delegation_allowed_targets";
const ALLOWED_TOOLS_KEY: &str = "allowed-tools";

/// The agent.md frontmatter as YAML (empty if it has none).
fn frontmatter(agent: &Agent) -> Mapping {
    let md = agent.to_agent_md();
    split_frontmatter(&md)
        .ok()
        .and_then(|(yaml, _)| yaml)
        .and_then(|yaml| serde_yaml::from_str::<Mapping>(yaml).ok())
        .unwrap_or_default()
}

/// Whether the agent may call `delegate_to_agent`.
pub fn outbound_allowed(agent: &Agent) -> bool {
    let listed = agent
        .capabilities()
        .tools()
        .allowed()
        .is_some_and(|tools| tools.iter().any(|t| t == DELEGATION_TOOL));
    listed || outbound_key(&frontmatter(agent))
}

fn outbound_key(fm: &Mapping) -> bool {
    fm.get(OUTBOUND_KEY)
        .and_then(Yaml::as_bool)
        .unwrap_or(false)
}

/// The agents this one hands work to without asking, as agent.md lists
/// them (unchecked: a hand-edited file may hold anything, so a grant is
/// only used through [`covered_target`] and a local-agent check).
pub fn allowed_targets(agent: &Agent) -> Vec<String> {
    allowed_targets_of(&frontmatter(agent))
}

fn allowed_targets_of(fm: &Mapping) -> Vec<String> {
    let Some(Yaml::Sequence(targets)) = fm.get(ALLOWED_TARGETS_KEY) else {
        return Vec::new();
    };
    targets
        .iter()
        .filter_map(Yaml::as_str)
        .map(str::to_string)
        .collect()
}

/// Whether `target` may be listed: a bare local agent ID, never a card on
/// another instance, Studio or the gateway.
pub fn check_target(target: &str) -> Result<(), String> {
    if target.contains('/') {
        return Err(format!(
            "'{target}' isn't one of your agents: only your own agents can be allowed"
        ));
    }
    if target == STUDIO_AGENT_ID || target == GATEWAY_AGENT_ID {
        return Err(format!("'{target}' can't be allowed"));
    }
    AgentId::parse(target).map_err(|e| e.to_string())?;
    Ok(())
}

/// The agent a `delegate_to_agent` call names: its `target`, or, when
/// `chat` names a chat, that chat's agent (`chat_agent`, which the caller
/// looks up) with any `target` equal to it. Pure: `None` when no agent is
/// named, or a `target` disagrees with the chat's agent (the call itself
/// is refused then).
pub fn handed_to<'a>(args: &'a Value, chat_agent: Option<&'a str>) -> Option<&'a str> {
    let target = args
        .get("target")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty());
    match ChatChoice::of(args) {
        ChatChoice::Chat(_) => {
            let chat_agent = chat_agent?;
            target.is_none_or(|t| t == chat_agent).then_some(chat_agent)
        }
        ChatChoice::Latest | ChatChoice::New => target,
    }
}

/// The agent a call hands work to, when agent.md's list `allowed` covers
/// it: [`handed_to`] a bare local ID that is listed. Pure: `None` when
/// nothing is named, the target is a card (`<instance>/<agent>`), Studio
/// or the gateway, or it isn't listed.
pub fn covered_target(
    allowed: &[String],
    args: &Value,
    chat_agent: Option<&str>,
) -> Option<String> {
    let named = handed_to(args, chat_agent)?;
    (check_target(named).is_ok() && allowed.iter().any(|a| a == named)).then(|| named.to_string())
}

/// Per-capability inbound exceptions, by capability name.
pub fn overrides(agent: &Agent) -> BTreeMap<String, TrustPolicy> {
    overrides_of(&frontmatter(agent))
}

fn overrides_of(fm: &Mapping) -> BTreeMap<String, TrustPolicy> {
    let Some(Yaml::Mapping(map)) = fm.get(OVERRIDES_KEY) else {
        return BTreeMap::new();
    };
    map.iter()
        // Deliberate: agent.md is a hand-edited file. An override that isn't
        // allow, deny or ask is left out, so the capability keeps the
        // agent's own policy
        .filter_map(|(capability, policy)| {
            Some((
                capability.as_str()?.to_string(),
                policy.as_str()?.parse().ok()?,
            ))
        })
        .collect()
}

pub fn read(agent: &Agent) -> AgentDelegationSettings {
    let fm = frontmatter(agent);
    let capabilities = agent.capabilities();
    AgentDelegationSettings {
        allow_outbound: outbound_allowed(agent),
        allowed_targets: allowed_targets_of(&fm),
        accept_inbound: capabilities.accepts_delegation(),
        max_concurrent: capabilities.max_delegation_concurrent(),
        overrides: overrides_of(&fm)
            .into_iter()
            .map(|(capability, policy)| DelegationOverride { capability, policy })
            .collect(),
    }
}

/// The agent with `settings` written into its agent.md. The domain
/// re-validates the result (e.g. `max_concurrent` of 0 is rejected).
pub fn apply(agent: &Agent, settings: &AgentDelegationSettings) -> Result<Agent, String> {
    let md = agent.to_agent_md();
    let (yaml, body) = split_frontmatter(&md)?;
    let mut fm: Mapping = match yaml {
        Some(yaml) if !yaml.trim().is_empty() => {
            serde_yaml::from_str(yaml).map_err(|e| format!("Invalid agent.md: {e}"))?
        }
        _ => Mapping::new(),
    };
    let key = |k: &str| Yaml::String(k.to_string());

    if settings.accept_inbound {
        fm.insert(key("accepts_delegation"), Yaml::Bool(true));
    } else {
        fm.remove("accepts_delegation");
    }
    match settings.max_concurrent {
        Some(max) => {
            fm.insert(
                key("max_delegation_concurrent"),
                Yaml::Number(u64::from(max).into()),
            );
        }
        None => {
            fm.remove("max_delegation_concurrent");
        }
    }
    if settings.allow_outbound {
        fm.insert(key(OUTBOUND_KEY), Yaml::Bool(true));
    } else {
        fm.remove(OUTBOUND_KEY);
    }
    // The standing yes goes with the toggle: no outbound, no grants
    let mut targets: Vec<String> = Vec::new();
    for target in &settings.allowed_targets {
        let target = target.trim();
        check_target(target)?;
        if !targets.iter().any(|t| t == target) {
            targets.push(target.to_string());
        }
    }
    if settings.allow_outbound && !targets.is_empty() {
        fm.insert(
            key(ALLOWED_TARGETS_KEY),
            Yaml::Sequence(targets.iter().map(|t| key(t)).collect()),
        );
    } else {
        fm.remove(ALLOWED_TARGETS_KEY);
    }
    // An explicit tool list must agree with the toggle
    if let Some(Yaml::Sequence(tools)) = fm.get_mut(ALLOWED_TOOLS_KEY) {
        tools.retain(|t| t.as_str() != Some(DELEGATION_TOOL));
        if settings.allow_outbound {
            tools.push(key(DELEGATION_TOOL));
        }
    }

    let mut overrides = Mapping::new();
    for o in &settings.overrides {
        let capability = o.capability.trim();
        if capability.is_empty() || capability.chars().any(char::is_whitespace) {
            return Err(format!("'{capability}' isn't a valid capability name"));
        }
        overrides.insert(key(capability), key(o.policy.as_str()));
    }
    if overrides.is_empty() {
        fm.remove(OVERRIDES_KEY);
    } else {
        fm.insert(key(OVERRIDES_KEY), Yaml::Mapping(overrides));
    }

    let yaml = serde_yaml::to_string(&fm).map_err(|e| e.to_string())?;
    let body = body.trim();
    let md = if body.is_empty() {
        format!("---\n{yaml}---\n")
    } else {
        format!("---\n{yaml}---\n\n{body}\n")
    };
    let instructions = agent.instructions();
    let updated = Agent::from_files(
        agent.id().clone(),
        &md,
        (!instructions.is_empty()).then_some(instructions),
    )
    .map_err(|e| e.to_string())?;
    Ok(updated.with_timestamps(agent.created_at(), SystemTime::now()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::domain::AgentId;
    use serde_json::json;

    fn agent(frontmatter: &str) -> Agent {
        Agent::from_agent_md(
            AgentId::parse("papers").unwrap(),
            &format!("---\nname: Papers\n{frontmatter}---\nFind papers.\n"),
        )
        .unwrap()
    }

    #[test]
    fn defaults_are_off() {
        let settings = read(&agent(""));
        assert_eq!(settings, AgentDelegationSettings::default());
    }

    #[test]
    fn settings_round_trip_through_agent_md() {
        let original = agent("serves: [{name: find-papers}]\ncustom: kept\n");
        let settings = AgentDelegationSettings {
            allow_outbound: true,
            allowed_targets: vec!["reviewer".into()],
            accept_inbound: true,
            max_concurrent: Some(3),
            overrides: vec![DelegationOverride {
                capability: "find-papers".into(),
                policy: TrustPolicy::Allow,
            }],
        };
        let updated = apply(&original, &settings).unwrap();
        assert_eq!(read(&updated), settings);
        assert!(updated.capabilities().accepts_delegation());
        assert_eq!(updated.capabilities().delegation_limit(), 3);
        assert_eq!(updated.agent_body(), "Find papers.");
        let md = updated.to_agent_md();
        assert!(md.contains("custom: kept"), "{md}");
        assert!(md.contains("delegation_outbound: true"), "{md}");
        assert!(md.contains("delegation_allowed_targets"), "{md}");

        let off = apply(&updated, &AgentDelegationSettings::default()).unwrap();
        assert_eq!(read(&off), AgentDelegationSettings::default());
        assert!(!off.to_agent_md().contains("delegation_"));
        assert_eq!(off.capabilities().serves().len(), 1, "serves is kept");
    }

    #[test]
    fn an_explicit_tool_list_follows_the_outbound_toggle() {
        let listed = agent("allowed-tools: [shell, delegate_to_agent]\n");
        assert!(outbound_allowed(&listed));
        let off = apply(&listed, &AgentDelegationSettings::default()).unwrap();
        assert!(!outbound_allowed(&off));
        assert_eq!(off.capabilities().tools().allowed().unwrap(), ["shell"]);
    }

    #[test]
    fn invalid_settings_are_rejected() {
        let base = agent("");
        let zero = AgentDelegationSettings {
            max_concurrent: Some(0),
            ..Default::default()
        };
        assert!(apply(&base, &zero).is_err());
        let bad_name = AgentDelegationSettings {
            overrides: vec![DelegationOverride {
                capability: "two words".into(),
                policy: TrustPolicy::Deny,
            }],
            ..Default::default()
        };
        assert!(apply(&base, &bad_name).is_err());
    }

    #[test]
    fn allowed_targets_round_trip() {
        let original = agent(
            "delegation_outbound: true
",
        );
        let settings = AgentDelegationSettings {
            allow_outbound: true,
            allowed_targets: vec!["reviewer".into(), "papers".into()],
            ..Default::default()
        };
        let updated = apply(&original, &settings).unwrap();
        assert_eq!(allowed_targets(&updated), ["reviewer", "papers"]);
        assert_eq!(read(&updated), settings);
        assert!(updated.to_agent_md().contains("delegation_allowed_targets"));

        // Repeats and padding are tidied; removing one keeps the rest
        let messy = AgentDelegationSettings {
            allowed_targets: vec![" papers ".into(), "papers".into()],
            ..settings.clone()
        };
        let tidy = apply(&updated, &messy).unwrap();
        assert_eq!(allowed_targets(&tidy), ["papers"]);
    }

    #[test]
    fn turning_outbound_off_clears_allowed_targets() {
        let on = apply(
            &agent(""),
            &AgentDelegationSettings {
                allow_outbound: true,
                allowed_targets: vec!["papers".into()],
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(allowed_targets(&on), ["papers"]);

        // A write that still lists targets can't keep them without outbound
        let off = apply(
            &on,
            &AgentDelegationSettings {
                allow_outbound: false,
                allowed_targets: vec!["papers".into()],
                ..Default::default()
            },
        )
        .unwrap();
        assert!(allowed_targets(&off).is_empty());
        assert!(!off.to_agent_md().contains("delegation_allowed_targets"));
        assert!(read(&off).allowed_targets.is_empty());
    }

    #[test]
    fn a_card_id_or_gateway_target_is_rejected() {
        let base = agent("");
        for bad in [
            "other-instance/papers",
            "@studio",
            "gateway",
            "Not An Id",
            "",
            "../x",
        ] {
            let settings = AgentDelegationSettings {
                allow_outbound: true,
                allowed_targets: vec![bad.into()],
                ..Default::default()
            };
            assert!(apply(&base, &settings).is_err(), "{bad:?} was accepted");
        }
    }

    fn allowed(targets: &[&str]) -> Vec<String> {
        targets.iter().map(|t| t.to_string()).collect()
    }

    #[test]
    fn a_listed_bare_target_is_covered() {
        let list = allowed(&["papers"]);
        let call = |args: Value| covered_target(&list, &args, None);
        assert_eq!(call(json!({"target": "papers"})).as_deref(), Some("papers"));
        assert_eq!(
            call(json!({"target": " papers ", "chat": "new"})).as_deref(),
            Some("papers")
        );
    }

    #[test]
    fn an_unlisted_remote_or_missing_target_is_not_covered() {
        let list = allowed(&["papers", "other/papers", "gateway", "@studio"]);
        let call = |args: Value| covered_target(&list, &args, None);
        // Not listed
        assert_eq!(call(json!({"target": "writer"})), None);
        // No target at all: the router picks, so the user's yes doesn't apply
        assert_eq!(call(json!({"capability": "summarize"})), None);
        assert_eq!(call(json!({"target": "  "})), None);
        // A card, even when a hand-edited file lists it
        assert_eq!(call(json!({"target": "other/papers"})), None);
        assert_eq!(call(json!({"target": "gateway"})), None);
        assert_eq!(call(json!({"target": "@studio"})), None);
    }

    #[test]
    fn a_named_chat_is_covered_by_its_own_agent() {
        let list = allowed(&["papers"]);
        let chat = json!({"chat": "child:call-1"});
        // The chat's agent is listed: no target needed
        assert_eq!(
            covered_target(&list, &chat, Some("papers")).as_deref(),
            Some("papers")
        );
        // A target that isn't the chat's agent is refused by the call, and
        // never covered, even when the target itself is listed
        let mismatch = json!({"chat": "child:call-1", "target": "papers"});
        assert_eq!(covered_target(&list, &mismatch, Some("writer")), None);
        let other = allowed(&["writer"]);
        assert_eq!(covered_target(&other, &mismatch, Some("writer")), None);
        // The chat's agent isn't listed, or the chat isn't found
        assert_eq!(covered_target(&other, &chat, Some("papers")), None);
        assert_eq!(covered_target(&list, &chat, None), None);
    }
}
