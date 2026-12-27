//! Agent runtime containers: sandboxed MCP tool servers, one per agent.
//!
//! Each container gets:
//! - the agent folder at `/agent/skill` (read-only) and a persistent workdir
//!   from `~/.nandi/local/work/<id>` at `/agent/workdir` (read-write), as
//!   [`AgentUser`] (the host user's uid on a Linux engine);
//! - only the internal `nandi-agents` network, whose one way out is the
//!   egress relay ([`crate::services::egress::relay`]), and no published
//!   ports: the host runs the tool server over `docker exec -i` stdio
//!   ([`crate::mcp_client`]);
//! - a proxy token for the host egress proxy (LLM, AWS, HTTP) — never a
//!   provider API key or long-term AWS key. `sts`-mode agents also get
//!   short-lived AWS credentials scoped to their agent.md grants.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use bollard::models::ContainerCreateBody;
use bollard::query_parameters::{CreateContainerOptions, RemoveContainerOptions};
use bollard::Docker;

use crate::sandbox::{self, SandboxSpec, Tmpfs, DEFAULT_CPU, DEFAULT_MEMORY_MB};
use crate::services::agents::{SkillConfig, AGENT_ID_LABEL, INSTANCE_LABEL};
use crate::services::egress::relay::{self, RelayImage};
use crate::services::egress::EgressState;
use crate::services::problems::{self, ProblemCode, Report};
use crate::utils::nandi_config;

/// Nandi's own sandbox images, as published to GitHub's container registry
/// by `.github/workflows/images.yml` and pinned to this app's
/// [`SANDBOX_VERSION`] (`sandbox-<version>`, never `latest`). The app pulls
/// them when missing (`services::images::ensure`); the advanced local build
/// tags the same name. The one place their names live.
/// The tool server of Nandi's own agents (`runtimes/nandi-runtime`)
pub const DEFAULT_RUNTIME_IMAGE: &str = "ghcr.io/vaultdbai/nandi-runtime:sandbox-7";
/// The harness container (`runtimes/nandi-harness`): Node and the harness
/// CLIs, nothing of Nandi's own. Claude Code is fetched on first use into a
/// volume (`services::images::tools`)
pub const HARNESS_IMAGE: &str = "ghcr.io/vaultdbai/nandi-harness:sandbox-7";
/// Where published MCP connectors run (`runtimes/nandi-connectors`): Node
/// LTS, Python and uv, nothing else
pub const CONNECTORS_IMAGE: &str = "ghcr.io/vaultdbai/nandi-connectors:sandbox-7";

/// Who an agent container runs as: the containers that write the host's
/// folders (its workdir, shared folders it may write).
///
/// On Docker Desktop (Windows, macOS) the image's uid 1000: its file
/// sharing makes bind mounts writable to it. On a Linux engine a bind
/// mount keeps the host's ownership, so the agent runs as the host user's
/// own uid and gid: what the user owns is writable to their agent as to
/// them, and nothing is opened up to anyone else (making the folders
/// writable for uid 1000 instead would hand them to whoever is uid 1000
/// on that machine). Nandi running as root keeps 1000: never root inside.
/// The container has no passwd entry for that uid, so `HOME` and `USER`
/// are set ([`AgentUser::env`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentUser {
    pub uid: u32,
    pub gid: u32,
}

impl AgentUser {
    /// The images' own user (`agent`, `node`): uid 1000. Containers that
    /// write nothing of the host's (the relay, connectors, tool installs)
    /// run as it, set so the uid never depends on the image alone
    pub const IMAGE: Self = Self {
        uid: 1000,
        gid: 1000,
    };

    /// This host's agent user (see [`AgentUser`])
    pub fn current() -> Self {
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::MetadataExt;
            // `/proc/self` belongs to this process's user and group
            if let Ok(own) = std::fs::metadata("/proc/self") {
                if own.uid() != 0 {
                    return Self {
                        uid: own.uid(),
                        gid: own.gid(),
                    };
                }
            }
        }
        Self::IMAGE
    }

    /// Docker's `--user` value
    pub fn user(self) -> String {
        format!("{}:{}", self.uid, self.gid)
    }

    /// A home tmpfs's mount options, owned by this user
    pub fn home_tmpfs(self, options: &str) -> String {
        format!("{options},uid={},gid={}", self.uid, self.gid)
    }

    /// `HOME` (the home tmpfs) and `USER`: a uid with no passwd entry
    /// would get `HOME=/`, on the read-only root
    pub fn env(home: &str, user: &str) -> [String; 2] {
        [format!("HOME={home}"), format!("USER={user}")]
    }
}

/// The native container's home, a tmpfs like `/tmp`: the root filesystem
/// is read-only, so these are its writable scratch places besides the
/// workdir and shared folders
const HOME: &str = "/home/agent";

/// A running agent container; its tool server is reached with
/// `docker exec` ([`crate::mcp_client::McpSession::connect`])
#[derive(Debug, Clone)]
pub struct AgentContainer {
    pub container_id: String,
}

/// Per-agent bearer tokens accepted by the host LLM proxy, so a request's
/// agent is known from its credential rather than from what it claims.
#[derive(Debug, Clone, Default)]
pub struct ProxyTokens(Arc<RwLock<HashMap<String, String>>>);

impl ProxyTokens {
    /// Issues a fresh token for `agent_id`, revoking any previous one.
    pub fn issue(&self, agent_id: &str) -> String {
        let token = new_token();
        let mut tokens = self.0.write().unwrap_or_else(|e| e.into_inner());
        tokens.retain(|_, agent| agent != agent_id);
        tokens.insert(token.clone(), agent_id.to_string());
        token
    }

    /// A token for `identity` that lives only as long as the guard: for a
    /// build or an install, which are not agents. Dropping the guard revokes
    /// this token (and no other).
    pub fn issue_temporary(&self, identity: &str) -> TemporaryToken {
        TemporaryToken {
            token: self.issue(identity),
            tokens: self.clone(),
        }
    }

    pub fn revoke(&self, agent_id: &str) {
        let mut tokens = self.0.write().unwrap_or_else(|e| e.into_inner());
        tokens.retain(|_, agent| agent != agent_id);
    }

    /// The agent a token was issued to, if it's still valid.
    pub fn agent_for(&self, token: &str) -> Option<String> {
        let tokens = self.0.read().unwrap_or_else(|e| e.into_inner());
        tokens.get(token).cloned()
    }

    /// `(token, agent)` for the first valid token `matches` accepts (an AWS
    /// client names its token by a digest: `aws_sigv4_proxy`).
    pub fn token_where(&self, matches: impl Fn(&str) -> bool) -> Option<(String, String)> {
        let tokens = self.0.read().unwrap_or_else(|e| e.into_inner());
        tokens
            .iter()
            .find(|(token, _)| matches(token))
            .map(|(token, agent)| (token.clone(), agent.clone()))
    }
}

/// A proxy token revoked when dropped ([`ProxyTokens::issue_temporary`]).
/// No `Debug`: the token never goes in a log.
pub struct TemporaryToken {
    token: String,
    tokens: ProxyTokens,
}

impl TemporaryToken {
    pub fn token(&self) -> &str {
        &self.token
    }
}

impl Drop for TemporaryToken {
    fn drop(&mut self) {
        self.tokens
            .0
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.token);
    }
}

/// 244 random bits from two v4 UUIDs.
fn new_token() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

/// `nandi-agent-<instance tag>-<agent id>`: per agent and per Nandi
pub fn container_name(agent_id: &str) -> String {
    format!("nandi-agent-{}-{agent_id}", nandi_config::instance_tag())
}

fn connect_docker() -> Result<Docker, String> {
    Docker::connect_with_local_defaults().map_err(|e| {
        log::error!("Failed to connect to Docker: {e}");
        format!("Docker is not available: {e}")
    })
}

/// Whether `image` exists locally and was built for this sandbox
/// ([`image_is_current`]). `Err` if Docker isn't reachable.
pub async fn image_present(image: &str) -> Result<bool, String> {
    let docker = connect_docker()?;
    docker
        .ping()
        .await
        .map_err(|e| format!("Docker is not responding: {e}"))?;
    Ok(match docker.inspect_image(image).await {
        Ok(info) => image_is_current(info.config.and_then(|c| c.labels).as_ref()),
        Err(_) => false,
    })
}

/// The `SANDBOX_LABEL` our Dockerfiles set. Raised when the containers
/// need something new from the image (read-only root, stdio tools), so an
/// image built for an older Nandi is rebuilt rather than half-working.
pub const SANDBOX_VERSION: u32 = 7;
pub const SANDBOX_LABEL: &str = "org.nandi.sandbox";

/// Whether an image's labels say it was built for [`SANDBOX_VERSION`] or later
pub fn image_is_current(labels: Option<&HashMap<String, String>>) -> bool {
    labels
        .and_then(|labels| labels.get(SANDBOX_LABEL))
        .and_then(|version| version.parse::<u32>().ok())
        .is_some_and(|version| version >= SANDBOX_VERSION)
}

/// Starts a fresh runtime container for `skill`, replacing any previous one
/// (its tokens died with the previous app session).
pub async fn start_container(
    skill: &SkillConfig,
    proxy_token: &str,
    egress: &EgressState,
) -> Result<AgentContainer, String> {
    let result = create_container(skill, proxy_token, egress).await;
    let source = format!("container:{}", skill.id);
    match &result {
        Ok(_) => problems::clear_source(&source),
        // A download or network step that failed already said so
        Err(e) => {
            problems::report_unless_known(Report::new(source, ProblemCode::ContainerStartFailed, e))
        }
    }
    result
}

/// The image `skill` runs in, ready: Nandi's default (pulled when missing
/// or older, progress on `images://pull`), a ready `image:` (pulled, never
/// built) or the person's `base_image:` with Nandi's layer built on top
/// (`services::images::layer`, progress on `images://agent`)
async fn agent_image(skill: &SkillConfig) -> Result<String, String> {
    image_for_agent(
        &skill.id,
        skill.image.as_deref(),
        skill.base_image.as_deref(),
    )
    .await
}

/// [`agent_image`] from the two agent.md fields, so Settings › Image can
/// get a choice ready before it's saved
pub(crate) async fn image_for_agent(
    agent_id: &str,
    image: Option<&str>,
    base_image: Option<&str>,
) -> Result<String, String> {
    use crate::services::images::{self, layer, SandboxImage};
    if base_image.is_none() && image.is_none_or(|i| i == DEFAULT_RUNTIME_IMAGE) {
        images::ensure(SandboxImage::Runtime).await?;
        return Ok(DEFAULT_RUNTIME_IMAGE.to_string());
    }
    layer::ensure_for_agent(agent_id, image, base_image).await
}

async fn create_container(
    skill: &SkillConfig,
    proxy_token: &str,
    egress: &EgressState,
) -> Result<AgentContainer, String> {
    // A sandbox reset in progress finishes first
    let _start = crate::services::egress::reset::starting().await;
    let docker = connect_docker()?;
    let image = agent_image(skill).await?;
    let image = image.as_str();

    let name = container_name(&skill.id);
    remove(&docker, &name).await;

    let workdir = nandi_config::work_dir()?.join(&skill.id);
    tokio::fs::create_dir_all(&workdir)
        .await
        .map_err(|e| format!("Failed to create workdir {}: {e}", workdir.display()))?;
    // Where its pages go (`agent_pages`); `show_page` serves them
    let _ = tokio::fs::create_dir_all(workdir.join(crate::services::agent_pages::FOLDER)).await;

    // Before creating anything: an AWS agent without AWS access fails here
    let egress_env = egress.container_env(skill, proxy_token).await?;
    // An AWS agent's generated configs and keys-mode helper (no keys),
    // bound read-only
    let aws_dir =
        crate::services::egress::aws_helper_dir(skill)?.map(|dir| dir.display().to_string());
    // Its network and the relay out of it, or it doesn't start at all. A
    // network pruned under it fails the first try: Nandi's container is
    // removed, the network made again and the container created afresh.
    let workdir = workdir.display().to_string();
    let mut retried = false;
    let created = loop {
        relay::ensure_ready(RelayImage::Runtime).await?;
        let config = container_config_with(
            skill,
            image,
            &workdir,
            egress_env.clone(),
            aws_dir.as_deref(),
        );
        match create_and_start(&docker, &name, config).await {
            Ok(created) => break created,
            Err(e) if relay::should_recreate(&e, retried) => {
                log::warn!("The agent network was gone ({e}); making it again");
                remove(&docker, &name).await;
                retried = true;
            }
            Err(e) => return Err(e),
        }
    };
    log::info!("Started runtime container {name} for agent '{}'", skill.id);
    if !skill.ports.is_empty() {
        // On 127.0.0.1 only; a port that can't open never stops the run
        crate::services::agent_ports::open_for(
            &docker,
            &skill.id,
            &name,
            &created.id,
            &relay::agent_network(),
            &skill.ports,
        )
        .await;
    }
    Ok(AgentContainer {
        container_id: created.id,
    })
}

async fn create_and_start(
    docker: &Docker,
    name: &str,
    config: ContainerCreateBody,
) -> Result<bollard::models::ContainerCreateResponse, String> {
    let options = CreateContainerOptions {
        name: Some(name.to_string()),
        ..Default::default()
    };
    let created = docker
        .create_container(Some(options), config)
        .await
        .map_err(|e| format!("Failed to create the agent container: {e}"))?;
    if let Err(e) = docker.start_container(&created.id, None).await {
        // Don't leak a half-started container
        remove(docker, &created.id).await;
        return Err(format!("Failed to start the agent container: {e}"));
    }
    Ok(created)
}

/// Stops and removes the container. Errors are logged; the container may
/// already be gone.
pub async fn stop_container(container_id: &str) {
    if let Ok(docker) = connect_docker() {
        crate::services::agent_ports::close_for(&docker, container_id).await;
        remove(&docker, container_id).await;
    }
}

/// Whether Docker reports the container as running. A missing container is
/// `Ok(false)`; `Err` means Docker couldn't be asked.
pub async fn container_running(container_id: &str) -> Result<bool, String> {
    let docker = connect_docker()?;
    match docker.inspect_container(container_id, None).await {
        Ok(info) => Ok(info.state.and_then(|s| s.running).unwrap_or(false)),
        Err(bollard::errors::Error::DockerResponseServerError {
            status_code: 404, ..
        }) => Ok(false),
        Err(e) => Err(format!("Failed to inspect container {container_id}: {e}")),
    }
}

async fn remove(docker: &Docker, name_or_id: &str) {
    let options = RemoveContainerOptions {
        force: true,
        ..Default::default()
    };
    match docker.remove_container(name_or_id, Some(options)).await {
        Ok(()) => log::debug!("Removed container {name_or_id}"),
        Err(bollard::errors::Error::DockerResponseServerError {
            status_code: 404, ..
        }) => {}
        Err(e) => log::warn!("Failed to remove container {name_or_id}: {e}"),
    }
}

/// [`container_config_with`] for an agent with no AWS helper folder
#[cfg(test)]
fn container_config(
    skill: &SkillConfig,
    image: &str,
    workdir: &str,
    egress_env: Vec<String>,
) -> ContainerCreateBody {
    container_config_with(skill, image, workdir, egress_env, None)
}

/// The container for `skill`. `aws_dir`: the host folder with an AWS
/// agent's generated configs and helper, bound read-only at `/agent/aws`
/// (`egress::aws_helper`); the config is generated, so a host `~/.aws`
/// never reaches the container.
fn container_config_with(
    skill: &SkillConfig,
    image: &str,
    workdir: &str,
    egress_env: Vec<String>,
    aws_dir: Option<&str>,
) -> ContainerCreateBody {
    // The company CA for the registries (slice 2.9i), when one is in effect
    let company_ca = crate::services::egress::container_ca(HOME);
    let mut spec = SandboxSpec::new(image)
        .label(AGENT_ID_LABEL, &skill.id)
        .label(INSTANCE_LABEL, nandi_config::instance_tag())
        .user(AgentUser::current())
        // Internal: no route out but the relay, no published ports
        .network(&relay::agent_network())
        // Reaps what the shell tool leaves behind
        .init()
        .bind(
            &skill.dir.display().to_string(),
            "/agent/skill",
            sandbox::Access::ReadOnly,
        )
        .bind(workdir, "/agent/workdir", sandbox::Access::ReadWrite)
        .tmpfs(Tmpfs::scratch("/tmp", 256))
        .tmpfs(Tmpfs::home(HOME, 64))
        .memory_mb(skill.memory_mb.unwrap_or(DEFAULT_MEMORY_MB))
        .cpus(skill.cpu.unwrap_or(DEFAULT_CPU))
        // The agent's own variables first: Docker keeps the last value of a
        // name, so Nandi's win (validation already refuses a collision)
        .env(
            skill
                .env
                .iter()
                .map(|(name, value)| format!("{name}={value}"))
                .chain(std::iter::once(format!("NANDI_AGENT_ID={}", skill.id)))
                .chain(AgentUser::env(HOME, "agent"))
                .chain(
                    skill
                        .shell_timeout_s
                        .map(|seconds| format!("NANDI_SHELL_TIMEOUT_SECONDS={seconds}")),
                )
                .chain(egress_env)
                // Only Nandi's image joins the CA into the bundle these point
                // at; a business image keeps its own bundle
                .chain(
                    company_ca
                        .iter()
                        .filter(|_| image == DEFAULT_RUNTIME_IMAGE)
                        .flat_map(|ca| ca.bundle_env.clone()),
                ),
        );
    if let Some(ca) = &company_ca {
        spec = spec.bind(
            &ca.source,
            crate::services::egress::company_ca::TARGET,
            sandbox::Access::ReadOnly,
        );
    }
    if let Some(aws_dir) = aws_dir {
        spec = spec.bind(
            aws_dir,
            crate::services::egress::aws_helper::MOUNT,
            sandbox::Access::ReadOnly,
        );
    }
    // Its shared folders, read-only unless it may write (`agent_folders`)
    for folder in folder_mounts(&skill.folders) {
        spec = spec.bind(
            &folder.source,
            &folder.target,
            sandbox::Access::read_only_if(folder.read_only),
        );
    }
    spec.to_bollard()
}

/// Where an agent's shared folders appear in its container
pub const FOLDERS_MOUNT: &str = "/agent/folders";

/// A shared folder bound into an agent's container
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderMount {
    /// On the host
    pub source: String,
    /// `/agent/folders/<id>`
    pub target: String,
    pub read_only: bool,
}

/// Why a shared folder is not in the container
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderSkip {
    /// Nothing is there, or it isn't a folder
    Missing,
    /// A network share (`\\server\share`, or a mapped drive that is one):
    /// Docker Desktop can't bind-mount it
    NetworkShare,
    /// Writable, and it holds Nandi's own files (the home folder, or
    /// `~/.nandi`): an agent could rewrite its own agent.md
    NandiOwn,
}

/// A shared folder left out of the container, and why
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedFolder {
    pub id: String,
    pub path: String,
    pub reason: FolderSkip,
}

/// The Docker source for a resolved host path: Windows' verbatim
/// `\\?\C:\...` loses its prefix (Docker refuses it); a network share is
/// skipped
fn mount_source(resolved: &str) -> Result<String, FolderSkip> {
    const VERBATIM: &str = r"\\?\";
    let network = match resolved.strip_prefix(VERBATIM) {
        Some(rest) => rest
            .get(..4)
            .is_some_and(|head| head.eq_ignore_ascii_case(r"UNC\")),
        None => resolved.starts_with(r"\\") || resolved.starts_with("//"),
    };
    if network {
        return Err(FolderSkip::NetworkShare);
    }
    Ok(resolved
        .strip_prefix(VERBATIM)
        .unwrap_or(resolved)
        .to_string())
}

/// What each shared folder becomes: a mount when it exists on the host
/// (`~` expanded) and Docker can bind it, otherwise a skip with the reason.
/// Pure: it reports nothing.
pub fn plan_folders(
    folders: &[crate::services::connectors::folders::SharedFolder],
) -> (Vec<FolderMount>, Vec<SkippedFolder>) {
    plan_folders_in(
        folders,
        crate::services::connectors::folders::own_dir().as_deref(),
    )
}

/// [`plan_folders`] with Nandi's own folder (`nandi`) named
fn plan_folders_in(
    folders: &[crate::services::connectors::folders::SharedFolder],
    nandi: Option<&std::path::Path>,
) -> (Vec<FolderMount>, Vec<SkippedFolder>) {
    use crate::services::connectors::folders::{writes_into_nandi, Access};
    let mut mounts = Vec::new();
    let mut skipped = Vec::new();
    for folder in folders {
        let skip = |reason| SkippedFolder {
            id: folder.id.clone(),
            path: folder.path.clone(),
            reason,
        };
        let path = crate::services::connectors::expand_home(&folder.path);
        let Some(resolved) = std::fs::canonicalize(path).ok().filter(|p| p.is_dir()) else {
            skipped.push(skip(FolderSkip::Missing));
            continue;
        };
        // Never writable over Nandi's own files; read-only is fine
        if writes_into_nandi(&resolved, folder.access, nandi) {
            skipped.push(skip(FolderSkip::NandiOwn));
            continue;
        }
        match mount_source(&resolved.display().to_string()) {
            Ok(source) => mounts.push(FolderMount {
                source,
                target: format!("{FOLDERS_MOUNT}/{}", folder.id),
                read_only: folder.access != Access::Write,
            }),
            Err(reason) => skipped.push(skip(reason)),
        }
    }
    (mounts, skipped)
}

/// The mounts for an agent's shared folders (see [`plan_folders`])
pub fn folder_mounts(
    folders: &[crate::services::connectors::folders::SharedFolder],
) -> Vec<FolderMount> {
    plan_folders(folders).0
}

/// Whether two mount sets differ (order doesn't matter): a container made
/// with one lacks what the other adds
pub fn mounts_differ(a: &[FolderMount], b: &[FolderMount]) -> bool {
    let sorted = |mounts: &[FolderMount]| {
        let mut mounts = mounts.to_vec();
        mounts.sort_by(|x, y| x.target.cmp(&y.target));
        mounts
    };
    sorted(a) != sorted(b)
}

/// [`folder_mounts`] for a run, putting each folder that can't be mounted on
/// Home with the fix, and clearing the ones that mount again
pub fn folder_mounts_reporting(
    agent_id: &str,
    folders: &[crate::services::connectors::folders::SharedFolder],
) -> Vec<FolderMount> {
    use crate::services::problems::{self, ProblemCode, Report};
    let (mounts, skipped) = plan_folders(folders);
    let source = |id: &str| format!("folder:{agent_id}:{id}");
    for mount in &mounts {
        if let Some(id) = mount.target.strip_prefix(&format!("{FOLDERS_MOUNT}/")) {
            problems::clear_source(&source(id));
        }
    }
    for folder in &skipped {
        let why = match folder.reason {
            FolderSkip::Missing => "it isn't there, or isn't a folder",
            FolderSkip::NetworkShare => "Docker can't mount network drives",
            FolderSkip::NandiOwn => {
                "it holds Nandi's own files, so it can only be shared read-only"
            }
        };
        problems::report(Report::new(
            source(&folder.id),
            ProblemCode::SharedFolderUnavailable,
            format!(
                "The shared folder \"{}\" ({}) isn't in the agent {agent_id}: {why}.",
                folder.id, folder.path
            ),
        ));
    }
    mounts
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn skill() -> SkillConfig {
        SkillConfig {
            id: "writer".into(),
            dir: PathBuf::from("/home/u/.nandi/agents/writer"),
            model: "claude:claude-sonnet-5".into(),
            image: None,
            base_image: None,
            ports: Vec::new(),
            env: Default::default(),
            memory_mb: None,
            cpu: None,
            shell_timeout_s: None,
            instructions: String::new(),
            allowed_tools: None,
            requires_approval: vec![],
            capabilities: Default::default(),
            folders: Vec::new(),
            denied_tools: vec![],
            connectors: vec![],
            connectors_on_host: vec![],
            pilots: vec![],
            browser_refusals: vec![],
            policies: vec![],
            model_rules: vec![],
            connector_forbid: vec![],
            connector_ask: vec![],
        }
    }

    #[test]
    fn proxy_tokens_map_to_agents_and_rotate() {
        let tokens = ProxyTokens::default();
        let first = tokens.issue("a");
        let other = tokens.issue("b");

        assert_eq!(tokens.agent_for(&first).as_deref(), Some("a"));
        let second = tokens.issue("a");
        assert!(tokens.agent_for(&first).is_none(), "old token revoked");
        assert_eq!(tokens.agent_for(&second).as_deref(), Some("a"));

        tokens.revoke("a");
        assert!(tokens.agent_for(&second).is_none());
        assert_eq!(tokens.agent_for(&other).as_deref(), Some("b"));
        assert!(tokens.agent_for("guess").is_none());
    }

    #[test]
    fn shared_folders_mount_read_only_unless_writable() {
        use crate::services::connectors::folders::{Access, SharedFolder};
        let (docs, out) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let folder = |id: &str, dir: &tempfile::TempDir, access| SharedFolder {
            id: id.into(),
            path: dir.path().display().to_string(),
            access,
        };
        let skill = SkillConfig {
            folders: vec![
                folder("docs", &docs, Access::Read),
                folder("out", &out, Access::Write),
                SharedFolder {
                    id: "gone".into(),
                    path: docs.path().join("missing").display().to_string(),
                    access: Access::Write,
                },
            ],
            ..skill()
        };
        let config = container_config(&skill, DEFAULT_RUNTIME_IMAGE, "/w", vec![]);
        let mounts = config.host_config.unwrap().mounts.unwrap();
        let folders: Vec<(Option<&str>, Option<bool>)> = mounts[2..]
            .iter()
            .map(|m| (m.target.as_deref(), m.read_only))
            .collect();
        assert_eq!(
            folders,
            [
                (Some("/agent/folders/docs"), Some(true)),
                (Some("/agent/folders/out"), Some(false)),
            ],
            "missing folders aren't mounted"
        );
        assert!(!mounts[2].source.as_deref().unwrap().starts_with(r"\\?\"));
    }

    fn shared(
        id: &str,
        path: &std::path::Path,
    ) -> crate::services::connectors::folders::SharedFolder {
        crate::services::connectors::folders::SharedFolder {
            id: id.into(),
            path: path.display().to_string(),
            access: crate::services::connectors::folders::Access::Read,
        }
    }

    #[test]
    fn a_missing_folder_is_reported_not_mounted() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("file.txt");
        std::fs::write(&file, "x").unwrap();
        let folders = [
            shared("gone", &dir.path().join("nope")),
            shared("file", &file),
            shared("ok", dir.path()),
        ];
        let (mounts, skipped) = plan_folders(&folders);
        assert_eq!(mounts.len(), 1);
        assert_eq!(mounts[0].target, "/agent/folders/ok");
        let ids: Vec<_> = skipped.iter().map(|s| (s.id.as_str(), &s.reason)).collect();
        assert_eq!(
            ids,
            [
                ("gone", &FolderSkip::Missing),
                ("file", &FolderSkip::Missing)
            ]
        );
    }

    #[test]
    fn a_network_share_is_skipped_and_a_local_path_loses_its_prefix() {
        let (v, b) = (r"\\?\", chr_b());
        let unc = format!("{v}UNC{b}srv{b}share{b}docs");
        assert_eq!(mount_source(&unc), Err(FolderSkip::NetworkShare));
        let lower = format!("{v}unc{b}srv{b}share");
        assert_eq!(mount_source(&lower), Err(FolderSkip::NetworkShare));
        let plain = format!("{b}{b}srv{b}share");
        assert_eq!(mount_source(&plain), Err(FolderSkip::NetworkShare));
        let local = format!("C:{b}Users{b}me");
        assert_eq!(mount_source(&format!("{v}{local}")), Ok(local));
        assert_eq!(mount_source("/home/me"), Ok("/home/me".to_string()));
    }

    fn chr_b() -> char {
        '\\'
    }

    fn mount(id: &str, read_only: bool) -> FolderMount {
        FolderMount {
            source: format!("/host/{id}"),
            target: format!("{FOLDERS_MOUNT}/{id}"),
            read_only,
        }
    }

    #[test]
    fn mounts_differ_only_when_the_set_changes() {
        let (docs, notes) = (mount("docs", true), mount("notes", false));
        let both = [docs.clone(), notes.clone()];
        assert!(!mounts_differ(&both, &[notes.clone(), docs.clone()]));
        assert!(!mounts_differ(&[], &[]));
        assert!(mounts_differ(std::slice::from_ref(&docs), &both));
        assert!(mounts_differ(&both, std::slice::from_ref(&docs)));
        assert!(mounts_differ(&[docs], &[mount("docs", false)]));
    }

    #[test]
    fn a_folder_that_cannot_mount_is_on_home_until_it_mounts() {
        use crate::services::problems::{self, ProblemCode};
        let dir = tempfile::tempdir().unwrap();
        let (agent, gone) = ("folders-test-agent", dir.path().join("nope"));
        let source = format!("folder:{agent}:docs");
        let mut docs = shared("docs", &gone);
        assert!(folder_mounts_reporting(agent, std::slice::from_ref(&docs)).is_empty());
        let problem = problems::list()
            .into_iter()
            .find(|p| p.source == source)
            .unwrap();
        assert_eq!(problem.code, ProblemCode::SharedFolderUnavailable);
        assert_eq!(
            problem.help_topic.as_deref(),
            Some("shared-folder-unavailable")
        );
        assert!(problem.message.contains("docs"));
        docs.path = dir.path().display().to_string();
        assert_eq!(folder_mounts_reporting(agent, &[docs]).len(), 1);
        assert!(problems::list().iter().all(|p| p.source != source));
    }

    #[test]
    fn container_spec_holds_no_aws_keys() {
        use crate::services::egress::{aws_helper, aws_keys_env, proxy_env};
        let mut env = proxy_env("proxy-t");
        env.extend(aws_keys_env("eu-west-1"));
        let config = container_config_with(
            &skill(),
            DEFAULT_RUNTIME_IMAGE,
            "/w",
            env,
            Some("/host/aws-helper"),
        );
        let host = config.host_config.as_ref().unwrap();
        let mounts = host.mounts.as_ref().unwrap();
        // Exactly the agent folder, the workdir and the helper folder, all
        // but the workdir read-only
        let mounted: Vec<_> = mounts
            .iter()
            .map(|m| (m.target.as_deref().unwrap(), m.read_only.unwrap()))
            .collect();
        assert_eq!(
            mounted,
            [
                ("/agent/skill", true),
                ("/agent/workdir", false),
                (aws_helper::MOUNT, true),
            ]
        );
        assert_eq!(mounts[2].source.as_deref(), Some("/host/aws-helper"));
        // Nothing of the host's AWS state is a mount source
        for mount in mounts {
            let source = mount.source.as_deref().unwrap_or_default();
            for host_state in [".aws", "sso/cache", "credentials"] {
                assert!(!source.contains(host_state), "{source}");
            }
        }
        // The environment points at the config and holds no key
        let env = config.env.unwrap();
        assert!(env.contains(&"AWS_CONFIG_FILE=/agent/aws/config".to_string()));
        assert!(env.contains(&"AWS_SHARED_CREDENTIALS_FILE=/dev/null".to_string()));
        for var in &env {
            let name = var.split('=').next().unwrap_or_default();
            assert!(
                ![
                    "AWS_ACCESS_KEY_ID",
                    "AWS_SECRET_ACCESS_KEY",
                    "AWS_SESSION_TOKEN"
                ]
                .contains(&name),
                "{var}"
            );
            assert!(!var.contains("AKIA") && !var.contains("ASIA"), "{var}");
        }
        // The tmpfs home stays empty: the config is not seeded into it
        assert!(host.tmpfs.as_ref().unwrap().contains_key("/home/agent"));
    }

    #[test]
    fn container_is_sandboxed_and_gets_no_api_keys() {
        let config = container_config(
            &skill(),
            DEFAULT_RUNTIME_IMAGE,
            "/w",
            crate::services::egress::proxy_env("proxy-t"),
        );
        let host = config.host_config.as_ref().unwrap();

        let mounts = host.mounts.as_ref().unwrap();
        assert_eq!(mounts[0].target.as_deref(), Some("/agent/skill"));
        assert_eq!(mounts[0].read_only, Some(true));
        assert_eq!(mounts[1].target.as_deref(), Some("/agent/workdir"));
        assert_eq!(mounts[1].read_only, Some(false));

        // Only the internal network, nothing published, no host mapping
        assert_eq!(host.network_mode, Some(relay::agent_network()));
        assert!(host.port_bindings.is_none() && config.exposed_ports.is_none());
        assert!(host.extra_hosts.is_none());
        assert_eq!(host.cap_drop.as_deref(), Some(&["ALL".to_string()][..]));
        assert_eq!(host.readonly_rootfs, Some(true));
        let tmpfs = host.tmpfs.as_ref().unwrap();
        assert!(tmpfs.contains_key("/tmp") && tmpfs.contains_key("/home/agent"));
        let user = AgentUser::current();
        assert_eq!(config.user, Some(user.user()));
        assert!(tmpfs["/home/agent"].ends_with(&format!(",uid={},gid={}", user.uid, user.gid)));

        let env = config.env.unwrap();
        assert!(env.contains(&"HOME=/home/agent".to_string()), "{env:?}");
        assert!(env.iter().all(|var| !var.contains("MCP_TOKEN")));
        assert!(env.contains(&"NANDI_LLM_PROXY_TOKEN=proxy-t".to_string()));
        assert!(
            env.iter().all(|var| !var.contains("API_KEY")),
            "no provider keys in the container: {env:?}"
        );
        let labels = config.labels.unwrap();
        assert_eq!(labels[AGENT_ID_LABEL], "writer");
        assert_eq!(labels[INSTANCE_LABEL], nandi_config::instance_tag());
    }

    #[test]
    fn agents_run_as_the_host_user_on_linux_and_never_as_root() {
        let user = AgentUser::current();
        assert_ne!(user.uid, 0, "never root inside");
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::MetadataExt;
            let own = std::fs::metadata("/proc/self").unwrap();
            if own.uid() != 0 {
                assert_eq!((user.uid, user.gid), (own.uid(), own.gid()));
            }
        }
        #[cfg(not(target_os = "linux"))]
        assert_eq!(user, AgentUser::IMAGE, "Docker Desktop: the image's user");
        assert_eq!(
            AgentUser {
                uid: 1001,
                gid: 118
            }
            .home_tmpfs("rw,size=64m"),
            "rw,size=64m,uid=1001,gid=118"
        );
    }

    #[test]
    fn only_images_built_for_this_sandbox_are_current() {
        let labels = |version: &str| HashMap::from([(SANDBOX_LABEL.to_string(), version.into())]);
        assert!(image_is_current(Some(&labels(
            &SANDBOX_VERSION.to_string()
        ))));
        assert!(image_is_current(Some(&labels("99"))));
        assert!(!image_is_current(Some(&labels("1"))));
        assert!(!image_is_current(Some(&labels("new"))));
        assert!(!image_is_current(Some(&HashMap::new())));
        assert!(!image_is_current(None));
    }

    #[test]
    fn container_limits_come_from_agent_md() {
        let limits = |skill: &SkillConfig| {
            let config = container_config(skill, DEFAULT_RUNTIME_IMAGE, "/w", vec![]);
            let host = config.host_config.unwrap();
            (host.memory, host.nano_cpus)
        };

        // Defaults: 1 GiB, one core
        assert_eq!(
            limits(&skill()),
            (Some(1024 * 1024 * 1024), Some(1_000_000_000))
        );
        let sized = SkillConfig {
            memory_mb: Some(2048),
            cpu: Some(1.5),
            ..skill()
        };
        assert_eq!(
            limits(&sized),
            (Some(2048 * 1024 * 1024), Some(1_500_000_000))
        );
    }

    #[test]
    fn shell_timeout_reaches_the_tool_server_only_when_set() {
        let env = |skill: &SkillConfig| {
            container_config(skill, DEFAULT_RUNTIME_IMAGE, "/w", vec![])
                .env
                .unwrap()
        };
        assert!(env(&skill())
            .iter()
            .all(|var| !var.starts_with("NANDI_SHELL_TIMEOUT_SECONDS=")));
        let slow = SkillConfig {
            shell_timeout_s: Some(600),
            ..skill()
        };
        assert!(env(&slow).contains(&"NANDI_SHELL_TIMEOUT_SECONDS=600".to_string()));
    }

    #[test]
    fn a_writable_folder_over_nandis_own_files_is_not_mounted() {
        use crate::services::connectors::folders::{Access, SharedFolder};
        let home = tempfile::tempdir().unwrap();
        let home_path = std::fs::canonicalize(home.path()).unwrap();
        let nandi = home_path.join(".nandi");
        for dir in [".nandi/repo", ".nandi/notes", "work"] {
            std::fs::create_dir_all(home_path.join(dir)).unwrap();
        }
        let folder = |id: &str, path: std::path::PathBuf, access| SharedFolder {
            id: id.into(),
            path: path.display().to_string(),
            access,
        };
        let (mounts, skipped) = plan_folders_in(
            &[
                folder("home", home_path.clone(), Access::Write),
                folder("nandi", nandi.clone(), Access::Write),
                folder("repo", nandi.join("repo"), Access::Write),
                folder("notes", nandi.join("notes"), Access::Write),
                folder("work", home_path.join("work"), Access::Write),
                // Read-only is fine, even over the same folders
                folder("home-ro", home_path.clone(), Access::Read),
                folder("repo-ro", nandi.join("repo"), Access::Read),
            ],
            Some(&nandi),
        );
        let mounted: Vec<_> = mounts
            .iter()
            .map(|m| (m.target.as_str(), m.read_only))
            .collect();
        assert_eq!(
            mounted,
            [
                ("/agent/folders/notes", false),
                ("/agent/folders/work", false),
                ("/agent/folders/home-ro", true),
                ("/agent/folders/repo-ro", true),
            ]
        );
        let refused: Vec<_> = skipped.iter().map(|s| (s.id.as_str(), &s.reason)).collect();
        assert_eq!(
            refused,
            [
                ("home", &FolderSkip::NandiOwn),
                ("nandi", &FolderSkip::NandiOwn),
                ("repo", &FolderSkip::NandiOwn),
            ]
        );
    }

    /// The container's env for an agent.md, through the real parse and
    /// `SkillConfig::from_agent`
    fn container_env_of(agent_md: &str, egress: Vec<String>) -> Vec<String> {
        use crate::services::domain::{agent::ModelRef, Agent, AgentId};
        let agent = Agent::from_agent_md(AgentId::parse("env-agent").unwrap(), agent_md).unwrap();
        let model = ModelRef::parse("claude:claude-sonnet-5").unwrap();
        let skill = SkillConfig::from_agent(&agent, std::path::PathBuf::from("/s"), &model);
        container_config(&skill, DEFAULT_RUNTIME_IMAGE, "/w", egress)
            .env
            .unwrap()
    }

    #[test]
    fn agent_env_reaches_the_container_beside_nandis_own() {
        let egress = crate::services::egress::proxy_env("proxy-t");
        let env = container_env_of(
            "---
env:
  DEVELOPMENT: true
  LOG_LEVEL: debug
---
",
            egress.clone(),
        );
        assert!(env.contains(&"DEVELOPMENT=true".to_string()), "{env:?}");
        assert!(env.contains(&"LOG_LEVEL=debug".to_string()));
        // Nandi's own are all still there, unchanged, and come last
        let plain = container_env_of(
            "---
name: A
---
",
            egress.clone(),
        );
        for var in plain.iter().chain(egress.iter()) {
            assert!(env.contains(var), "{var} missing from {env:?}");
        }
        assert!(env.contains(&"NANDI_AGENT_ID=env-agent".to_string()));
        assert!(env.contains(&"HOME=/home/agent".to_string()));
        assert!(env.contains(&"NANDI_LLM_PROXY_TOKEN=proxy-t".to_string()));
        assert_eq!(env.len(), plain.len() + 2);
    }

    #[test]
    fn no_agent_env_adds_nothing_to_the_container() {
        let egress = crate::services::egress::proxy_env("proxy-t");
        let env = container_env_of(
            "---
name: A
---
",
            egress.clone(),
        );
        // Nandi's agent id, HOME and USER, plus the egress set
        assert_eq!(env.len(), 3 + egress.len(), "{env:?}");
    }

    #[test]
    fn a_secret_or_nandi_variable_never_reaches_the_container_spec() {
        use crate::services::domain::{Agent, AgentId};
        for name in [
            "GITHUB_TOKEN",
            "AWS_REGION",
            "HTTPS_PROXY",
            "NANDI_AGENT_ID",
        ] {
            let md = format!(
                "---
env:
  {name}: x
---
"
            );
            let err = Agent::from_agent_md(AgentId::parse("a").unwrap(), &md)
                .unwrap_err()
                .to_string();
            assert!(err.contains("Lock box"), "{name}: {err}");
        }
    }
}
