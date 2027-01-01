//! Access while an agent works: a call to a connector the agent hasn't been
//! granted pauses the run until the person chooses.
//!
//! ```text
//! planned call ─▶ which connectors, read or write? (`need`)
//!   a policy forbids it        ─▶ refused, on the record
//!   granted (or Allow once in this run) ─▶ runs
//!   not yet                    ─▶ access request (an approval, tool `connector_access`)
//!        Allow once            ─▶ this run only
//!        Allow for this agent  ─▶ a grant, saved (default) or on this computer
//!        Don't allow           ─▶ the call fails; not asked again in this run
//! ```
//!
//! A `write_file` into a shared folder the agent may only read asks the
//! same way (family `folder`, `services::folder_writes`): Allow once lets
//! this run write there, Always for this folder saves a grant on
//! `folder__<id>` so the folder mounts read-write from then on. Calls that
//! stay inside the agent's sandbox never come here.
//!
//! A browser pilot opening a site outside the agent's allowed sites asks
//! the same way (family `site`, [`SiteAccess`]): Allow once lets the
//! browser and the egress proxy reach it until the run ends
//! (`pilots::sites`), Always allow writes it into the agent's agent.md
//! (`network.allow`), Don't allow fails the call. Hosts a page needed that
//! the proxy refused ride along in the same card (`SiteAccess::also`), so
//! one yes allows them all. My Nandi browser's window never asks: it is the
//! person's own browsing (`pilots::my_browser`). A tracker on the shipped
//! list is never put on a card: it is refused and recorded in the run
//! (`pilots::trackers`).
//!
//! Grants are read on every call, so a removed grant stops the next call,
//! even mid-run. The request is an ordinary approval row (it survives
//! restarts, appears in the run, the Inbox and the companion, and expires
//! like any approval). Its `args` are an [`AccessRequest`]; the choice made
//! is written back into them, so the run record says who allowed what.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use specta::Type;

use crate::db::{self, ApprovalRow};
use crate::model::ApprovalStatus;
use crate::services::agents::SkillConfig;
use crate::services::domain::grant::{ConnectorGrant, GrantAccess, GrantScope};
use crate::services::domain::policy::connector_rule_matches;
use crate::services::grants::{self, GrantInfo, GrantsChanged};
use crate::services::pilots::{sites, trackers};
use crate::services::repos::agent_locator::{self, Origin};
use crate::services::repos::Repository;
use crate::services::{connectors, email, events, AppState};

/// The synthetic tool of an access request's approval
pub const ACCESS_TOOL: &str = "connector_access";

/// What kind of data a request is about, for the sentence the person reads
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum AccessFamily {
    Email,
    Calendar,
    Files,
    /// An installed connector (an MCP server)
    Connector,
    /// A website a browser pilot wants to open ([`SiteAccess`])
    Site,
    /// A write into a shared folder the agent may only read
    /// (`folder_writes`); its one connector is the folder's grant ID
    Folder,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AccessConnector {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum AccessChoice {
    /// This run only
    AllowOnce,
    /// A grant on this computer only
    AllowLocal,
    /// A grant in the repo's settings.yaml
    AllowSaved,
    Deny,
}

/// An access request's approval arguments
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AccessRequest {
    pub agent: String,
    pub family: AccessFamily,
    pub connectors: Vec<AccessConnector>,
    pub access: GrantAccess,
    /// The tool the agent called
    pub tool: String,
    /// What the connector can do with this access, in the publisher's
    /// plain words (`reads` / `writes` of connector.md), when known
    #[serde(default)]
    pub details: Vec<String>,
    /// A policy asks every time: only Allow once and Don't allow
    #[serde(default)]
    pub ask_every_time: bool,
    /// Set once the person chose
    #[serde(default)]
    pub choice: Option<AccessChoice>,
    #[serde(default)]
    pub decided_by: Option<String>,
    /// For family `site`: the site (no connectors)
    #[serde(default)]
    pub site: Option<SiteAccess>,
    /// For family `email`: the mailboxes the call reaches, by address. The
    /// person can let a grant cover only some of them
    #[serde(default)]
    pub mailboxes: Vec<String>,
    /// For family `email`, once allowed for the agent: the mailboxes its
    /// grant covers (`None`: every mailbox)
    #[serde(default)]
    pub granted_mailboxes: Option<Vec<String>>,
}

/// A website a browser pilot asked to open
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SiteAccess {
    /// As the browser sends it (punycode for an international name)
    pub host: String,
    /// As people read it (decoded)
    pub display: String,
    /// The pilot that asked (`browser`, `browser-headless`)
    pub pilot: String,
    /// Why the agent wants the page, in its words
    #[serde(default)]
    pub reason: Option<String>,
    /// Whether Always allow can save it: the agent is the user's own, not
    /// a read-only pack agent
    #[serde(default)]
    pub can_save: bool,
    /// Set once the person chose: the grant covers its subdomains too
    #[serde(default)]
    pub subdomains: bool,
    /// More hosts the same yes allows: the ones a page needed besides
    /// `host` (`pilots::sites`), as the browser sends them
    #[serde(default)]
    pub also: Vec<String>,
    /// The registrable domain a wildcard yes covers (`example.com` for
    /// `shop.example.com`), as the browser sends it. `None`: no wildcard is
    /// offered (a public suffix, an internal name)
    #[serde(default)]
    pub wildcard: Option<String>,
    /// `wildcard` as people read it (decoded)
    #[serde(default)]
    pub wildcard_display: Option<String>,
    /// For a port on this computer: the port (`host` is `127.0.0.1:<port>`).
    /// The card says "this computer, port 3000" and offers Allow once and
    /// Always allow only: no wildcard, no site name
    #[serde(default)]
    pub local_port: Option<u16>,
}

impl SiteAccess {
    /// Every `network.allow` host a yes to this card adds. With
    /// `subdomains`, the page's own site is allowed as `*.` its registrable
    /// domain. The other hosts it needs (`also`) stay exact: the wildcard
    /// button is about the page's own site.
    pub fn grant_hosts(&self) -> Vec<String> {
        let own = match (&self.wildcard, self.subdomains) {
            (Some(root), true) => {
                let mut hosts = sites::grant_hosts(&self.host, false);
                hosts.extend(sites::grant_hosts(root, true));
                hosts
            }
            _ => sites::grant_hosts(&self.host, self.subdomains),
        };
        own.into_iter()
            .chain(
                self.also
                    .iter()
                    .flat_map(|host| sites::grant_hosts(host, false)),
            )
            .collect()
    }

    /// The card for `site` (and the `more` it needs): everything but who
    /// asked and why
    fn of(
        site: &sites::AskableSite,
        more: &[sites::AskableSite],
        pilot: String,
        reason: Option<String>,
        can_save: bool,
    ) -> Self {
        let root = sites::wildcard_root(&site.host);
        SiteAccess {
            host: site.host.clone(),
            display: site.display.clone(),
            pilot,
            reason,
            can_save,
            subdomains: false,
            also: more.iter().map(|s| s.host.clone()).collect(),
            wildcard: root.as_ref().map(|r| r.host.clone()),
            wildcard_display: root.map(|r| r.display),
            local_port: sites::local_port_of(&site.host),
        }
    }
}

impl SiteAccess {
    /// Takes the wildcard off the card unless the policies' ceiling admits
    /// it: a yes must never be offered what the ceiling would refuse
    fn within_ceiling(mut self, state: &AppState, agent: &str) -> Self {
        if let Some(root) = &self.wildcard {
            let wildcard = format!("*.{root}");
            if !crate::services::policies::admits_hosts(state.store(), agent, &[wildcard]) {
                self.wildcard = None;
                self.wildcard_display = None;
            }
        }
        self
    }
}

/// The first of `ask` and the others the same yes can allow: a port on this
/// computer is asked about on its own card, never together with websites
fn one_card(ask: &[sites::AskableSite]) -> Option<(&sites::AskableSite, Vec<sites::AskableSite>)> {
    let (site, rest) = ask.split_first()?;
    let local = sites::local_port_of(&site.host).is_some();
    let more = rest
        .iter()
        .filter(|other| sites::local_port_of(&other.host).is_some() == local)
        .cloned()
        .collect();
    Some((site, more))
}

/// What one call needs
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Need {
    pub family: AccessFamily,
    pub connectors: Vec<AccessConnector>,
    pub access: GrantAccess,
    pub details: Vec<String>,
    /// Mail: the mailboxes the call reaches, by address
    pub mailboxes: Vec<String>,
    /// Mail: the one mailbox the call names; it needs a grant covering it
    pub mailbox: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Run it, with these connectors (for mail: the mailboxes to read)
    Allowed(Vec<String>),
    /// Pause and ask
    Ask(Box<AccessRequest>),
    /// Refused: the model reads why
    Refused(String),
}

/// The connectors a call reaches and the access it needs; `None` for a
/// call that isn't gated (built-ins, the container's tools)
pub fn need(state: &AppState, tool: &str, args: &Value) -> Option<Need> {
    if email::tool::is_mail_tool(tool) {
        return Some(email::tool::access_need(state, tool, args));
    }
    if let Some(need) = crate::services::workspace::tool::access_need(state, tool, args) {
        return Some(need);
    }
    package_need(state, tool)
}

/// An installed MCP connector's tool (`<id>__<tool>`): read when its
/// connector.md (or `safe_tools`) says so, else write
fn package_need(state: &AppState, tool: &str) -> Option<Need> {
    let manifest = state.store().read(|repo| repo.connectors().clone());
    let declared: Vec<String> = manifest
        .connectors()
        .iter()
        .filter(|c| c.kind == connectors::MCP_KIND)
        .map(|c| c.id.to_string())
        .collect();
    let (id, name) = connectors::parse_prefixed(tool, &declared)?;
    let decl = manifest.get(&id)?;
    let package = state
        .store()
        .repos()
        .connectors
        .load_package(&id)
        .ok()
        .flatten();
    let access = match &package {
        Some(package) => package.tool_access(&name),
        None if connectors::catalog_config_list(decl, "safe_tools").contains(&name) => {
            GrantAccess::Read
        }
        None => GrantAccess::Write,
    };
    let details = package
        .as_ref()
        .map(|p| match access {
            GrantAccess::Read => p.reads.clone(),
            GrantAccess::Write => p.writes.clone(),
        })
        .unwrap_or_default();
    Some(Need {
        family: AccessFamily::Connector,
        connectors: vec![AccessConnector {
            id: id.clone(),
            name: connectors::definition_for(decl).name,
        }],
        access,
        details,
        mailboxes: Vec::new(),
        mailbox: None,
    })
}

/// What the person decided earlier in this run
#[derive(Debug, Default)]
struct RunDecisions {
    /// (connector, access) allowed once
    once: Vec<(String, GrantAccess)>,
    /// (connector, access) refused (or the request expired)
    refused: Vec<(String, GrantAccess)>,
    /// Folder grant IDs allowed in this run, once or always
    folders: Vec<String>,
}

async fn run_decisions(state: &AppState, run_id: &str) -> RunDecisions {
    let run = run_id.to_string();
    let rows = state
        .db()
        .call(move |conn| db::run_approvals_for_tool(conn, &run, ACCESS_TOOL))
        .await
        .unwrap_or_default();
    let mut out = RunDecisions::default();
    for row in rows {
        let Ok(request) = serde_json::from_value::<AccessRequest>(row.args.clone()) else {
            continue;
        };
        let pairs = request
            .connectors
            .iter()
            .map(|c| (c.id.clone(), request.access));
        match (row.status, request.choice) {
            (ApprovalStatus::Approved, _) if request.family == AccessFamily::Folder => out
                .folders
                .extend(request.connectors.iter().map(|c| c.id.clone())),
            (ApprovalStatus::Approved, Some(AccessChoice::AllowOnce)) => out.once.extend(pairs),
            (ApprovalStatus::Rejected | ApprovalStatus::Expired, _) => out.refused.extend(pairs),
            _ => {}
        }
    }
    out
}

/// Policy rules with the policy that set each
type Rules = [(String, String)];

fn policy_hit<'a>(rules: &'a Rules, connector: &str, access: GrantAccess) -> Option<&'a str> {
    rules
        .iter()
        .find(|(rule, _)| connector_rule_matches(rule, connector, access.as_str()))
        .map(|(_, by)| by.as_str())
}

/// Decides one call of `agent` in `run_id`. `None`: not gated
pub async fn decide(
    state: &AppState,
    skill: Option<&SkillConfig>,
    agent: &str,
    run_id: &str,
    tool: &str,
    args: &Value,
) -> Option<Decision> {
    if let Some(decision) = site_decision(state, skill, agent, run_id, tool, args).await {
        return Some(decision);
    }
    if let Some(decision) = folder_decision(state, skill, agent, run_id, tool, args).await {
        return Some(decision);
    }
    let need = need(state, tool, args)?;
    if need.connectors.is_empty() {
        return Some(Decision::Refused(format!(
            "Tool '{tool}' is not available: nothing it needs is connected"
        )));
    }
    let (forbid, ask): (&Rules, &Rules) = match skill {
        Some(skill) => (&skill.connector_forbid, &skill.connector_ask),
        None => (&[], &[]),
    };
    let mut open = Vec::new();
    let mut forbidden = Vec::new();
    for connector in &need.connectors {
        match policy_hit(forbid, &connector.id, need.access) {
            Some(by) => {
                crate::services::inbox::audit::record_in(
                    &state.store().repos().decisions,
                    crate::services::inbox::audit::Decided::new(
                        crate::services::policies::REFUSED_KIND,
                        run_id,
                        "refused",
                    )
                    .subject(format!(
                        "{agent}: {} with {}",
                        need.access.as_str(),
                        connector.name
                    ))
                    .by(format!("policy {by}")),
                );
                forbidden.push((connector.name.clone(), by.to_string()));
            }
            None => open.push(connector.clone()),
        }
    }
    if open.is_empty() {
        let (name, by) = &forbidden[0];
        return Some(Decision::Refused(format!(
            "Tool '{tool}' is not allowed: the policy '{by}' doesn't let this agent {} with {name}",
            need.access.as_str()
        )));
    }
    let earlier = run_decisions(state, run_id).await;
    let grants = state.grants();
    let mut usable = Vec::new();
    let mut pending = Vec::new();
    let mut every_time = false;
    for connector in open {
        let key = (connector.id.clone(), need.access);
        let always_ask = policy_hit(ask, &connector.id, need.access).is_some();
        every_time |= always_ask;
        // A call naming one mailbox needs a grant covering it; else any
        // grant on the connector, which the tool keeps to what it covers
        let granted = !always_ask
            && match &need.mailbox {
                Some(mailbox) => grants.covers(agent, &connector.id, need.access, mailbox),
                None => grants.allows(agent, &connector.id, need.access),
            };
        if granted || earlier.once.contains(&key) {
            usable.push(connector.id.clone());
        } else if !earlier.refused.contains(&key) {
            pending.push(connector);
        }
    }
    if !pending.is_empty() {
        return Some(Decision::Ask(Box::new(AccessRequest {
            agent: agent.to_string(),
            family: need.family,
            connectors: pending,
            access: need.access,
            tool: tool.to_string(),
            details: need.details,
            ask_every_time: every_time,
            choice: None,
            decided_by: None,
            site: None,
            mailboxes: need.mailboxes,
            granted_mailboxes: None,
        })));
    }
    // The person refused it earlier in this run (recorded then)
    if usable.is_empty() {
        return Some(Decision::Refused(format!(
            "Tool '{tool}' is not allowed: the person didn't let this agent {} with {}. \
             Don't call it again in this task; say what you would have needed.",
            need.access.as_str(),
            need.connectors
                .iter()
                .map(|c| c.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    Some(Decision::Allowed(usable))
}

/// A `write_file` into a shared folder the agent may only read
/// (`folder_writes`); `None` for any other call, and for a write the
/// container can do itself
async fn folder_decision(
    state: &AppState,
    skill: Option<&SkillConfig>,
    agent: &str,
    run_id: &str,
    tool: &str,
    args: &Value,
) -> Option<Decision> {
    use crate::services::folder_writes::{self, Gate};
    let target = folder_writes::target(tool, args)?;
    let folder = skill?
        .folders
        .iter()
        .find(|f| f.id == target.folder)?
        .clone();
    let grant = folder_writes::grant_id(&folder.id);
    let earlier = run_decisions(state, run_id).await;
    let gate = folder_writes::gate(
        folder.access,
        folder_writes::Earlier {
            allowed: earlier.folders.contains(&grant),
            refused: earlier
                .refused
                .contains(&(grant.clone(), GrantAccess::Write)),
        },
        || crate::services::policies::admits_folder_write(state.store(), agent, &folder.id),
        || folder_writes::holds_nandi_files(&folder),
    );
    match gate {
        Gate::NotGated => None,
        Gate::OnHost => Some(Decision::Allowed(vec![grant])),
        Gate::Refused(why) => Some(Decision::Refused(format!(
            "Tool '{tool}' can't write to the folder '{}': {why}",
            folder.id
        ))),
        Gate::Ask => Some(Decision::Ask(Box::new(AccessRequest {
            agent: agent.to_string(),
            family: AccessFamily::Folder,
            connectors: vec![AccessConnector {
                id: grant,
                name: folder.id.clone(),
            }],
            access: GrantAccess::Write,
            tool: tool.to_string(),
            // A yes covers the folder for the task, not one file
            details: vec![folder.path.clone()],
            ask_every_time: false,
            choice: None,
            decided_by: None,
            site: None,
            mailboxes: Vec::new(),
            granted_mailboxes: None,
        }))),
    }
}

/// The person's answer to an access request (in the run, the Inbox or the
/// companion): records the choice and any grant, then resolves the
/// approval so the run goes on
pub async fn answer(
    state: &AppState,
    approval_id: &str,
    choice: AccessChoice,
    subdomains: bool,
    mailboxes: Option<Vec<String>>,
    who: String,
) -> Result<(), String> {
    let id = approval_id.to_string();
    let approval = state
        .db()
        .call(move |conn| db::get_approval(conn, &id))
        .await?
        .filter(|a| a.tool == ACCESS_TOOL)
        .ok_or("Access request not found")?;
    if approval.status != ApprovalStatus::Pending {
        return Err("This access request is no longer pending".to_string());
    }
    let mut request: AccessRequest = serde_json::from_value(approval.args.clone())
        .map_err(|e| format!("This access request can't be read: {e}"))?;
    if let Some(site) = request.site.take() {
        let site = answer_site(
            state,
            &request.agent,
            &approval.run_id,
            site,
            choice,
            subdomains,
        )?;
        request.site = Some(site);
        return resolve(state, &approval, request, choice, who).await;
    }
    let scope = match choice {
        AccessChoice::AllowLocal => Some(GrantScope::Local),
        AccessChoice::AllowSaved => Some(GrantScope::Saved),
        AccessChoice::AllowOnce | AccessChoice::Deny => None,
    };
    if scope.is_some() && request.ask_every_time {
        return Err("A policy asks every time for this: allow it once, or don't allow it".into());
    }
    // A folder is always allowed in the saved settings, which the
    // container's mounts read (`folder_writes`)
    if choice == AccessChoice::AllowLocal && request.family == AccessFamily::Folder {
        return Err("Allow it once, or always for this folder".into());
    }
    // The choice itself is recorded with the request's decision
    // (`chat::approve_action`): "approved (allowSaved)", "refused (deny)"
    let mut changed = false;
    if let Some(scope) = scope {
        let chosen = chosen_mailboxes(&request, mailboxes)?;
        let mut narrowed = Vec::new();
        for connector in &request.connectors {
            let mut grant = ConnectorGrant::new(&request.agent, &connector.id, request.access)
                .map_err(|e| e.to_string())?;
            if request.family == AccessFamily::Email {
                // None of this provider's mailboxes were chosen: no grant
                let Some(cover) = email::grant_cover(state, &connector.id, &chosen) else {
                    continue;
                };
                grant = grant.for_mailboxes(&cover).map_err(|e| e.to_string())?;
                narrowed.extend(grant.mailboxes.iter().cloned());
            }
            changed |= state.grants().grant(grant, scope)?;
        }
        if !narrowed.is_empty() {
            request.granted_mailboxes = Some(narrowed);
        }
    }
    if changed {
        events::emit(state.bus(), &GrantsChanged {});
    }
    resolve(state, &approval, request, choice, who).await
}

/// The mailboxes an email request's grant may cover: those the person
/// kept ticked (`None`: all the request showed). Never one it didn't show.
/// Empty: the request showed none (it covers every mailbox, as before)
fn chosen_mailboxes(
    request: &AccessRequest,
    chosen: Option<Vec<String>>,
) -> Result<Vec<String>, String> {
    if request.family != AccessFamily::Email || request.mailboxes.is_empty() {
        return Ok(Vec::new());
    }
    let Some(chosen) = chosen else {
        return Ok(request.mailboxes.clone());
    };
    let kept: Vec<String> = request
        .mailboxes
        .iter()
        .filter(|shown| chosen.iter().any(|c| c.trim().eq_ignore_ascii_case(shown)))
        .cloned()
        .collect();
    if kept.is_empty() {
        return Err("Choose at least one mailbox this agent may read".to_string());
    }
    Ok(kept)
}

/// Writes the choice into the request and resolves its approval, so the
/// run goes on
async fn resolve(
    state: &AppState,
    approval: &ApprovalRow,
    mut request: AccessRequest,
    choice: AccessChoice,
    who: String,
) -> Result<(), String> {
    request.choice = Some(choice);
    request.decided_by = Some(who);
    let args = serde_json::to_value(&request).map_err(|e| e.to_string())?;
    let row = approval.clone();
    state
        .db()
        .call(move |conn| db::set_approval_args(conn, &row, &args))
        .await?;
    let decision = if choice == AccessChoice::Deny {
        crate::model::ApprovalDecision::Rejected
    } else {
        crate::model::ApprovalDecision::Approved
    };
    crate::services::chat::approve_action(state, None, approval.id.clone(), decision).await
}

/// What the person's choice on a site request does: Allow once lets the
/// browser and the proxy reach it for `run_id`, Always allow writes it into
/// the agent's agent.md. Returns the site as decided.
fn answer_site(
    state: &AppState,
    agent: &str,
    run_id: &str,
    site: SiteAccess,
    choice: AccessChoice,
    subdomains: bool,
) -> Result<SiteAccess, String> {
    let site = SiteAccess { subdomains, ..site };
    let hosts = site.grant_hosts();
    // Whatever the card holds, the ceiling is checked again at the yes
    if choice != AccessChoice::Deny
        && !crate::services::policies::admits_hosts(state.store(), agent, &hosts)
    {
        return Err(format!(
            "A policy doesn't let {} reach {}: it can't be allowed here",
            agent,
            hosts.join(", ")
        ));
    }
    match choice {
        AccessChoice::AllowOnce => sites::allow_for_run(agent, run_id, &hosts),
        AccessChoice::AllowSaved if site.can_save => save_sites(state, agent, &hosts)?,
        AccessChoice::AllowSaved => {
            return Err(format!(
                "This agent came with a pack, so its sites can't be changed here: allow {} once, or don't allow it",
                site.display
            ))
        }
        AccessChoice::AllowLocal => {
            return Err("A site is allowed once or always for this agent".to_string())
        }
        AccessChoice::Deny => {}
    }
    log::info!(
        "Sites {} for agent '{agent}' in run {run_id}: {choice:?} (subdomains: {subdomains})",
        hosts.join(", ")
    );
    Ok(site)
}

/// Adds `hosts` to agent `id`'s allowed sites, through its repository
/// (agent.md is the gold copy)
fn save_sites(state: &AppState, id: &str, hosts: &[String]) -> Result<(), String> {
    let store = state.store();
    let mut agent = store.agent(id)?;
    if agent.allow_sites(hosts).map_err(|e| e.to_string())? {
        store
            .repos()
            .agents
            .save(&agent)
            .map_err(|e| e.to_string())?;
        store.commit(crate::services::domain::EntityKind::Agent, id)?;
    }
    Ok(())
}

/// What the person said earlier in this run about a site
enum SiteEarlier {
    /// Allowed once: the hosts that grant covers
    Once(Vec<String>),
    /// Not allowed. A card nobody answered in time is not a no: it is
    /// asked again
    Refused,
    Unasked,
}

async fn site_earlier(state: &AppState, run_id: &str, host: &str) -> SiteEarlier {
    let run = run_id.to_string();
    let rows = state
        .db()
        .call(move |conn| db::run_approvals_for_tool(conn, &run, ACCESS_TOOL))
        .await
        .unwrap_or_default();
    let mut refused = false;
    for row in rows {
        let Ok(request) = serde_json::from_value::<AccessRequest>(row.args.clone()) else {
            continue;
        };
        let Some(site) = request.site else {
            continue;
        };
        let hosts = site.grant_hosts();
        if !sites::covers(&hosts, host) {
            continue;
        }
        match (row.status, request.choice) {
            (ApprovalStatus::Approved, Some(AccessChoice::AllowOnce)) => {
                return SiteEarlier::Once(hosts)
            }
            (ApprovalStatus::Rejected, _) => refused = true,
            _ => {}
        }
    }
    if refused {
        SiteEarlier::Refused
    } else {
        SiteEarlier::Unasked
    }
}

/// A browser pilot call that opens a page outside the agent's allowed
/// sites: ask the person, or say what they said earlier in this run.
/// `None`: not such a call, already allowed, or a site Nandi never asks
/// about (an address, a local name, past a policy's ceiling), which the
/// browser refuses as before.
async fn site_decision(
    state: &AppState,
    skill: Option<&SkillConfig>,
    agent: &str,
    run_id: &str,
    tool: &str,
    args: &Value,
) -> Option<Decision> {
    let (pilot, url) = sites::requested_page(tool, args)?;
    let page = sites::askable(&url)?;
    let caps = &skill?.capabilities;
    // A tracker allowed once in this run or always is open too
    let allowed = trackers::with_grants(
        state.db(),
        state.store(),
        agent,
        sites::with_run_sites(agent, caps.clone()),
    );
    // As the browser decides (`browser::allowed_url`): https is a tunnel,
    // so a rule limited to some methods (GET only) doesn't open it; plain
    // http is a GET. The hosts a page needed were refused tunnels.
    let open = |host: &str| {
        sites::is_open(caps, host)
            || (trackers::is_listed(host) && allowed.allows_tunnel(host, 443))
    };
    let page_open = |host: &str| {
        open(host) || (url.trim().starts_with("http:") && caps.allows_request(host, None, "GET"))
    };
    // The page's own site, then the hosts its last load was refused
    let mut wanted = Vec::new();
    if !page_open(&page.host) {
        wanted.push(page.clone());
    }
    for host in sites::take_needed(&crate::services::pilots::browser::identity(&pilot, agent)) {
        // What a page asked of this computer isn't the agent's to ask about
        if sites::local_port_of(&host).is_some() {
            continue;
        }
        if !open(&host) && !wanted.iter().any(|w: &sites::AskableSite| w.host == host) {
            wanted.extend(sites::askable(&format!("https://{host}/")));
        }
    }
    let admitted = |host: &str| {
        crate::services::policies::admits_hosts(state.store(), agent, &[host.to_string()])
    };
    let mut ask = Vec::new();
    let mut blocked = Vec::new();
    for site in wanted {
        let own = site.host == page.host;
        // A tracker: refused without a card, on the run's record
        if trackers::is_listed(&site.host) {
            // Past a policy's ceiling: refused as before, nobody asked
            if !admitted(&site.host) {
                if own {
                    return None;
                }
                continue;
            }
            blocked.push(site.host.clone());
            if own {
                trackers::record_hosts(state.bus(), run_id, agent, blocked).await;
                return Some(Decision::Refused(format!(
                    "{} is a known tracker, so Nandi blocked it. Open another page; the person can allow it from the run if the task needs it.",
                    site.display
                )));
            }
            continue;
        }
        match site_earlier(state, run_id, &site.host).await {
            SiteEarlier::Once(hosts) => {
                // Again after a restart, or for the next page on the site
                sites::allow_for_run(agent, run_id, &hosts);
            }
            SiteEarlier::Refused if own => {
                return Some(Decision::Refused(format!(
                    "{} isn't allowed: the person didn't let this agent open it. Don't open it again in this task; say what you needed it for.",
                    site.display
                )))
            }
            // The person said no to it in this run: the page goes without
            SiteEarlier::Refused => {}
            // A site past a policy's ceiling: refused as before, nobody asked
            SiteEarlier::Unasked if !admitted(&site.host) => {
                if own {
                    return None;
                }
            }
            SiteEarlier::Unasked => ask.push(site),
        }
    }
    trackers::record_hosts(state.bus(), run_id, agent, blocked).await;
    let (site, more) = one_card(&ask)?;
    let reason = if site.host == page.host {
        sites::reason_of(args)
    } else {
        Some(format!("The page on {} needs them to load", page.display))
    };
    let can_save = agent_locator::locate(state.store().layout(), agent)
        .is_none_or(|place| place.origin == Origin::Local);
    Some(Decision::Ask(Box::new(AccessRequest {
        agent: agent.to_string(),
        family: AccessFamily::Site,
        connectors: Vec::new(),
        access: GrantAccess::Read,
        tool: tool.to_string(),
        details: Vec::new(),
        ask_every_time: false,
        choice: None,
        decided_by: None,
        site: Some(
            SiteAccess::of(site, &more, pilot, reason, can_save).within_ceiling(state, agent),
        ),
        mailboxes: Vec::new(),
        granted_mailboxes: None,
    })))
}

/// The pilot named on a card raised for the agent's own web calls
const WEB_PILOT: &str = "web";

/// Hosts the agent's own web calls (`read_page`, a tool's `/fetch`, a
/// tunnel from a command) were refused, asked about in the same card the
/// browser uses: the person allows them once or always, and the agent (or
/// Nandi, for `read_page`) goes again. `None`: nothing to ask. Nothing is
/// asked past a policy's ceiling or for a site Nandi never asks about, and
/// a host the person refused in this run stays refused without a new card.
pub async fn web_decision(
    state: &AppState,
    skill: Option<&SkillConfig>,
    agent: &str,
    run_id: &str,
    tool: &str,
    args: &Value,
) -> Option<Decision> {
    let caps = &skill?.capabilities;
    let allowed = sites::with_run_sites(agent, caps.clone());
    let mut ask = Vec::new();
    for host in sites::take_needed(&sites::web_identity(agent)) {
        let Some(site) = sites::askable(&format!("https://{host}/")) else {
            continue;
        };
        let admitted = crate::services::policies::admits_hosts(
            state.store(),
            agent,
            std::slice::from_ref(&site.host),
        );
        if sites::is_open(&allowed, &site.host)
            || trackers::is_listed(&site.host)
            || !admitted
            || ask.iter().any(|a: &sites::AskableSite| a.host == site.host)
        {
            continue;
        }
        match site_earlier(state, run_id, &site.host).await {
            SiteEarlier::Once(hosts) => sites::allow_for_run(agent, run_id, &hosts),
            SiteEarlier::Refused => {}
            SiteEarlier::Unasked => ask.push(site),
        }
    }
    let (site, more) = one_card(&ask)?;
    let can_save = agent_locator::locate(state.store().layout(), agent)
        .is_none_or(|place| place.origin == Origin::Local);
    Some(Decision::Ask(Box::new(AccessRequest {
        agent: agent.to_string(),
        family: AccessFamily::Site,
        connectors: Vec::new(),
        access: GrantAccess::Read,
        tool: tool.to_string(),
        details: page_details(tool, args),
        ask_every_time: false,
        choice: None,
        decided_by: None,
        site: Some(
            SiteAccess::of(
                site,
                &more,
                WEB_PILOT.to_string(),
                Some(format!("{tool} couldn't reach it")),
                can_save,
            )
            .within_ceiling(state, agent),
        ),
        mailboxes: Vec::new(),
        granted_mailboxes: None,
    })))
}

/// The most of an address a card shows
const MAX_ADDRESS_CHARS: usize = 300;

/// What a `read_page` card shows besides the site: the whole address,
/// path and query too, so the person sees what will be sent before Allow
/// once. Other tools name no page.
fn page_details(tool: &str, args: &Value) -> Vec<String> {
    if tool.rsplit("__").next() != Some("read_page") {
        return Vec::new();
    }
    let Some(url) = args.get("url").and_then(Value::as_str) else {
        return Vec::new();
    };
    let url = url.split_whitespace().collect::<Vec<_>>().join(" ");
    let shown: String = if url.chars().count() > MAX_ADDRESS_CHARS {
        let head: String = url.chars().take(MAX_ADDRESS_CHARS).collect();
        format!("{head}…")
    } else {
        url
    };
    vec![shown]
}

/// Whether the agent's own web calls were refused hosts nobody was asked
/// about yet (`pilots::sites::note_web_refused`)
pub fn web_needs_sites(agent: &str) -> bool {
    sites::has_needed(&sites::web_identity(agent))
}

/// Gives a grant up front (an agent's Connectors panel, Settings)
pub async fn grant_up_front(
    state: &AppState,
    agent: &str,
    connector: &str,
    access: GrantAccess,
    scope: GrantScope,
) -> Result<(), String> {
    state.store().require_agent(agent)?;
    let grant = ConnectorGrant::new(agent, connector, access).map_err(|e| e.to_string())?;
    if state.grants().grant(grant, scope)? {
        let info = GrantInfo {
            agent: agent.to_string(),
            connector: connector.to_string(),
            access,
            scope,
            mailboxes: Vec::new(),
        };
        grants::record(state, "granted", &info, None);
        events::emit(state.bus(), &GrantsChanged {});
    }
    Ok(())
}

/// Lets a mail grant cover only `mailboxes` (connected addresses of its
/// provider), or every mailbox when empty (Settings › Connectors › Access)
pub async fn set_grant_mailboxes(
    state: &AppState,
    grant: GrantInfo,
    mailboxes: Vec<String>,
) -> Result<(), String> {
    let connected = email::addresses_of(state, &grant.connector)
        .ok_or_else(|| format!("'{}' isn't a mail connector", grant.connector))?;
    if let Some(unknown) = mailboxes
        .iter()
        .find(|m| !connected.iter().any(|c| c.eq_ignore_ascii_case(m.trim())))
    {
        return Err(format!(
            "{unknown} isn't a connected mailbox of {}",
            grant.connector
        ));
    }
    if state.grants().set_mailboxes(&grant, &mailboxes)? {
        let info = GrantInfo {
            mailboxes: crate::services::domain::grant::normalize_mailboxes(&mailboxes),
            ..grant
        };
        grants::record(state, "changed", &info, None);
        events::emit(state.bus(), &GrantsChanged {});
    }
    Ok(())
}

/// Removes a grant; the agent's next call asks again
pub async fn revoke(state: &AppState, grant: GrantInfo) -> Result<(), String> {
    if state
        .grants()
        .revoke(&grant.agent, &grant.connector, grant.access, grant.scope)?
    {
        grants::record(state, "removed", &grant, None);
        events::emit(state.bus(), &GrantsChanged {});
        if crate::services::folder_writes::folder_of_grant(&grant.connector).is_some() {
            read_only_again(state, &grant.agent).await;
        }
    }
    Ok(())
}

/// After "Always for this folder" is removed: the agent's container has
/// the folder read-write, so it stops now when no run is using it (the
/// next start mounts it read-only). With a run going, the container is
/// replaced after that run (`runtimes::container_is_stale`), as the
/// removal confirmation says.
async fn read_only_again(state: &AppState, agent: &str) {
    let id = agent.to_string();
    let busy = state
        .db()
        .call(move |conn| {
            Ok(db::active_runs(conn)?
                .iter()
                .any(|run| run.agent_id == id))
        })
        .await
        .unwrap_or(true);
    if !busy {
        state.runtimes().stop(agent).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A core with the agent `shopper` and a policy letting it reach only
    /// `shop.example.com`
    fn state_with_a_narrow_ceiling() -> AppState {
        let state = AppState::for_tests(Vec::new());
        let path = state.store().layout().agent_md_path("shopper");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "---
name: Shopper
---
Shop.
",
        )
        .unwrap();
        state
            .store()
            .commit(crate::services::domain::EntityKind::Agent, "shopper")
            .unwrap();
        state
            .store()
            .repos()
            .policies
            .save(
                "one-shop",
                "---
applies_to: ['*']
network: { allow: [{ host: shop.example.com }] }
---
One shop.
",
            )
            .unwrap();
        state
    }

    #[tokio::test]
    async fn a_wildcard_past_the_ceiling_is_not_offered_and_a_forged_yes_is_refused() {
        let state = state_with_a_narrow_ceiling();
        let asked = sites::askable("https://shop.example.com/").unwrap();
        let card = SiteAccess::of(&asked, &[], "web".into(), None, true);
        assert_eq!(card.wildcard.as_deref(), Some("example.com"));
        let card = card.within_ceiling(&state, "shopper");
        assert_eq!(card.wildcard, None, "no wildcard past the ceiling");
        assert_eq!(card.wildcard_display, None);
        // The site itself is within it
        assert!(answer_site(
            &state,
            "shopper",
            "run1",
            card.clone(),
            AccessChoice::AllowOnce,
            false
        )
        .is_ok());
        // A card edited to carry the wildcard, with the box ticked: refused
        let forged = SiteAccess {
            wildcard: Some("example.com".into()),
            wildcard_display: Some("example.com".into()),
            ..card
        };
        let refused = answer_site(
            &state,
            "shopper",
            "run1",
            forged,
            AccessChoice::AllowOnce,
            true,
        );
        assert!(refused.unwrap_err().contains("policy"));
        state.shutdown();
    }

    /// A core with the agent `writer`, given the read-only folder `docs`
    fn state_with_a_read_only_folder(docs: &std::path::Path) -> AppState {
        let state = AppState::for_tests(Vec::new());
        let layout = state.store().layout().clone();
        let connectors = layout.connectors_path();
        std::fs::create_dir_all(connectors.parent().unwrap()).unwrap();
        std::fs::write(
            &connectors,
            format!(
                "connectors:\n  - id: filesystem\n    kind: filesystem\n    config:\n      \
                 folders: [{{id: docs, path: '{}', access: read}}]\n",
                docs.display()
            ),
        )
        .unwrap();
        let agent = layout.agent_md_path("writer");
        std::fs::create_dir_all(agent.parent().unwrap()).unwrap();
        std::fs::write(
            &agent,
            "---\nname: Writer\nconnectors:\n  - {id: filesystem, folders: [docs]}\n---\nWrite.\n",
        )
        .unwrap();
        state.store().load().unwrap();
        state
    }

    #[tokio::test]
    async fn a_read_only_folder_asks_and_always_for_this_folder_stops_asking() {
        use crate::services::connectors::folders::Access;
        let docs = tempfile::tempdir().unwrap();
        let state = state_with_a_read_only_folder(docs.path());
        let skill = state.store().skill("writer").unwrap();
        assert_eq!(skill.folders[0].access, Access::Read, "mounted read-only");

        // Inside the sandbox: the work folder and commands never come here
        let work = json!({"path": "plan.md", "content": "x"});
        let shell = json!({"cmd": "echo x > /agent/folders/docs/plan.md"});
        for (tool, args) in [("write_file", &work), ("shell", &shell)] {
            let decided = decide(&state, Some(&skill), "writer", "run1", tool, args).await;
            assert_eq!(decided, None, "{tool}");
        }

        // The read-only folder: a card offering Allow once and Always
        let write = json!({"path": "/agent/folders/docs/plan.md", "content": "x"});
        let Some(Decision::Ask(request)) =
            decide(&state, Some(&skill), "writer", "run1", "write_file", &write).await
        else {
            panic!("a write into a read-only folder asks");
        };
        assert_eq!(request.family, AccessFamily::Folder);
        assert!(!request.ask_every_time, "Always for this folder is offered");
        assert_eq!(request.connectors[0].id, "folder__docs");
        assert_eq!(request.access, GrantAccess::Write);

        // Always for this folder: the grant `answer` saves for it
        let grant = ConnectorGrant::new("writer", "folder__docs", GrantAccess::Write).unwrap();
        state.grants().grant(grant, GrantScope::Saved).unwrap();
        assert!(state
            .grants()
            .list()
            .iter()
            .any(|g| g.connector == "folder__docs"));

        // It mounts read-write now, and a later run doesn't ask: its
        // container writes the folder itself, never the host
        let skill = state.store().skill("writer").unwrap();
        assert_eq!(skill.folders[0].access, Access::Write);
        let decided = decide(&state, Some(&skill), "writer", "run2", "write_file", &write).await;
        assert_eq!(decided, None);
        state.shutdown();
    }

    fn site(host: &str, wildcard: Option<&str>, subdomains: bool, also: &[&str]) -> SiteAccess {
        SiteAccess {
            host: host.into(),
            display: host.into(),
            pilot: "web".into(),
            reason: None,
            can_save: true,
            subdomains,
            also: also.iter().map(|h| h.to_string()).collect(),
            wildcard: wildcard.map(str::to_string),
            wildcard_display: wildcard.map(str::to_string),
            local_port: None,
        }
    }

    #[test]
    fn a_wildcard_yes_covers_the_registrable_domain_not_just_the_page_s_host() {
        let card = site("shop.example.com", Some("example.com"), true, &[]);
        let hosts = card.grant_hosts();
        assert!(hosts.contains(&"shop.example.com".to_string()), "{hosts:?}");
        assert!(hosts.contains(&"*.example.com".to_string()), "{hosts:?}");
        assert!(sites::covers(&hosts, "cdn.example.com"));
        assert!(!sites::covers(&hosts, "example.org"));
    }

    #[test]
    fn a_host_only_yes_stays_on_the_host() {
        let card = site("shop.example.com", Some("example.com"), false, &[]);
        let hosts = card.grant_hosts();
        assert!(sites::covers(&hosts, "shop.example.com"));
        assert!(!sites::covers(&hosts, "cdn.example.com"));
    }

    #[test]
    fn no_wildcard_offered_means_a_subdomain_yes_keeps_the_old_shape() {
        let card = site("www.example.co.uk", None, true, &["cdn.example.net"]);
        let hosts = card.grant_hosts();
        assert!(hosts.contains(&"*.example.co.uk".to_string()), "{hosts:?}");
    }

    #[test]
    fn a_read_page_card_shows_the_whole_address_and_other_tools_none() {
        let args = json!({ "url": "https://shop.example.com/a/b?item=7&ref=mail" });
        assert_eq!(
            page_details("read_page", &args),
            ["https://shop.example.com/a/b?item=7&ref=mail"]
        );
        assert_eq!(page_details("web__read_page", &args).len(), 1);
        assert!(page_details("fetch", &args).is_empty());
        let long = json!({ "url": format!("https://shop.example.com/?q={}", "a".repeat(900)) });
        let shown = &page_details("read_page", &long)[0];
        assert_eq!(shown.chars().count(), MAX_ADDRESS_CHARS + 1);
        assert!(shown.ends_with('…'));
    }

    #[test]
    fn the_other_hosts_a_page_needs_stay_exact_whatever_the_button() {
        for card in [
            site("www.example.co.uk", None, true, &["cdn.example.net"]),
            site(
                "shop.example.com",
                Some("example.com"),
                true,
                &["cdn.example.net"],
            ),
        ] {
            let hosts = card.grant_hosts();
            assert!(hosts.contains(&"cdn.example.net".to_string()), "{hosts:?}");
            assert!(
                !hosts.iter().any(|h| h.starts_with("*.cdn.example.net")),
                "{hosts:?}"
            );
        }
    }

    #[test]
    fn a_local_port_card_is_offered_for_that_port_and_grants_it_alone() {
        use crate::services::domain::{Agent, AgentId};
        use crate::services::egress::capabilities::Capabilities;

        let nandi = crate::services::egress::address::nandi_ports();
        // Offered for the port named, in whatever way the agent named it
        for url in ["http://127.0.0.1:3000/", "http://localhost:3000/"] {
            let found = sites::askable(url).unwrap();
            let card = SiteAccess::of(&found, &[], "web".into(), None, true);
            assert_eq!(card.host, "127.0.0.1:3000");
            assert_eq!(card.local_port, Some(3000));
            assert_eq!(card.wildcard, None);
        }
        // Not for no port, Nandi's own ports, or Docker's
        assert!(sites::askable("http://127.0.0.1/").is_none());
        for port in [nandi[0], nandi[2], 2375, 2376] {
            assert!(sites::askable(&format!("http://127.0.0.1:{port}/")).is_none());
        }

        // Always allow writes `127.0.0.1:3000` to agent.md, and 3001 stays refused
        let card = SiteAccess::of(
            &sites::askable("http://localhost:3000/").unwrap(),
            &[],
            "web".into(),
            None,
            true,
        );
        let mut agent = Agent::from_agent_md(
            AgentId::parse("dev-server").unwrap(),
            "---
name: Dev
---
Body
",
        )
        .unwrap();
        for subdomains in [false, true] {
            let hosts = SiteAccess {
                subdomains,
                ..card.clone()
            }
            .grant_hosts();
            assert_eq!(hosts, ["127.0.0.1:3000"]);
            agent.allow_sites(&hosts).unwrap();
        }
        let written: Vec<&str> = agent
            .capabilities()
            .network()
            .allow
            .iter()
            .map(|rule| rule.host.as_str())
            .collect();
        assert_eq!(written, ["127.0.0.1:3000"]);
        let caps = Capabilities::from(agent.capabilities());
        assert!(caps.allows_tunnel("127.0.0.1", 3000));
        assert!(!caps.allows_tunnel("127.0.0.1", 3001));
        assert!(!caps.allows_request("127.0.0.1", None, "GET"));
    }

    #[test]
    fn a_local_port_never_shares_a_card_with_websites() {
        let asked = |url: &str| sites::askable(url).unwrap();
        let ask = [
            asked("http://localhost:3000/"),
            asked("https://shop.example.com/"),
            asked("http://127.0.0.1:4000/"),
        ];
        let (first, more) = one_card(&ask).unwrap();
        assert_eq!(first.host, "127.0.0.1:3000");
        assert_eq!(
            more.iter().map(|s| s.host.as_str()).collect::<Vec<_>>(),
            ["127.0.0.1:4000"]
        );
        let (first, more) = one_card(&ask[1..2]).unwrap();
        assert_eq!(first.host, "shop.example.com");
        assert!(more.is_empty());
    }
}
