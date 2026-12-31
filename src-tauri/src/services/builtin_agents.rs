//! Agents that ship with Nandi itself, not with a pack. Today that is one:
//! the default agent, named Nandi, that routes the ask box, keeps My notes,
//! checks mail and answers `ask-me` and `assign-me` for the user.
//!
//! Each is written into the repo as an ordinary local agent
//! (`.nandi/agents/<id>/`) whenever its folder is missing, so the user owns
//! and edits it like one they made; Backup commits its history. It can't
//! be deleted: features such as My notes and `ask-me` rely on it.
//!
//! [`DEFAULT_AGENT`] is the only place that spells its ID. Other people
//! reach it by its capabilities, never by its ID.
//!
//! Its playbooks (`skills/`) are written with the folder: once, when the
//! agent has no `skills/` folder. Playbooks the user edits or removes stay
//! as they left them.
//!
//! Its default schedule, the morning digest, the mail check and the weekly
//! retro, is ordinary triggers ([`DEFAULT_TRIGGERS`]), written once into a fresh
//! install. The user edits or removes them like any trigger; a removed one
//! stays removed until a reset to defaults.
//!
//! A newer build's versions of these files reach the files the person
//! never edited, and are offered for the others (`shipped_files`).

use std::path::{Path, PathBuf};

use crate::services::domain::agent::Agent;
use crate::services::domain::playbook::Playbook;
use crate::services::domain::{AgentId, EntityKind, Trigger};
use crate::services::repo_service::GitService;
use crate::services::repo_store::RepoStore;
use crate::services::repos::fs_atomic::write_if_changed;
use crate::services::repos::layout::{AGENT_FILE, INSTRUCTIONS_FILE, PLAYBOOKS_DIR};
use crate::services::repos::RepoLayout;
use crate::services::shipped_files;

/// The ID of the default agent, Nandi: it keeps My notes and answers for
/// the user
pub const DEFAULT_AGENT: &str = "nandi";

/// An agent that ships with Nandi: its ID, the files written into a new
/// folder, and its playbooks by name
pub struct BuiltinAgent {
    pub id: &'static str,
    files: &'static [(&'static str, &'static str)],
    playbooks: &'static [(&'static str, &'static str)],
}

/// A Nandi playbook: `(name, contents)`
macro_rules! nandi_playbook {
    ($name:literal) => {
        (
            $name,
            include_str!(concat!(
                "../../resources/builtin-agents/nandi/skills/",
                $name,
                ".md"
            )),
        )
    };
}

/// Every built-in agent
pub const BUILTIN_AGENTS: &[BuiltinAgent] = &[BuiltinAgent {
    id: DEFAULT_AGENT,
    files: &[
        (
            AGENT_FILE,
            include_str!("../../resources/builtin-agents/nandi/agent.md"),
        ),
        (
            INSTRUCTIONS_FILE,
            include_str!("../../resources/builtin-agents/nandi/instructions.md"),
        ),
    ],
    playbooks: &[
        nandi_playbook!("web-task"),
        nandi_playbook!("browse-like-a-person"),
        nandi_playbook!("pay-a-bill"),
        nandi_playbook!("sign-in-and-accounts"),
        nandi_playbook!("delegate-work"),
        nandi_playbook!("supervise-agents"),
        nandi_playbook!("build-a-workflow"),
        nandi_playbook!("email-triage"),
        nandi_playbook!("answer-for-the-user"),
        nandi_playbook!("meeting-prep"),
        nandi_playbook!("occasions"),
        nandi_playbook!("know-me"),
        nandi_playbook!("weekly-retro"),
        nandi_playbook!("fix-a-problem"),
    ],
}];

/// The trigger that has Nandi write the morning digest, at 08:00 every day
pub const MORNING_DIGEST: &str = "morning-digest";
/// The trigger that has Nandi look over the day's mail, at 16:00 every
/// day. It runs only while a mailbox is connected
/// (`email::MailCheckGuard`)
pub const MAIL_CHECK: &str = "mail-check";
/// The trigger that has Nandi run the weekly retro, on Friday afternoons:
/// at most once a week (`retro::guard::RetroGuard`)
pub const WEEKLY_RETRO: &str = "weekly-retro";

/// Nandi's default schedule (owner decision N-4): `(id, trigger YAML)`.
/// Each targets [`DEFAULT_AGENT`] and is on by default.
pub const DEFAULT_TRIGGERS: &[(&str, &str)] = &[
    (
        MORNING_DIGEST,
        include_str!("../../resources/builtin-agents/nandi/triggers/morning-digest.yaml"),
    ),
    (
        MAIL_CHECK,
        include_str!("../../resources/builtin-agents/nandi/triggers/mail-check.yaml"),
    ),
    (
        WEEKLY_RETRO,
        include_str!("../../resources/builtin-agents/nandi/triggers/weekly-retro.yaml"),
    ),
];

impl BuiltinAgent {
    /// Every file this build seeds into the agent's folder: `(path in the
    /// folder with `/` separators, contents)`, playbooks under `skills/`
    pub fn shipped_files(&self) -> Vec<(String, &'static str)> {
        let files = self
            .files
            .iter()
            .map(|(name, content)| (name.to_string(), *content));
        let playbooks = self
            .playbooks
            .iter()
            .map(|(name, content)| (format!("{PLAYBOOKS_DIR}/{name}.md"), *content));
        files.chain(playbooks).collect()
    }
}

/// The default agent, Nandi, as this build ships it
pub fn default_agent() -> &'static BuiltinAgent {
    BUILTIN_AGENTS
        .iter()
        .find(|agent| is_default(agent.id))
        .expect("Nandi ships with every build")
}

/// Whether `id` is the default agent's ID
pub fn is_default(id: &str) -> bool {
    id == DEFAULT_AGENT
}

/// Writes each built-in agent whose `agent.md` the repo lacks, and its
/// playbooks when it has no `skills/` folder, and returns the files
/// written. Existing files are the user's and stay as they are.
pub fn seed(layout: &RepoLayout) -> Result<Vec<PathBuf>, String> {
    let mut written = Vec::new();
    for agent in BUILTIN_AGENTS {
        let id = agent.id;
        let dir = layout.agent_dir(id);
        if !layout.agent_md_path(id).is_file() {
            for (name, content) in agent.files {
                let path = dir.join(name);
                if write_new(&path, content)? {
                    written.push(path);
                }
            }
            log::info!("Added the built-in agent '{id}'");
        }
        let skills = dir.join(PLAYBOOKS_DIR);
        if agent.playbooks.is_empty() || skills.exists() {
            continue;
        }
        for (name, content) in agent.playbooks {
            let path = skills.join(format!("{name}.md"));
            if write_new(&path, content)? {
                written.push(path);
            }
        }
        log::info!("Added the playbooks of the built-in agent '{id}'");
    }
    Ok(written)
}

/// Writes Nandi's default triggers that the repo lacks and returns the
/// files written. Call it for a fresh install only, so a trigger the
/// person removed is never added again.
pub fn seed_triggers(layout: &RepoLayout) -> Result<Vec<PathBuf>, String> {
    let mut written = Vec::new();
    for (id, yaml) in DEFAULT_TRIGGERS {
        let path = layout.trigger_path(id);
        if write_new(&path, yaml)? {
            written.push(path);
        }
    }
    Ok(written)
}

/// Writes `path` unless it exists (a kept `instructions.md` stays).
fn write_new(path: &Path, content: &str) -> Result<bool, String> {
    if path.exists() {
        return Ok(false);
    }
    write_if_changed(path, content.as_bytes())
        .map_err(|e| format!("Failed to write {}: {e}", path.display()))?;
    Ok(true)
}

/// The commit that keeps the person's own files in the gold copy's history
/// before a reset to defaults changes them
pub const BEFORE_RESET_COMMIT: &str = "Keep Nandi's files before a reset to defaults";
/// The commit of a reset to defaults
pub const RESET_COMMIT: &str = "Reset Nandi to defaults";

/// The default agent as it ships: its agent.md (with its default settings),
/// the instructions.md template, and its playbooks
fn shipped_default() -> Result<(Agent, Vec<Playbook>), String> {
    let nandi = BUILTIN_AGENTS
        .iter()
        .find(|agent| is_default(agent.id))
        .ok_or("Nandi doesn't ship with this build")?;
    let shipped = |name: &str| {
        nandi
            .files
            .iter()
            .find(|(file, _)| *file == name)
            .map(|(_, content)| *content)
    };
    let skill = shipped(AGENT_FILE).ok_or("Nandi ships without an agent.md")?;
    let agent = Agent::from_files(
        AgentId::parse(DEFAULT_AGENT).map_err(|e| e.to_string())?,
        skill,
        shipped(INSTRUCTIONS_FILE),
    )
    .map_err(|e| format!("Nandi's shipped agent.md doesn't load: {e}"))?;
    let playbooks = nandi
        .playbooks
        .iter()
        .map(|(name, content)| Playbook::from_md(name, content))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("A shipped playbook doesn't load: {e}"))?;
    Ok((agent, playbooks))
}

/// Nandi's default triggers as they ship
fn shipped_triggers() -> Result<Vec<Trigger>, String> {
    DEFAULT_TRIGGERS
        .iter()
        .map(|(_, yaml)| Trigger::from_yaml(yaml))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("A shipped trigger doesn't load: {e}"))
}

/// Puts Nandi back as it ships (owner decision N-5): its agent.md, which
/// holds its model, network and other settings; the instructions.md
/// template; its playbooks, so playbooks the person added go; and its
/// default triggers (the morning digest and the mail check), even ones the
/// person removed. Its memory, runs, grants and other triggers stay.
///
/// The shipped files are written byte for byte and recorded
/// (`shipped_files::restore`), then projected and committed like any
/// gold-copy change. Two git commits: first the person's files as they are
/// ([`BEFORE_RESET_COMMIT`]), so nothing they wrote is lost, then the reset
/// ([`RESET_COMMIT`]) with the record. Without a git repository nothing
/// changes.
pub fn reset_default(store: &RepoStore, git: &GitService) -> Result<(), String> {
    let agents = &store.repos().agents;
    let owner = store.repos().load_manifest().ok().and_then(|m| m.owner);
    let relative = |paths: &[PathBuf]| -> Vec<String> {
        paths
            .iter()
            .filter_map(|path| store.layout().relative(path))
            .collect()
    };

    let mut files = agents.definition_files(DEFAULT_AGENT)?;
    files.extend(
        DEFAULT_TRIGGERS
            .iter()
            .map(|(id, _)| store.layout().trigger_path(id)),
    );
    git.commit_files(&relative(&files), BEFORE_RESET_COMMIT, owner.as_deref())?;

    // Both load, so nothing is written from a shipped file that doesn't
    let (_, playbooks) = shipped_default()?;
    let triggers = shipped_triggers()?;
    // The shipped set of playbooks: ones the person added go
    agents.replace_playbooks(DEFAULT_AGENT, &playbooks)?;
    // Then every file byte for byte as it ships, so the next update finds
    // them unedited
    shipped_files::restore(store.layout())?;
    store.commit(EntityKind::Agent, DEFAULT_AGENT)?;
    for trigger in &triggers {
        store.commit(EntityKind::Trigger, trigger.id().as_str())?;
    }

    files.extend(agents.definition_files(DEFAULT_AGENT)?);
    files.push(store.layout().shipped_path());
    files.sort();
    files.dedup();
    git.commit_files(&relative(&files), RESET_COMMIT, owner.as_deref())?;
    log::info!("Reset the default agent '{DEFAULT_AGENT}' to its shipped files");
    Ok(())
}

/// The "My role" line that says who the user is
const NAME_LINE: &str = "- **Name and title:**";

/// Nandi's "My role" with a mailbox owner's name and address
/// in its "Name and title" line, so every run knows who "me" is. The
/// template's placeholder is replaced; a line the user wrote gets the
/// address added. `None`: nothing to change (already there, or the user
/// removed the line).
pub fn with_mailbox_identity(
    instructions: &str,
    name: Option<&str>,
    email: &str,
) -> Option<String> {
    let email = email.trim();
    if email.is_empty() {
        return None;
    }
    let mut changed = false;
    let lines: Vec<String> = instructions
        .lines()
        .map(|line| {
            let Some(rest) = line.trim_start().strip_prefix(NAME_LINE) else {
                return line.to_string();
            };
            let rest = rest.trim();
            if rest
                .to_ascii_lowercase()
                .contains(&email.to_ascii_lowercase())
            {
                return line.to_string();
            }
            changed = true;
            let placeholder = rest.is_empty() || rest.starts_with("(e.g.");
            match (placeholder, name.map(str::trim).filter(|n| !n.is_empty())) {
                (true, Some(name)) => format!("{NAME_LINE} {name}, {email}"),
                (true, None) => format!("{NAME_LINE} {email}"),
                (false, _) => format!("{NAME_LINE} {rest}, {email}"),
            }
        })
        .collect();
    if !changed {
        return None;
    }
    let mut text = lines.join("\n");
    if instructions.ends_with('\n') {
        text.push('\n');
    }
    Some(text)
}

/// Writes the mailbox owner into Nandi's "My role" (see
/// [`with_mailbox_identity`]), through the agent repository
pub fn note_identity(store: &RepoStore, name: Option<&str>, email: &str) -> Result<bool, String> {
    let current = store.skill(DEFAULT_AGENT)?.instructions;
    let Some(updated) = with_mailbox_identity(&current, name, email) else {
        return Ok(false);
    };
    store
        .repos()
        .agents
        .save_instructions(DEFAULT_AGENT, &updated)
        .map_err(|e| e.to_string())?;
    store.commit(EntityKind::Agent, DEFAULT_AGENT)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::domain::trigger::Target;
    use crate::services::domain::TriggerId;
    use crate::services::repos::Repository;

    fn layout() -> (tempfile::TempDir, RepoLayout) {
        let tmp = tempfile::tempdir().unwrap();
        let layout = RepoLayout::new(tmp.path().join("repo"), tmp.path().join("trash"));
        (tmp, layout)
    }

    fn builtin(id: &str) -> &'static BuiltinAgent {
        BUILTIN_AGENTS.iter().find(|agent| agent.id == id).unwrap()
    }

    /// A built-in agent's shipped file
    fn file(agent: &BuiltinAgent, name: &str) -> &'static str {
        agent
            .files
            .iter()
            .find(|(file, _)| *file == name)
            .map(|(_, content)| *content)
            .unwrap()
    }

    fn shipped(id: &str) -> Agent {
        Agent::from_agent_md(AgentId::parse(id).unwrap(), file(builtin(id), AGENT_FILE)).unwrap()
    }

    #[test]
    fn seeds_every_builtin_agent_once() {
        let (_tmp, layout) = layout();
        let written = seed(&layout).unwrap();
        let playbooks = builtin(DEFAULT_AGENT).playbooks.len();
        assert_eq!(written.len(), 2 + playbooks, "{written:?}");
        assert!(layout.agent_md_path(DEFAULT_AGENT).is_file());
        assert!(layout.instructions_path(DEFAULT_AGENT).is_file());
        assert!(seed(&layout).unwrap().is_empty(), "nothing to add again");
    }

    #[test]
    fn nandi_is_the_default_agent() {
        assert_eq!(DEFAULT_AGENT, "nandi");
        assert!(is_default(DEFAULT_AGENT));
        assert!(!is_default("writer"));
        assert_eq!(builtin(DEFAULT_AGENT).id, DEFAULT_AGENT);
    }

    /// How a file outside this one would spell the default agent's ID: as
    /// a string, an Inbox thread, a grant, or an agent folder
    const ID_SPELLINGS: &[&str] = &[
        "\"nandi\"",
        "agent:nandi",
        "agent: nandi",
        "agents/nandi",
        "/nandi\"",
    ];

    /// Files where `"nandi"` names the app or the brand, never the agent:
    /// the log file, branch prefixes, the colour palette, the harness
    /// provider, the egress signer, a network label and a browser login
    /// fixture, a mounted folder named `nandi`
    const BRAND_FILES: &[&str] = &[
        "lib.rs",
        "runtime.rs",
        "types.rs",
        "services/auth/mod.rs",
        "services/domain/settings.rs",
        "services/egress/sigv4.rs",
        "services/harness/acp.rs",
        "services/harness/codex.rs",
        "services/network/mod.rs",
        // The Nandi page's view kind (`{ "kind": "nandi" }`), not the agent
        "services/help/tests.rs",
        "services/palette.rs",
        "services/pilots/browser.rs",
        "services/remote/git_ops.rs",
        "services/remote/mod.rs",
    ];

    fn rust_files(dir: &Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                rust_files(&path, found);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                found.push(path);
            }
        }
    }

    /// Code uses [`DEFAULT_AGENT`], so renaming the agent is a one-line
    /// change. A brand use of `"nandi"` goes in [`BRAND_FILES`].
    #[test]
    fn no_file_outside_this_one_spells_the_default_agent_id() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        let mut spelled = Vec::new();
        for path in files {
            let relative = path
                .strip_prefix(&src)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if relative == "services/builtin_agents.rs" {
                continue;
            }
            let brand = BRAND_FILES.contains(&relative.as_str());
            let text = std::fs::read_to_string(&path).unwrap();
            for (number, line) in text.lines().enumerate() {
                let hit = ID_SPELLINGS
                    .iter()
                    .filter(|spelling| !(brand && **spelling == "\"nandi\""))
                    .any(|spelling| line.contains(spelling));
                if hit {
                    spelled.push(format!("{relative}:{}: {}", number + 1, line.trim()));
                }
            }
        }
        assert!(
            spelled.is_empty(),
            "use builtin_agents::DEFAULT_AGENT instead:
{}",
            spelled.join(
                "
"
            )
        );
    }

    #[test]
    fn keeps_the_users_edits() {
        let (_tmp, layout) = layout();
        seed(&layout).unwrap();
        let skill = layout.agent_md_path(DEFAULT_AGENT);
        let edited = std::fs::read_to_string(&skill).unwrap() + "\nAlways answer in French.\n";
        std::fs::write(&skill, &edited).unwrap();
        seed(&layout).unwrap();
        assert_eq!(std::fs::read_to_string(&skill).unwrap(), edited);
    }

    #[test]
    fn restores_a_removed_skill_but_keeps_the_role() {
        let (_tmp, layout) = layout();
        seed(&layout).unwrap();
        std::fs::write(layout.instructions_path(DEFAULT_AGENT), "# My role\nDev\n").unwrap();
        std::fs::remove_file(layout.agent_md_path(DEFAULT_AGENT)).unwrap();
        assert_eq!(seed(&layout).unwrap().len(), 1, "the playbooks are there");
        assert_eq!(
            std::fs::read_to_string(layout.instructions_path(DEFAULT_AGENT)).unwrap(),
            "# My role\nDev\n"
        );
    }

    #[test]
    fn seeds_the_playbooks_once_and_keeps_the_users_changes() {
        let (_tmp, layout) = layout();
        seed(&layout).unwrap();
        let skills = layout.agent_dir(DEFAULT_AGENT).join(PLAYBOOKS_DIR);
        let pay = skills.join("pay-a-bill.md");
        std::fs::write(&pay, "my own").unwrap();
        std::fs::remove_file(skills.join("occasions.md")).unwrap();
        assert!(seed(&layout).unwrap().is_empty());
        assert_eq!(std::fs::read_to_string(&pay).unwrap(), "my own");
        assert!(
            !skills.join("occasions.md").exists(),
            "a removed one stays removed"
        );
        // An agent from before playbooks gets them once
        std::fs::remove_dir_all(&skills).unwrap();
        let written = seed(&layout).unwrap();
        assert_eq!(written.len(), builtin(DEFAULT_AGENT).playbooks.len());
        assert!(layout.agent_md_path(DEFAULT_AGENT).is_file());
    }

    #[test]
    fn the_default_triggers_are_nandis_and_on() {
        let triggers = shipped_triggers().unwrap();
        let ids: Vec<&str> = triggers.iter().map(|t| t.id().as_str()).collect();
        assert_eq!(ids, [MORNING_DIGEST, MAIL_CHECK, WEEKLY_RETRO]);
        for trigger in &triggers {
            assert_eq!(trigger.target(), &Target::Agent(nandi_id()));
            assert!(trigger.enabled(), "{} is on by default", trigger.id());
        }
    }

    #[test]
    fn seeds_the_default_triggers_without_overwriting_them() {
        let (_tmp, layout) = layout();
        assert_eq!(
            seed_triggers(&layout).unwrap().len(),
            DEFAULT_TRIGGERS.len()
        );
        let digest = layout.trigger_path(MORNING_DIGEST);
        std::fs::write(&digest, "edited").unwrap();
        assert!(seed_triggers(&layout).unwrap().is_empty());
        assert_eq!(std::fs::read_to_string(digest).unwrap(), "edited");
    }

    /// A seeded gold copy in a git repository, with its store
    fn gold_copy() -> (tempfile::TempDir, RepoStore, GitService) {
        let (tmp, layout) = layout();
        seed(&layout).unwrap();
        seed_triggers(&layout).unwrap();
        git2::Repository::init(&layout.root).unwrap();
        let git = GitService::new(&layout.root);
        let store = RepoStore::sqlite(
            crate::services::repos::Repos::new(layout),
            crate::db::Db::in_memory(),
        );
        store.load().unwrap();
        (tmp, store, git)
    }

    fn nandi_id() -> AgentId {
        AgentId::parse(DEFAULT_AGENT).unwrap()
    }

    /// The text of `path` in `commit`, or `None` when it isn't there
    fn file_in(repo: &git2::Repository, commit: &git2::Commit, path: &str) -> Option<String> {
        let entry = commit.tree().unwrap().get_path(Path::new(path)).ok()?;
        let blob = repo.find_blob(entry.id()).unwrap();
        Some(String::from_utf8(blob.content().to_vec()).unwrap())
    }

    #[test]
    fn a_reset_restores_the_shipped_files() {
        let (_tmp, store, git) = gold_copy();
        let agents = &store.repos().agents;
        let skill = store.layout().agent_md_path(DEFAULT_AGENT);
        let shipped_skill = std::fs::read_to_string(&skill).unwrap();
        let renamed = shipped_skill.replacen("name: Nandi", "name: My Nandi", 1);
        assert_ne!(renamed, shipped_skill);
        std::fs::write(&skill, renamed).unwrap();
        store.commit(EntityKind::Agent, DEFAULT_AGENT).unwrap();
        assert_eq!(store.display_name(DEFAULT_AGENT), "My Nandi");
        agents
            .save_instructions(DEFAULT_AGENT, "# My role\nDev\n")
            .unwrap();
        let own = Playbook::new("my-own", "Mine", "Always", "Do it my way.").unwrap();
        agents.save_playbook(DEFAULT_AGENT, &own, None).unwrap();
        agents.delete_playbook(DEFAULT_AGENT, "occasions").unwrap();
        let memory = agents.write_memory(DEFAULT_AGENT, "Likes tea\n").unwrap();

        reset_default(&store, &git).unwrap();

        let (shipped_agent, shipped_playbooks) = shipped_default().unwrap();
        let agent = agents.load(&nandi_id()).unwrap();
        assert_eq!(agent.to_agent_md(), shipped_agent.to_agent_md());
        assert_eq!(
            agent.to_instructions_md(),
            shipped_agent.to_instructions_md()
        );
        assert_eq!(store.display_name(DEFAULT_AGENT), "Nandi", "projected");
        let playbooks = agents.load_playbooks(DEFAULT_AGENT).unwrap().entities;
        let mut expected = shipped_playbooks;
        expected.sort_by(|a, b| a.name().cmp(b.name()));
        assert_eq!(playbooks, expected, "shipped ones back, the added one gone");
        assert_eq!(std::fs::read_to_string(memory).unwrap(), "Likes tea\n");
    }

    fn trigger_id(id: &str) -> TriggerId {
        TriggerId::parse(id).unwrap()
    }

    #[test]
    fn a_reset_restores_the_default_triggers_and_keeps_the_others() {
        let (_tmp, store, git) = gold_copy();
        let triggers = &store.repos().triggers;
        let digest = store.layout().trigger_path(MORNING_DIGEST);
        let earlier = std::fs::read_to_string(&digest)
            .unwrap()
            .replace("0 8 * * *", "0 6 * * *");
        std::fs::write(&digest, earlier).unwrap();
        store.commit(EntityKind::Trigger, MORNING_DIGEST).unwrap();
        triggers.delete(&trigger_id(MAIL_CHECK)).unwrap();
        store.commit(EntityKind::Trigger, MAIL_CHECK).unwrap();
        let own = Trigger::from_yaml(
            "id: my-own
name: Mine
enabled: true
source:
  type: cron
  config:
    schedule: \"0 9 * * 1\"
target:
  type: agent
  id: writer
",
        )
        .unwrap();
        triggers.save(&own).unwrap();
        store.commit(EntityKind::Trigger, "my-own").unwrap();

        reset_default(&store, &git).unwrap();

        for shipped in shipped_triggers().unwrap() {
            assert_eq!(triggers.load(shipped.id()).unwrap(), shipped);
        }
        assert_eq!(triggers.load(&trigger_id("my-own")).unwrap(), own);
    }

    #[test]
    fn a_reset_keeps_the_old_files_in_the_history() {
        let (_tmp, store, git) = gold_copy();
        let agents = &store.repos().agents;
        let own = Playbook::new("my-own", "Mine", "Always", "Do it my way.").unwrap();
        agents.save_playbook(DEFAULT_AGENT, &own, None).unwrap();
        agents
            .save_instructions(DEFAULT_AGENT, "# My role\nDev\n")
            .unwrap();

        reset_default(&store, &git).unwrap();

        let repo = git2::Repository::open(&store.layout().root).unwrap();
        let reset = repo.head().unwrap().peel_to_commit().unwrap();
        assert_eq!(reset.message(), Some(RESET_COMMIT));
        let before = reset.parent(0).unwrap();
        assert_eq!(before.message(), Some(BEFORE_RESET_COMMIT));

        let playbook = format!("{}/skills/my-own.md", agent_path(&store));
        let role = format!("{}/{INSTRUCTIONS_FILE}", agent_path(&store));
        assert!(
            file_in(&repo, &before, &playbook).is_some(),
            "kept in history"
        );
        assert_eq!(
            file_in(&repo, &before, &role).as_deref(),
            Some("# My role\nDev\n")
        );
        assert_eq!(file_in(&repo, &reset, &playbook), None);
        assert!(git.status().unwrap().files.is_empty(), "all committed");
    }

    #[test]
    fn a_reset_needs_the_gold_copys_history() {
        let (_tmp, layout) = layout();
        seed(&layout).unwrap();
        let git = GitService::new(&layout.root);
        let store = RepoStore::sqlite(
            crate::services::repos::Repos::new(layout),
            crate::db::Db::in_memory(),
        );
        store.load().unwrap();
        let skill = store.layout().agent_md_path(DEFAULT_AGENT);
        let edited = std::fs::read_to_string(&skill).unwrap() + "\nMy own words.\n";
        std::fs::write(&skill, &edited).unwrap();

        let error = reset_default(&store, &git).unwrap_err();
        assert!(error.contains("isn't a git repository"), "{error}");
        assert_eq!(std::fs::read_to_string(&skill).unwrap(), edited);
    }

    /// Nandi's folder, relative to the repo root
    fn agent_path(store: &RepoStore) -> String {
        store
            .layout()
            .relative(&store.layout().agent_dir(DEFAULT_AGENT))
            .unwrap()
    }

    fn shipped_playbooks() -> Vec<crate::services::domain::playbook::Playbook> {
        BUILTIN_AGENTS
            .iter()
            .flat_map(|agent| agent.playbooks.iter())
            .map(|(name, content)| {
                crate::services::domain::playbook::Playbook::from_md(name, content)
                    .unwrap_or_else(|e| panic!("{name}: {e}"))
            })
            .collect()
    }

    #[test]
    fn the_shipped_playbooks_parse_and_stay_short() {
        let playbooks = shipped_playbooks();
        assert_eq!(playbooks.len(), 14);
        crate::services::domain::playbook::check_unique(&playbooks).unwrap();
        for playbook in &playbooks {
            // The domain caps them at 900: a playbook loads only when needed
            assert!(
                playbook.words() <= 900,
                "{}: {} words",
                playbook.name(),
                playbook.words()
            );
        }
    }

    /// A playbook only names tools that exist: a backticked snake_case name
    /// is a known tool (a connector's or the browser's with its prefix) or
    /// an agent.md key, like the Studio guides
    #[test]
    fn the_shipped_playbooks_name_only_real_tools() {
        use crate::services::{a2a, email, requests, workspace};
        let known = crate::services::studio::guides::known_names();
        let browser_tools = [
            "browser_navigate",
            "browser_navigate_back",
            "browser_snapshot",
            "browser_click",
            "browser_type",
            "browser_fill_form",
            "browser_select_option",
            "browser_wait_for",
            "browser_tabs",
            "browser_take_screenshot",
            "browser_close",
            crate::services::pilots::handover::TOOL,
        ];
        // The arguments of the work and people tools (`message_id`, …)
        let arguments: Vec<String> = requests::tool::offered(DEFAULT_AGENT)
            .into_iter()
            .chain(
                ["todo_add", "todo_list", "todo_done"]
                    .iter()
                    .filter_map(|n| crate::services::gateway::todos::tool::spec(n)),
            )
            .chain(
                [a2a::people::FIND_PEOPLE, a2a::people::MY_REQUESTS]
                    .iter()
                    .filter_map(|n| a2a::people::spec(n)),
            )
            .filter_map(|spec| spec.input_schema["properties"].as_object().cloned())
            .flat_map(|properties| properties.keys().cloned().collect::<Vec<_>>())
            .collect();
        let is_known = |name: &str| {
            known.contains(name)
                || arguments.iter().any(|a| a == name)
                || email::tool::is_mail_tool(name)
                || workspace::tool::is_workspace_tool(name)
                || requests::tool::is_work_tool(name)
                || crate::services::gateway::todos::tool::is_todo_tool(name)
                || crate::services::problems::tool::is_problems_tool(name)
                || crate::services::help::tool::is_help_tool(name)
                || crate::services::settings_chat::is_settings_tool(name)
                || crate::services::agent_pages::is_show_page(name)
                || a2a::people::is_people_tool(name)
                || a2a::supervise::is_supervise_tool(name)
                || name == a2a::clarification::ASK_REQUESTER_TOOL
                || crate::services::inbox::tool::is_decision_tool(name)
                || crate::services::retro::tool::is_retro_tool(name)
        };
        let names =
            regex::Regex::new(r"`([a-z][a-z0-9]*(?:__?[a-z0-9]+)+)(?:\.[a-z_]+)?:?`").unwrap();
        for playbook in shipped_playbooks() {
            for name in names
                .captures_iter(playbook.body())
                .map(|c| c[1].to_string())
            {
                let ok = match name.split_once("__") {
                    Some(("pilot_browser", tool)) => browser_tools.contains(&tool),
                    Some(("filesystem", tool)) => known.contains(tool),
                    Some(_) => false,
                    None => is_known(&name),
                };
                assert!(ok, "{} names unknown `{name}`", playbook.name());
            }
        }
    }

    /// The words of an agent.md body (after the frontmatter)
    fn body_words(agent_md: &str) -> usize {
        let (_, body) = crate::services::domain::agent::split_frontmatter(agent_md).unwrap();
        body.split_whitespace().count()
    }

    #[test]
    fn the_shipped_skills_parse_and_stay_short() {
        assert_eq!(shipped(DEFAULT_AGENT).name(), "Nandi");
        for agent in BUILTIN_AGENTS {
            let words = body_words(file(agent, AGENT_FILE));
            assert!(words <= 900, "{}: {words} words", agent.id);
            assert!(
                shipped(agent.id).model().is_none(),
                "{} sets no model",
                agent.id
            );
        }
    }

    #[test]
    fn nandi_may_delegate_and_asks_before_each_call() {
        let agent = shipped(DEFAULT_AGENT);
        let tools = agent.capabilities().tools();
        assert!(
            tools
                .allowed()
                .is_some_and(|t| t.iter().any(|t| t == "delegate_to_agent")),
            "Nandi's tool list includes delegate_to_agent"
        );
        assert!(crate::services::a2a::settings::outbound_allowed(&agent));
        assert!(tools
            .declared_approvals()
            .is_some_and(|t| t.iter().any(|t| t == "delegate_to_agent")));
        // The supervisor playbook ships beside the others
        assert!(shipped_playbooks()
            .iter()
            .any(|p| p.name() == "supervise-agents"));
        let body = body_words(file(builtin(DEFAULT_AGENT), AGENT_FILE));
        assert!(body <= 900, "{body} words");
    }

    /// agent.md loads on every turn, so it stays small: the rest is a
    /// playbook, fetched with `skill_get` when the work calls for it
    #[test]
    fn nandis_agent_md_stays_small_and_names_real_playbooks() {
        let agent_md = file(builtin(DEFAULT_AGENT), AGENT_FILE);
        let words = body_words(agent_md);
        assert!(words <= 600, "agent.md body is {words} words");
        let names: Vec<String> = shipped_playbooks()
            .iter()
            .map(|p| p.name().to_string())
            .collect();
        let section = agent_md
            .split("## Playbooks")
            .nth(1)
            .and_then(|s| s.split("## Output").next())
            .expect("agent.md has a Playbooks section");
        let named: Vec<&str> = section
            .lines()
            .filter(|line| line.starts_with('|'))
            .flat_map(|line| line.split('`').skip(1).step_by(2))
            .collect();
        assert!(named.len() >= 5, "agent.md names its playbooks: {named:?}");
        for name in named {
            assert!(names.iter().any(|n| n == name), "no playbook `{name}`");
        }
    }

    #[test]
    fn nandi_browses_with_the_visible_browser() {
        let agent = shipped(DEFAULT_AGENT);
        let caps = agent.capabilities();
        let pilots: Vec<String> = caps
            .pilots()
            .iter()
            .map(|p| p.as_str().to_string())
            .collect();
        assert_eq!(pilots, ["browser"], "the visible browser, never headless");
        // Clicking and typing run; submitting, secrets, uploads and paying ask
        assert_eq!(caps.pilot_options("browser").unwrap().allow, ["interact"]);
        assert!(caps.network().allow.is_empty(), "the user allows each site");
    }

    #[test]
    fn the_mailbox_owner_goes_into_my_role() {
        let template = file(builtin(DEFAULT_AGENT), INSTRUCTIONS_FILE);
        let filled =
            with_mailbox_identity(template, Some("Dev Chechi"), "dev@company.com").unwrap();
        assert!(filled.contains("- **Name and title:** Dev Chechi, dev@company.com\n"));
        assert!(!filled.contains("(e.g. \"Dev, platform engineering lead\")"));
        // The rest of the template stays
        assert!(filled.contains("- **Team and manager:**"));
        // Once there, nothing changes; a second mailbox adds its address
        assert_eq!(
            with_mailbox_identity(&filled, Some("Dev"), "DEV@company.com"),
            None
        );
        let both = with_mailbox_identity(&filled, Some("Dev"), "dev@gmail.com").unwrap();
        assert!(both.contains("Dev Chechi, dev@company.com, dev@gmail.com"));
        // The user's own words are kept
        let own = "# My role\n- **Name and title:** Dev, platform lead\n";
        assert_eq!(
            with_mailbox_identity(own, None, "dev@company.com").unwrap(),
            "# My role\n- **Name and title:** Dev, platform lead, dev@company.com\n"
        );
        // A role without the line is left alone
        assert_eq!(
            with_mailbox_identity("# My role\nDev\n", None, "d@x.com"),
            None
        );
    }
}
