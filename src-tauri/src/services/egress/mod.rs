//! Network egress control for agent containers.
//!
//! One host server on `127.0.0.1:11435` is the only way out (on a Linux
//! engine also on Docker's bridge gateway, where the relay reaches it). Containers sit
//! on the internal `nandi-agents` network and reach it through the
//! `nandi-egress` relay at `nandi-egress:11435` ([`relay`]):
//!
//! - `POST /llm` — LLM completions with host-held provider keys
//! - `/anthropic/v1/messages` — a harness CLI's model calls, with the
//!   host's credential swapped in for the session's proxy token
//!   ([`model_proxy`])
//! - `/bedrock/model/{model}/{action}` — the same for Bedrock, signed with
//!   the host's AWS identity ([`sigv4`])
//! - `POST /aws/{service}/{action}` — AWS calls as the agent's AWS identity
//! - `GET /aws/credentials` — a keys-mode agent's short-lived keys, in the
//!   `credential_process` shape ([`aws_credentials`])
//! - `POST /fetch` — HTTP requests to hosts in the agent's `network.allow`
//! - `CONNECT host:443` — HTTPS tunnels for `HTTPS_PROXY`, same allowlist
//!
//! Every route authenticates the agent by its per-container proxy token, and
//! checks the request against the `aws` / `network` capabilities its
//! agent.md asks for, narrowed by its policies (re-read per request, so
//! edits apply immediately); a stdio connector's container (`connector:<id>`)
//! may reach its package registries and `config.network`. AWS, fetch,
//! and tunnel requests are audited to `~/.nandi/local/logs/egress.log`.

pub(crate) mod address;
mod aws_credentials;
pub mod aws_helper;
mod aws_proxy;
mod aws_sigv4_proxy;
pub mod build_registries;
pub mod capabilities;
pub mod company_ca;
pub mod credentials;
pub mod door;
pub mod host_registries;
mod http_proxy;
mod llm_proxy;
pub mod model_proxy;
pub mod registry_detect;
pub mod registry_proxy;
pub mod registry_settings;
pub mod relay;
pub mod reset;
pub mod sigv4;
mod tunnel;

/// How a page read on the host (`connectors::web_search`) hides a
/// released login, as `/fetch` does
pub(crate) use http_proxy::{hide_in_text, wire_secrets};

use std::convert::Infallible;
use std::io::{Read, Seek, SeekFrom};
use std::sync::Arc;

use axum::body::Body;
use axum::extract::Request;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::Response;
use axum::Router;
use serde::{Deserialize, Serialize};
use specta::Type;
use tower::ServiceExt;

use crate::audit::{self, AuditLog};
use crate::model::Timestamp;
use crate::runtime::ProxyTokens;
use crate::services::agents::SkillConfig;
use crate::services::domain::settings::PackageRegistries;
use crate::services::problems::{self, ProblemCode, Report};
use crate::services::secrets::Secrets;
use crate::services::AppState;

use capabilities::{AwsMode, Capabilities};
use credentials::{AwsIdentity, CredentialsManager};
use llm_proxy::error;

/// The port the proxy tries first. Another process (e.g. a second Nandi
/// with its own `NANDI_HOME`) may hold it; the proxy then takes a free one.
pub const PROXY_PORT: u16 = 11435;

/// The port the proxy actually listens on (`PROXY_PORT` until it binds
/// elsewhere). Containers are pointed at it, so it's set before any start.
static BOUND_PORT: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(PROXY_PORT);

/// Where this process's proxy listens
pub fn proxy_port() -> u16 {
    BOUND_PORT.load(std::sync::atomic::Ordering::Relaxed)
}
const RECENT_LOG_ENTRIES: usize = 20;
/// Only the tail of egress.log is read for the status view
const LOG_TAIL_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum EgressKind {
    Llm,
    Aws,
    Fetch,
    Tunnel,
}

/// A route the proxy serves.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct EgressRoute {
    pub kind: EgressKind,
    pub method: String,
    pub path: String,
}

/// Whether AWS is set up. Never includes the secret.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AwsCredentialStatus {
    pub configured: bool,
    /// e.g. `AKIA…WXYZ`
    pub access_key_hint: Option<String>,
    pub region: String,
    /// Cached STS sessions that haven't expired
    pub active_sessions: u32,
}

/// One line of `~/.nandi/local/logs/egress.log`.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct EgressLogEntry {
    pub ts: Timestamp,
    pub agent_id: String,
    pub kind: EgressKind,
    /// `GET https://host/path` (no query), `s3:GetObject arn:…`, or
    /// `host:port` — never credentials
    pub target: String,
    pub allowed: bool,
    pub status: Option<u16>,
    pub duration_ms: Option<f64>,
    pub error: Option<String>,
}

/// What the egress layer is currently allowing.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct EgressStatus {
    /// Host loopback URL of the proxy
    pub proxy_url: String,
    pub routes: Vec<EgressRoute>,
    pub aws: AwsCredentialStatus,
    /// Newest first
    pub recent_entries: Vec<EgressLogEntry>,
}

/// Runtime state for egress control.
pub struct EgressState {
    credentials: CredentialsManager,
}

impl EgressState {
    pub fn new(secrets: Secrets) -> Self {
        Self {
            credentials: CredentialsManager::new(secrets),
        }
    }

    pub fn credentials(&self) -> &CredentialsManager {
        &self.credentials
    }

    /// Tests: a fake federation issuer instead of STS
    #[cfg(test)]
    pub(crate) fn with_issuer(secrets: Secrets, issue: credentials::IssueFn) -> Self {
        Self {
            credentials: CredentialsManager::with_issuer(secrets, issue),
        }
    }

    /// Environment for an agent's container: proxy endpoints, and for
    /// keys-mode agents the pointer to their AWS config. No AWS keys: the
    /// container fetches them from `GET /aws/credentials` as the SDK needs
    /// them ([`aws_helper`]). A session is still issued here, so an agent
    /// with no usable AWS sign-in fails to start with the reason, and the
    /// first fetch finds it cached.
    pub async fn container_env(
        &self,
        skill: &SkillConfig,
        proxy_token: &str,
    ) -> Result<Vec<String>, String> {
        let mut env = proxy_env(proxy_token);
        let Some(aws) = &skill.capabilities.aws else {
            return Ok(env);
        };
        if aws.mode == AwsMode::Proxy {
            // No grants: nothing to call, no config
            if skill.capabilities.session_policy().is_none() {
                return Ok(env);
            }
            // No AWS call at start: the agent starts signed out too (its
            // model tools may not need AWS), and each call through the
            // endpoint says what's missing
            let region = match aws.regions.first() {
                Some(region) => region.clone(),
                None => credentials::get_aws_region(self.credentials.secrets())
                    .unwrap_or_else(|_| credentials::DEFAULT_REGION.to_string()),
            };
            env.extend(aws_proxy_env(&region, proxy_token));
            return Ok(env);
        }
        let policy = skill.capabilities.container_session_policy().ok_or_else(|| {
            format!(
                "Agent '{}' uses AWS keys mode but grants no AWS actions it may use in a container (changing actions need 'allow changes' in its AWS settings)",
                skill.id
            )
        })?;
        let session = self
            .credentials
            .session_for(
                &skill.id,
                &AwsIdentity {
                    profile: aws.profile.clone(),
                    role: aws.role.clone(),
                },
                &policy,
                aws_credentials::session_secs(aws.session_minutes),
                aws_credentials::MIN_REMAINING,
            )
            .await
            .map_err(|e| format!("Agent '{}' needs AWS credentials: {e}", skill.id))?;
        env.extend(aws_keys_env(&session.region));
        Ok(env)
    }
}

/// What a keys-mode container's environment says about AWS: where its
/// config is, and nothing that holds a key
pub fn aws_keys_env(region: &str) -> Vec<String> {
    vec![
        format!("AWS_CONFIG_FILE={}", aws_helper::CONFIG_FILE),
        "AWS_SHARED_CREDENTIALS_FILE=/dev/null".to_string(),
        "AWS_SDK_LOAD_CONFIG=1".to_string(),
        "AWS_EC2_METADATA_DISABLED=true".to_string(),
        format!("AWS_REGION={region}"),
        format!("AWS_DEFAULT_REGION={region}"),
    ]
}

/// What a proxy-mode container's environment says about AWS: its config,
/// Nandi's endpoint, and placeholder keys. The secret is the agent's proxy
/// token, already in the environment ([`PROXY_TOKEN_ENV`]); the access key
/// ID only names it ([`aws_sigv4_proxy::placeholder_access_key_id`]). The
/// SDK signs with them and Nandi checks the signature.
pub fn aws_proxy_env(region: &str, proxy_token: &str) -> Vec<String> {
    vec![
        format!("AWS_CONFIG_FILE={}", aws_helper::PROXY_CONFIG_FILE),
        "AWS_SHARED_CREDENTIALS_FILE=/dev/null".to_string(),
        "AWS_SDK_LOAD_CONFIG=1".to_string(),
        "AWS_EC2_METADATA_DISABLED=true".to_string(),
        format!("AWS_ENDPOINT_URL={}", aws_helper::endpoint_url()),
        format!(
            "AWS_ACCESS_KEY_ID={}",
            aws_sigv4_proxy::placeholder_access_key_id(proxy_token)
        ),
        format!("AWS_SECRET_ACCESS_KEY={proxy_token}"),
        format!("AWS_REGION={region}"),
        format!("AWS_DEFAULT_REGION={region}"),
    ]
}

/// The host folder to bind read-only at [`aws_helper::MOUNT`] in `skill`'s
/// container, with the helper and the generated configs in it. `None`
/// unless the agent is in keys mode, or in proxy mode with grants (the
/// agents [`EgressState::container_env`] points at a config).
pub fn aws_helper_dir(skill: &SkillConfig) -> Result<Option<std::path::PathBuf>, String> {
    let configured = skill
        .capabilities
        .aws
        .as_ref()
        .is_some_and(|aws| match aws.mode {
            AwsMode::Keys => true,
            AwsMode::Proxy => skill.capabilities.session_policy().is_some(),
        });
    if !configured {
        return Ok(None);
    }
    let dir = aws_helper::host_dir()?;
    aws_helper::install(&dir)?;
    Ok(Some(dir))
}

/// The variable that carries a container's proxy token
pub const PROXY_TOKEN_ENV: &str = "NANDI_LLM_PROXY_TOKEN";

/// Where a harness CLI in a container reaches `api` on the proxy (through
/// the relay), e.g. `http://nandi-egress:11435/anthropic`
pub fn model_proxy_url(api: model_proxy::ModelApi) -> String {
    format!(
        "http://{}:{}{}",
        relay::RELAY_HOST,
        relay::RELAY_PORT,
        api.prefix()
    )
}

/// Proxy endpoints for a container, through the relay. `HTTPS_PROXY`
/// carries the agent's proxy token as Basic credentials, so tunnels are
/// attributed like other routes. The relay is on the agents' network and
/// reached directly.
pub fn proxy_env(proxy_token: &str) -> Vec<String> {
    proxy_env_with(proxy_token, &configured_registries())
}

/// The company CA a container with the registry environment mounts at
/// [`company_ca::TARGET`] (read-only), and the variables for images whose
/// entrypoint joins it into the home tmpfs at `home`. `None` when no CA is
/// in effect ([`proxy_env`] sets `NODE_EXTRA_CA_CERTS` on the same terms).
pub fn container_ca(home: &str) -> Option<company_ca::ContainerCa> {
    company_ca::for_container(&configured_registries(), home)
}

/// The package registries set in Settings, as this process's proxy reads
/// them; none before the proxy starts
fn configured_registries() -> PackageRegistries {
    SERVER
        .get()
        .map(|server| (server.context.registries)())
        .unwrap_or_default()
}

/// [`proxy_env`] with `registries`: their virtual hosts are added only when
/// set, and never to `NO_PROXY` (they exist only on the proxy)
pub fn proxy_env_with(proxy_token: &str, registries: &PackageRegistries) -> Vec<String> {
    let host = relay::RELAY_HOST;
    let port = relay::RELAY_PORT;
    let base = format!("http://{host}:{port}");
    let https_proxy = format!("http://nandi:{proxy_token}@{host}:{port}");
    let no_proxy = format!("{host},localhost,127.0.0.1");
    vec![
        format!("NANDI_LLM_PROXY={base}/llm"),
        // Read by the runtime image
        format!("NANDI_LLM_PROXY_URL={base}/llm"),
        format!("{PROXY_TOKEN_ENV}={proxy_token}"),
        format!("NANDI_AWS_PROXY={base}/aws"),
        format!("NANDI_FETCH_PROXY={base}/fetch"),
        format!("HTTPS_PROXY={https_proxy}"),
        format!("https_proxy={https_proxy}"),
        // Plain HTTP too: nothing on the agents' network gets out otherwise
        format!("HTTP_PROXY={https_proxy}"),
        format!("http_proxy={https_proxy}"),
        format!("NO_PROXY={no_proxy}"),
        format!("no_proxy={no_proxy}"),
    ]
    .into_iter()
    .chain(registry_proxy::registry_env(registries))
    .chain(
        company_ca::current(registries)
            .map(|_| format!("NODE_EXTRA_CA_CERTS={}", company_ca::TARGET)),
    )
    .collect()
}

/// Hosts a running harness session's CLI needs for its own model calls
/// (`api.anthropic.com` for Claude Code, …), by agent. The tunnel allows
/// them on top of the agent's `network.allow` while the session runs.
static SESSION_HOSTS: std::sync::LazyLock<
    std::sync::RwLock<std::collections::HashMap<String, Vec<capabilities::HostRule>>>,
> = std::sync::LazyLock::new(Default::default);

/// Lets `agent_id`'s session reach `hosts` until [`clear_session_hosts`]
pub fn allow_session_hosts(agent_id: &str, hosts: &[String]) {
    let rules = hosts
        .iter()
        .map(|host| capabilities::HostRule {
            host: host.clone(),
            methods: Vec::new(),
        })
        .collect();
    SESSION_HOSTS
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .insert(agent_id.to_string(), rules);
}

pub fn clear_session_hosts(agent_id: &str) {
    SESSION_HOSTS
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .remove(agent_id);
}

fn session_hosts(agent_id: &str) -> Option<Vec<capabilities::HostRule>> {
    SESSION_HOSTS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(agent_id)
        .cloned()
}

/// What an identity with no capabilities of its own reaches: only the
/// hosts its running session was allowed (`allow_session_hosts`)
fn session_capabilities(identity: &str) -> Option<Capabilities> {
    session_hosts(identity).map(|allow| Capabilities {
        aws: None,
        network: capabilities::NetworkCapabilities {
            allow,
            ..Default::default()
        },
    })
}

/// `capabilities` plus the hosts `agent_id`'s running session needs
fn with_session_hosts(agent_id: &str, mut capabilities: Capabilities) -> Capabilities {
    if let Some(hosts) = SESSION_HOSTS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(agent_id)
    {
        capabilities.network.allow.extend(hosts.iter().cloned());
    }
    capabilities
}

/// Where a package runner fetches the server from (`npx`, `uvx`)
const PACKAGE_REGISTRIES: &[&str] = &["registry.npmjs.org", "pypi.org", "files.pythonhosted.org"];

/// What a stdio connector's container may reach: its package registry and
/// the hosts in `config.network` (connectors.yaml)
pub fn connector_hosts(decl: &crate::services::domain::connector::Connector) -> Vec<String> {
    PACKAGE_REGISTRIES
        .iter()
        .map(|h| h.to_string())
        .chain(crate::services::connectors::catalog_config_list(
            decl, "network",
        ))
        .map(|host| host.trim().to_ascii_lowercase())
        .collect()
}

/// [`connector_hosts`] of an installed connector. One not installed yet
/// (Studio starting it once to list its tools) reaches only what that run
/// was allowed ([`allow_session_hosts`]).
fn connector_capabilities(
    store: &crate::services::repo_store::RepoStore,
    id: &str,
) -> Result<Capabilities, String> {
    let Some(decl) = store.read(|repo| repo.connectors().get(id).cloned()) else {
        let identity = crate::services::connectors::proxy_identity(id);
        return session_capabilities(&identity)
            .ok_or_else(|| format!("Connector '{id}' isn't installed"));
    };
    Ok(Capabilities {
        aws: None,
        network: capabilities::NetworkCapabilities {
            allow: connector_hosts(&decl)
                .into_iter()
                .map(|host| capabilities::HostRule {
                    host,
                    methods: Vec::new(),
                })
                .collect(),
            ..Default::default()
        },
    })
}

fn routes() -> Vec<EgressRoute> {
    [
        (EgressKind::Llm, "POST", "/llm"),
        (EgressKind::Llm, "POST", "/anthropic/v1/messages"),
        (EgressKind::Llm, "POST", "/bedrock/model/{model}/{action}"),
        (EgressKind::Aws, "POST", "/aws/{service}/{action}"),
        (EgressKind::Aws, "GET", "/aws/credentials"),
        (EgressKind::Aws, "ANY", "/aws/sigv4/{*rest}"),
        (EgressKind::Fetch, "POST", "/fetch"),
        (EgressKind::Fetch, "GET", "http://pip.nandi.internal/"),
        (EgressKind::Fetch, "GET", "http://npm.nandi.internal/"),
        (EgressKind::Tunnel, "CONNECT", "host:443"),
    ]
    .into_iter()
    .map(|(kind, method, path)| EgressRoute {
        kind,
        method: method.to_string(),
        path: path.to_string(),
    })
    .collect()
}

pub async fn get_egress_status(state: &AppState) -> Result<EgressStatus, String> {
    let manager = state.egress().credentials();
    let secrets = manager.secrets();
    let creds = credentials::get_aws_credentials(secrets)?;
    let recent_entries = match AuditLog::Egress.path() {
        Ok(path) => tokio::task::spawn_blocking(move || read_recent(&path, RECENT_LOG_ENTRIES))
            .await
            .map_err(|e| format!("Failed to read the egress log: {e}"))?,
        Err(_) => Vec::new(),
    };
    Ok(EgressStatus {
        proxy_url: format!("http://127.0.0.1:{}", proxy_port()),
        routes: routes(),
        aws: AwsCredentialStatus {
            configured: creds.is_some(),
            access_key_hint: creds.map(|c| credentials::redact(&c.access_key)),
            region: credentials::get_aws_region(secrets)?,
            active_sessions: manager.active_sessions() as u32,
        },
        recent_entries,
    })
}

/// Stores the long-term AWS key; empty values remove it. Cached sessions
/// were issued from the old key, so they're dropped.
pub async fn set_aws_credentials(
    state: &AppState,
    access_key: String,
    secret: String,
) -> Result<(), String> {
    let manager = state.egress().credentials();
    credentials::set_aws_credentials(manager.secrets(), &access_key, &secret)?;
    manager.clear_sessions();
    log::info!("AWS credentials updated");
    Ok(())
}

pub async fn set_aws_region(state: &AppState, region: String) -> Result<(), String> {
    let manager = state.egress().credentials();
    credentials::set_aws_region(manager.secrets(), &region)?;
    manager.clear_sessions();
    Ok(())
}

/// The last `limit` parseable entries, newest first. A missing log is empty.
fn read_recent(path: &std::path::Path, limit: usize) -> Vec<EgressLogEntry> {
    let Ok(mut file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or_default();
    let start = len.saturating_sub(LOG_TAIL_BYTES);
    let mut tail = Vec::new();
    if file.seek(SeekFrom::Start(start)).is_err() || file.read_to_end(&mut tail).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&tail);
    let mut lines = text.lines();
    if start > 0 {
        // Partial first line
        lines.next();
    }
    let mut entries: Vec<EgressLogEntry> = lines
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    entries.reverse();
    entries.truncate(limit);
    entries
}

async fn record(entry: EgressLogEntry) {
    if entry.allowed {
        log::debug!("Egress: agent '{}' → {}", entry.agent_id, entry.target);
    } else {
        log::warn!(
            "Egress denied: agent '{}' → {} ({})",
            entry.agent_id,
            entry.target,
            entry.error.as_deref().unwrap_or_default()
        );
    }
    audit::record(AuditLog::Egress, &entry).await;
}

// ---------------------------------------------------------------------------
// Server
// ---------------------------------------------------------------------------

/// Loads an agent's capabilities (from agent.md in production).
pub(crate) type CapabilitiesFn = Arc<dyn Fn(&str) -> Result<Capabilities, String> + Send + Sync>;

/// Reads the package registries set in Settings (settings.yaml in production)
pub(crate) type RegistriesFn = Arc<dyn Fn() -> PackageRegistries + Send + Sync>;

/// What this computer's own npm, pip and uv config names ([`host_registries`])
pub(crate) type HostRegistriesFn =
    Arc<dyn Fn() -> Arc<crate::services::domain::host_registries::HostRegistries> + Send + Sync>;

/// Where `/fetch` gets a Lock box key for one request (`services::lock_box`).
/// The release checks every rule (the agent, the site, the lock level) and
/// may wait for the person; an error says why nothing was released.
#[async_trait::async_trait]
pub trait KeyRelease: Send + Sync {
    async fn release(
        &self,
        agent: &str,
        key: &str,
        url: &reqwest::Url,
    ) -> Result<crate::services::lock_box::ReleasedKey, String>;

    /// The release for a package registry (`registry_proxy`): judged as
    /// `nandi:registries`, recorded for `requester`. An entry that asks
    /// each time is refused at once.
    async fn release_for_registry(
        &self,
        requester: &str,
        key: &str,
        url: &reqwest::Url,
    ) -> Result<crate::services::lock_box::ReleasedKey, String> {
        let _ = requester;
        self.release(
            crate::services::domain::lock_box::REGISTRIES_AGENT,
            key,
            url,
        )
        .await
    }

    /// Whether the box is still open, so a release kept for a while
    /// (`registry_proxy`) is dropped as soon as the person locks it
    fn box_open(&self) -> bool {
        true
    }

    /// The HTTP basic login, by name, that `agent`'s page read at `url`
    /// (`connectors::web_search`) uses: a login set up for HTTP basic,
    /// allowed for `agent`, bound to `url`'s site. The most specific site
    /// wins; an error names the logins that tie. Read without opening the
    /// box, so a locked box can still say a login exists.
    async fn site_login(&self, agent: &str, url: &reqwest::Url) -> Result<Option<String>, String> {
        let _ = (agent, url);
        Ok(None)
    }
}

/// Who hears about a tunnel or `/fetch` the rules refused, so a run can
/// ask the person about the site (`pilots::sites`): an agent's browser for
/// the hosts a page needed, its other tools for the host they reached for.
/// It returns at once; the call is refused either way.
pub trait RefusedSite: Send + Sync {
    fn refused(&self, identity: &str, host: &str, port: u16);
}

/// What the AWS, fetch, and tunnel routes share: who's calling, and what
/// they may do.
#[derive(Clone)]
pub(crate) struct ProxyContext {
    tokens: ProxyTokens,
    capabilities: CapabilitiesFn,
    /// The Lock box; `None` where no key may be released
    keys: Option<Arc<dyn KeyRelease>>,
    /// Told about refused tunnels; `None` where nobody asks
    refused: Option<Arc<dyn RefusedSite>>,
    /// The company's pip and npm registries in effect (`registry_proxy`):
    /// Settings' override, else this computer's own config
    registries: RegistriesFn,
    /// What that config holds, for the logins and scopes it names
    host: HostRegistriesFn,
}

impl ProxyContext {
    /// The agent behind a bearer token. A body that names a different
    /// agent is refused: identity comes from the token only.
    #[allow(clippy::result_large_err)]
    fn authenticate(&self, headers: &HeaderMap, claimed: Option<&str>) -> Result<String, Response> {
        let agent_id = llm_proxy::bearer_token(headers)
            .and_then(|token| self.tokens.agent_for(token))
            .ok_or_else(|| error(StatusCode::UNAUTHORIZED, "missing or invalid proxy token"))?;
        if build_registries::is_build_identity(&agent_id) {
            return Err(error(StatusCode::FORBIDDEN, build_registries::REFUSED));
        }
        match claimed {
            Some(claimed) if !claimed.is_empty() && claimed != agent_id => Err(error(
                StatusCode::FORBIDDEN,
                "agent_id does not match the proxy token",
            )),
            _ => Ok(agent_id),
        }
    }

    #[allow(clippy::result_large_err)]
    fn capabilities(&self, agent_id: &str) -> Result<Capabilities, Response> {
        (self.capabilities)(agent_id).map_err(|e| error(StatusCode::FORBIDDEN, &e))
    }
}

/// This process's proxy, kept so it can listen on one more address when
/// the relay needs it ([`listen_on_bridge_gateway`])
#[derive(Clone)]
struct Server {
    port: u16,
    runtime: tokio::runtime::Handle,
    router: Router,
    context: ProxyContext,
}

static SERVER: std::sync::OnceLock<Server> = std::sync::OnceLock::new();
/// Reads the package registries set in Settings, kept even when the proxy
/// can't bind, so a build can refuse to go around a registry that is set
static REGISTRIES: std::sync::OnceLock<RegistriesFn> = std::sync::OnceLock::new();
/// The bridge gateway addresses the proxy listens on besides loopback
static GATEWAYS: std::sync::Mutex<Vec<std::net::IpAddr>> = std::sync::Mutex::new(Vec::new());

/// Keeps the proxy serving on `port` for [`listen_on_bridge_gateway`]. The
/// first one a process starts is its proxy.
fn register(server: Server) {
    let _ = SERVER.set(server);
}

/// Also listens on `gateway` (Docker's bridge gateway, where a Linux
/// engine's `host.docker.internal` lands), on this process's proxy port,
/// so the relay reaches the proxy there. Only that one address, never all
/// interfaces; the token check stays the guard. Nothing to do when this
/// process runs no proxy, or when the relay is pointed at another
/// process's port. An address that isn't this host's (Docker Desktop for
/// Linux keeps its bridge in a VM, and reaches loopback itself) is skipped.
pub(crate) fn listen_on_bridge_gateway(gateway: std::net::IpAddr) -> Result<(), String> {
    let Some(server) = SERVER.get() else {
        return Ok(());
    };
    if server.port != proxy_port() {
        return Ok(());
    }
    let mut gateways = GATEWAYS.lock().unwrap_or_else(|e| e.into_inner());
    if gateways.contains(&gateway) {
        return Ok(());
    }
    let listener = match std::net::TcpListener::bind((gateway, server.port)) {
        Ok(listener) => listener,
        Err(e) if e.kind() == std::io::ErrorKind::AddrNotAvailable => {
            log::debug!("Docker's bridge gateway {gateway} isn't this host's address: {e}");
            return Ok(());
        }
        Err(e) => {
            return Err(format!(
                "The egress proxy couldn't listen on Docker's bridge gateway                  {gateway}:{}: {e}",
                server.port
            ))
        }
    };
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("The egress proxy couldn't listen on {gateway}: {e}"))?;
    let served = server.clone();
    server.runtime.spawn(async move {
        let listener = match tokio::net::TcpListener::from_std(listener) {
            Ok(listener) => listener,
            Err(e) => {
                log::error!("Egress proxy could not listen on {gateway}: {e}");
                return;
            }
        };
        if let Err(e) = serve(listener, served.router, served.context).await {
            log::error!("Egress proxy on {gateway} stopped: {e}");
        }
    });
    log::info!("Egress proxy listening on {gateway}:{} too", server.port);
    gateways.push(gateway);
    Ok(())
}

/// Binds `127.0.0.1:PROXY_PORT`, or any free port when that one is taken
pub fn bind_proxy_listener() -> std::io::Result<std::net::TcpListener> {
    std::net::TcpListener::bind(("127.0.0.1", PROXY_PORT)).or_else(|e| {
        log::warn!("Egress proxy port {PROXY_PORT} is taken ({e}); using a free port");
        std::net::TcpListener::bind(("127.0.0.1", 0))
    })
}

/// What the holder of a proxy token for `identity` may reach
fn capabilities_of(
    db: &crate::db::Db,
    store: &crate::services::repo_store::RepoStore,
    identity: &str,
) -> Result<Capabilities, String> {
    // An image build or tool install on the registries (`build_registries`)
    if let Some(capabilities) = build_registries::capabilities(identity) {
        return Ok(capabilities);
    }
    // A stdio connector's container (`connectors::mcp`)
    if let Some(id) = crate::services::connectors::connector_of_identity(identity) {
        return connector_capabilities(store, id);
    }
    // Settings' "Test harness" session: its CLI's model hosts while it is
    // open, nothing else
    if crate::services::harness::is_test_identity(identity) {
        return session_capabilities(identity)
            .ok_or_else(|| "No harness test is running".to_string());
    }
    // My Nandi browser's window: the person's own browsing, anything
    // Nandi's policies don't keep out
    if crate::services::pilots::my_browser::kind_of_identity(identity).is_some() {
        return crate::services::pilots::my_browser::capabilities(store);
    }
    // A browser pilot (`browser:<agent>`): that agent's own sites, plus any
    // a person allowed once in its current run, or always (a tracker)
    if let Some(agent) = crate::services::pilots::browser::agent_of_identity(identity) {
        return store.skill(agent).map(|s| {
            let caps = crate::services::pilots::sites::with_run_sites(agent, s.capabilities);
            crate::services::pilots::trackers::with_grants(db, store, agent, caps)
        });
    }
    store
        .skill(identity)
        .map(|s| with_session_hosts(identity, s.capabilities))
}

/// Starts the proxy in the background. Binds first, on the calling thread,
/// so `proxy_env` names the right port before any container starts. A bind
/// failure is logged, not fatal: agents just can't reach the outside.
pub fn start_server(state: &AppState) {
    let context = ProxyContext {
        tokens: state.proxy_tokens().clone(),
        capabilities: {
            let (db, store) = (state.db().clone(), state.store().clone());
            Arc::new(move |identity| capabilities_of(&db, &store, identity))
        },
        keys: Some(Arc::new(crate::services::lock_box::Releaser(state.clone()))),
        refused: Some(Arc::new(crate::services::pilots::sites::SiteRefusals)),
        registries: {
            let store = state.store().clone();
            Arc::new(move || {
                let over = store.read(|repo| repo.settings().package_registries().clone());
                host_registries::DETECTOR.detect().effective(&over)
            })
        },
        host: Arc::new(|| host_registries::DETECTOR.detect()),
    };
    let _ = REGISTRIES.set(context.registries.clone());
    let router = llm_proxy::router(llm_proxy::ProxyState::new(state))
        .merge(model_proxy::router(model_proxy::ModelProxyState::new(
            state.proxy_tokens().clone(),
            model_proxy::ModelSessions::global().clone(),
        )))
        .merge(aws_proxy::router(context.clone(), state.egress().clone()))
        .merge(aws_credentials::router(
            context.clone(),
            state.egress().clone(),
        ))
        .merge(aws_sigv4_proxy::router(context.clone(), state))
        .merge(http_proxy::router(context.clone()));

    let listener = match bind_proxy_listener().and_then(|listener| {
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        Ok((listener, port))
    }) {
        Ok((listener, port)) => {
            BOUND_PORT.store(port, std::sync::atomic::Ordering::Relaxed);
            register(Server {
                port,
                runtime: state.runtime().clone(),
                router: router.clone(),
                context: context.clone(),
            });
            listener
        }
        Err(e) => {
            log::error!("Egress proxy could not bind 127.0.0.1: {e}");
            proxy_failed(format!("Nandi's network gate could not start: {e}"));
            return;
        }
    };
    state.runtime().spawn(async move {
        let listener = match tokio::net::TcpListener::from_std(listener) {
            Ok(listener) => listener,
            Err(e) => {
                log::error!("Egress proxy could not start: {e}");
                proxy_failed(format!("Nandi's network gate could not start: {e}"));
                return;
            }
        };
        log::info!("Egress proxy listening on 127.0.0.1:{}", proxy_port());
        problems::clear_source(PROXY_PROBLEM_SOURCE);
        if let Err(e) = serve(listener, router, context).await {
            log::error!("Egress proxy stopped: {e}");
            proxy_failed(format!("Nandi's network gate stopped: {e}"));
        }
    });
}

const PROXY_PROBLEM_SOURCE: &str = "egress:proxy";

/// Records that agents can't reach the outside, and why
fn proxy_failed(message: String) {
    problems::report(Report::new(
        PROXY_PROBLEM_SOURCE,
        ProblemCode::EgressProxyFailed,
        message,
    ));
}

/// An agent's browser asking the proxy for a page of Nandi's
/// (`http://127.0.0.1:<web port>/pages/...`): answered here, and only with
/// that agent's own pages (`services::agent_pages`), or a `GET`/`HEAD` of a
/// page on one of its own open ports (`services::agent_ports`), fetched
/// here. Anything else on the computer stays refused. `None`: not such a
/// request.
async fn agent_page(context: &ProxyContext, request: &Request<Body>) -> Option<Response> {
    let uri = request.uri();
    let pages = uri.path().starts_with(crate::services::agent_pages::ROUTE);
    if uri.scheme().is_none() || !(pages || is_loopback_host(uri.host())) {
        return None;
    }
    let Some(identity) =
        tunnel::proxy_token(request.headers()).and_then(|token| context.tokens.agent_for(&token))
    else {
        return Some(
            Response::builder()
                .status(StatusCode::PROXY_AUTHENTICATION_REQUIRED)
                .header(
                    axum::http::header::PROXY_AUTHENTICATE,
                    "Basic realm=\"nandi\"",
                )
                .body(Body::empty())
                .unwrap_or_default(),
        );
    };
    let agent = crate::services::pilots::browser::agent_of_identity(&identity).unwrap_or(&identity);
    let url = uri.to_string();
    let answer = match crate::services::agent_pages::serve_own(agent, request.method(), &url) {
        Some(page) => Some(page),
        None if crate::services::agent_ports::own_port(agent, &url)
            && matches!(*request.method(), Method::GET | Method::HEAD) =>
        {
            Some(fetch_own_port(request.method(), &url).await)
        }
        None => None,
    };
    Some(answer.unwrap_or_else(|| {
        Response::builder()
            .status(StatusCode::FORBIDDEN)
            .body(Body::from("Only this agent's own pages and ports"))
            .unwrap_or_default()
    }))
}

fn is_loopback_host(host: Option<&str>) -> bool {
    matches!(host, Some("127.0.0.1" | "localhost"))
}

/// A plain `GET`/`HEAD` of a page on the agent's own open port, straight to
/// 127.0.0.1 (no proxy, no cookies, no redirects: a redirect is the
/// browser's to ask for again, through this check)
async fn fetch_own_port(method: &Method, url: &str) -> Response {
    let unavailable = || {
        Response::builder()
            .status(StatusCode::BAD_GATEWAY)
            .body(Body::from("The agent's port didn't answer"))
            .unwrap_or_default()
    };
    let Ok(client) = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(30))
        .build()
    else {
        return unavailable();
    };
    let Ok(reply) = client.request(method.clone(), url).send().await else {
        return unavailable();
    };
    let mut builder = Response::builder().status(reply.status());
    for (name, value) in reply.headers() {
        if !matches!(
            name.as_str(),
            "connection" | "transfer-encoding" | "keep-alive" | "content-length"
        ) {
            builder = builder.header(name, value);
        }
    }
    let body = reply.bytes().await.unwrap_or_default();
    builder.body(Body::from(body)).unwrap_or_else(|_| unavailable())
}

/// Serves `router`, plus CONNECT tunnels (which can't be routed by path).
async fn serve(
    listener: tokio::net::TcpListener,
    router: Router,
    context: ProxyContext,
) -> std::io::Result<()> {
    let service = tower::service_fn(move |request: Request<Body>| {
        let router = router.clone();
        let context = context.clone();
        async move {
            if request.method() == Method::CONNECT {
                Ok::<_, Infallible>(tunnel::handle_connect(context, request).await)
            } else if let Some(registry) = registry_proxy::registry_of(&request) {
                Ok(registry_proxy::handle(context, registry, request).await)
            } else if let Some(page) = agent_page(&context, &request).await {
                Ok(page)
            } else {
                router.oneshot(request).await
            }
        }
    });
    axum::serve(
        listener,
        axum::ServiceExt::<Request<Body>>::into_make_service(service),
    )
    .await
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::services::egress::capabilities::{HostRule, NetworkCapabilities};

    /// A context whose agents all have `capabilities`.
    pub fn context(tokens: ProxyTokens, capabilities: Capabilities) -> ProxyContext {
        ProxyContext {
            tokens,
            capabilities: Arc::new(move |_| Ok(capabilities.clone())),
            keys: None,
            refused: None,
            registries: Arc::new(PackageRegistries::default),
            host: Arc::new(|| {
                Arc::new(crate::services::domain::host_registries::HostRegistries::default())
            }),
        }
    }

    /// [`context`] that tells `refused` about refused tunnels
    pub fn context_with_refused(
        tokens: ProxyTokens,
        capabilities: Capabilities,
        refused: Arc<dyn RefusedSite>,
    ) -> ProxyContext {
        ProxyContext {
            refused: Some(refused),
            ..context(tokens, capabilities)
        }
    }

    /// [`context`] with a Lock box
    pub fn context_with_keys(
        tokens: ProxyTokens,
        capabilities: Capabilities,
        keys: Arc<dyn KeyRelease>,
    ) -> ProxyContext {
        ProxyContext {
            keys: Some(keys),
            ..context(tokens, capabilities)
        }
    }

    /// The real proxy (its routes and CONNECT tunnels, `GET
    /// /aws/credentials` and the `/aws/sigv4` endpoint from `egress`, AWS
    /// itself at `aws_upstream`) on `listener`, every agent with
    /// `capabilities`, registered as this process's proxy the way
    /// `start_server` does (so it listens on the bridge gateway when the
    /// relay needs it), and containers' relay pointed at it (the sandbox
    /// suite). `keys` and `registries` are what the proxy's Lock box and
    /// Settings say (the suite's registry tests change `registries` per test).
    /// As in `start_server`, a build's temporary token gets the registries
    /// only (`build_registries::capabilities`), and `build_registries::start`
    /// reads `registries`.
    pub async fn serve_on_with_aws(
        listener: tokio::net::TcpListener,
        tokens: ProxyTokens,
        capabilities: Capabilities,
        egress: Arc<EgressState>,
        aws_upstream: String,
        keys: Arc<dyn KeyRelease>,
        registries: RegistriesFn,
    ) -> std::io::Result<()> {
        let of_identity: CapabilitiesFn = Arc::new(move |identity| {
            Ok(build_registries::capabilities(identity).unwrap_or_else(|| capabilities.clone()))
        });
        let context = ProxyContext {
            capabilities: of_identity,
            registries,
            ..context_with_keys(tokens, Capabilities::default(), keys)
        };
        let _ = REGISTRIES.set(context.registries.clone());
        let router = http_proxy::router(context.clone())
            .merge(aws_credentials::router(context.clone(), egress.clone()))
            .merge(aws_sigv4_proxy::router_to(
                context.clone(),
                egress,
                aws_upstream,
            ));
        serve_router(listener, context, router).await
    }

    async fn serve_router(
        listener: tokio::net::TcpListener,
        context: ProxyContext,
        router: Router,
    ) -> std::io::Result<()> {
        let port = listener.local_addr()?.port();
        BOUND_PORT.store(port, std::sync::atomic::Ordering::Relaxed);
        register(Server {
            port,
            runtime: tokio::runtime::Handle::current(),
            router: router.clone(),
            context: context.clone(),
        });
        serve(listener, router, context).await
    }

    /// Points the egress relay at `port` from the next `relay::ensure_ready`
    pub fn set_proxy_port(port: u16) {
        BOUND_PORT.store(port, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn allow_hosts(hosts: &[&str]) -> Capabilities {
        Capabilities {
            network: NetworkCapabilities {
                allow: hosts
                    .iter()
                    .map(|host| HostRule {
                        host: host.to_string(),
                        methods: vec![],
                    })
                    .collect(),
                ..Default::default()
            },
            ..Default::default()
        }
        .validate()
        .unwrap()
    }

    fn skill(capabilities: Capabilities) -> SkillConfig {
        SkillConfig {
            id: "writer".into(),
            dir: "/a/writer".into(),
            model: "ollama:llama3.2".into(),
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
            capabilities,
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
    fn falls_back_to_a_free_port_when_the_default_is_taken() {
        // Whoever holds PROXY_PORT (this test, or another process)
        let _held = std::net::TcpListener::bind(("127.0.0.1", PROXY_PORT));
        let listener = bind_proxy_listener().unwrap();
        let port = listener.local_addr().unwrap().port();
        assert_ne!(port, PROXY_PORT);
    }

    #[test]
    fn a_session_s_hosts_are_allowed_only_while_it_runs() {
        let caps = || with_session_hosts("session-agent", Capabilities::default());
        assert!(!caps().allows_tunnel("api.anthropic.com", 443));
        allow_session_hosts("session-agent", &["api.anthropic.com".to_string()]);
        assert!(caps().allows_tunnel("api.anthropic.com", 443));
        assert!(!caps().allows_tunnel("evil.example", 443));
        assert!(!with_session_hosts("other", Capabilities::default())
            .allows_tunnel("api.anthropic.com", 443));
        clear_session_hosts("session-agent");
        assert!(!caps().allows_tunnel("api.anthropic.com", 443));
    }

    #[test]
    fn a_connector_container_reaches_its_registries_and_its_own_hosts() {
        let store = crate::services::repo_store::RepoStore::for_tests(crate::db::Db::in_memory());
        let path = store.layout().connectors_path();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "connectors:
  - id: notes
    kind: mcp
    config:
      command: npx
      network: [' API.Notes.dev ']
",
        )
        .unwrap();
        store.load().unwrap();

        let caps = connector_capabilities(&store, "notes").unwrap();
        let hosts: Vec<&str> = caps.network.allow.iter().map(|r| r.host.as_str()).collect();
        assert_eq!(
            hosts,
            [
                "registry.npmjs.org",
                "pypi.org",
                "files.pythonhosted.org",
                "api.notes.dev"
            ]
        );
        assert!(caps.network.allow.iter().all(|r| r.methods.is_empty()));
        assert!(caps.aws.is_none());
        assert!(caps.allows_tunnel("api.notes.dev", 443));
        assert!(!caps.allows_tunnel("evil.example", 443));

        let missing = connector_capabilities(&store, "ghost").unwrap_err();
        assert!(missing.contains("isn't installed"), "{missing}");

        // Studio's one start of a connector not installed yet
        allow_session_hosts("connector:ghost", &["pypi.org".to_string()]);
        let probe = connector_capabilities(&store, "ghost").unwrap();
        clear_session_hosts("connector:ghost");
        assert!(probe.allows_tunnel("pypi.org", 443));
        assert!(!probe.allows_tunnel("api.notes.dev", 443));
        assert!(connector_capabilities(&store, "ghost").is_err());
    }

    #[test]
    fn a_harness_test_session_reaches_only_its_model_hosts_while_it_is_open() {
        let db = crate::db::Db::in_memory();
        let store = crate::services::repo_store::RepoStore::for_tests(db.clone());
        let identity = crate::services::harness::test_identity("claude-code");
        let closed = capabilities_of(&db, &store, &identity).unwrap_err();
        assert!(closed.contains("No harness test is running"), "{closed}");

        allow_session_hosts(&identity, &["api.anthropic.com".to_string()]);
        let open = capabilities_of(&db, &store, &identity).unwrap();
        clear_session_hosts(&identity);
        assert!(open.allows_tunnel("api.anthropic.com", 443));
        assert!(!open.allows_tunnel("evil.example", 443));
        assert!(open.aws.is_none());
        assert!(capabilities_of(&db, &store, &identity).is_err());
    }

    #[test]
    fn proxy_env_points_at_the_relay() {
        let env = proxy_env("tok");
        for expected in [
            "NANDI_LLM_PROXY=http://nandi-egress:11435/llm",
            "NANDI_AWS_PROXY=http://nandi-egress:11435/aws",
            "NANDI_LLM_PROXY_TOKEN=tok",
            "HTTPS_PROXY=http://nandi:tok@nandi-egress:11435",
            "HTTP_PROXY=http://nandi:tok@nandi-egress:11435",
        ] {
            assert!(env.contains(&expected.to_string()), "{expected}: {env:?}");
        }
        assert!(env
            .iter()
            .any(|v| v == "NO_PROXY=nandi-egress,localhost,127.0.0.1"));
    }

    #[tokio::test]
    async fn keys_agents_get_config_not_keys() {
        let secrets = Secrets::in_memory();
        credentials::set_aws_credentials(&secrets, "AKIAEXAMPLE12345", "s3cr3t").unwrap();
        let policies = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = policies.clone();
        let state = EgressState::with_issuer(
            secrets,
            Arc::new(move |_creds, _name, policy, _duration| {
                seen.lock().unwrap().push(policy);
                Box::pin(async {
                    Ok(credentials::StsCredentials {
                        access_key: "ASIATEMP".into(),
                        secret_key: "temp-secret".into(),
                        session_token: "temp-token".into(),
                        expires_at: std::time::SystemTime::now()
                            + std::time::Duration::from_secs(3600),
                    })
                })
            }),
        );

        let keys: Capabilities = serde_yaml::from_str(
            "aws:\n  mode: keys\n  services:\n    - service: s3\n      actions: [GetObject]\n",
        )
        .unwrap();
        let env = state.container_env(&skill(keys), "tok").await.unwrap();
        for expected in [
            "AWS_CONFIG_FILE=/agent/aws/config",
            "AWS_SHARED_CREDENTIALS_FILE=/dev/null",
            "AWS_SDK_LOAD_CONFIG=1",
            "AWS_EC2_METADATA_DISABLED=true",
            "AWS_REGION=us-east-1",
            "AWS_DEFAULT_REGION=us-east-1",
        ] {
            assert!(env.contains(&expected.to_string()), "{expected}: {env:?}");
        }
        for name in [
            "AWS_ACCESS_KEY_ID",
            "AWS_SECRET_ACCESS_KEY",
            "AWS_SESSION_TOKEN",
        ] {
            assert!(
                env.iter().all(|v| !v.starts_with(&format!("{name}="))),
                "{name}: {env:?}"
            );
        }
        for secret in ["s3cr3t", "temp-secret", "temp-token", "ASIATEMP", "AKIA"] {
            assert!(
                env.iter().all(|v| !v.contains(secret)),
                "{secret} entered the container env"
            );
        }
        // The session was issued (fail fast, warm cache), scoped to the grants
        assert!(policies.lock().unwrap()[0].contains("s3:GetObject"));

        // Proxy-mode and network-only agents get no AWS config
        let proxy: Capabilities = serde_yaml::from_str("aws:\n  mode: proxy\n").unwrap();
        for caps in [proxy, allow_hosts(&["example.com"])] {
            let env = state.container_env(&skill(caps), "tok").await.unwrap();
            assert!(env.iter().all(|v| !v.starts_with("AWS_")), "{env:?}");
        }
        assert_eq!(policies.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn keys_agents_fail_to_start_without_credentials() {
        let state = EgressState::new(Secrets::in_memory());
        let keys: Capabilities = serde_yaml::from_str(
            "aws:\n  mode: keys\n  services:\n    - service: s3\n      actions: [GetObject]\n",
        )
        .unwrap();
        let err = state.container_env(&skill(keys), "tok").await.unwrap_err();
        assert!(err.contains("needs AWS credentials"), "{err}");
    }

    #[tokio::test]
    async fn proxy_agents_get_the_endpoint_and_placeholder_keys() {
        let secrets = Secrets::in_memory();
        credentials::set_aws_credentials(&secrets, "AKIAEXAMPLE12345", "s3cr3t").unwrap();
        let policies = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = policies.clone();
        let state = EgressState::with_issuer(
            secrets,
            Arc::new(move |_creds, _name, policy, _duration| {
                seen.lock().unwrap().push(policy);
                Box::pin(async {
                    Ok(credentials::StsCredentials {
                        access_key: "ASIATEMP".into(),
                        secret_key: "temp-secret".into(),
                        session_token: "temp-token".into(),
                        expires_at: std::time::SystemTime::now()
                            + std::time::Duration::from_secs(3600),
                    })
                })
            }),
        );
        let proxy: Capabilities = serde_yaml::from_str(
            "aws:\n  mode: proxy\n  regions: [eu-west-1]\n  services:\n    - service: ec2\n      actions: [DescribeInstances]\n",
        )
        .unwrap();
        let env = state.container_env(&skill(proxy), "tok").await.unwrap();
        let placeholder = aws_sigv4_proxy::placeholder_access_key_id("tok");
        for expected in [
            "AWS_CONFIG_FILE=/agent/aws/proxy-config".to_string(),
            "AWS_SHARED_CREDENTIALS_FILE=/dev/null".to_string(),
            "AWS_EC2_METADATA_DISABLED=true".to_string(),
            "AWS_ENDPOINT_URL=http://nandi-egress:11435/aws/sigv4".to_string(),
            format!("AWS_ACCESS_KEY_ID={placeholder}"),
            "AWS_SECRET_ACCESS_KEY=tok".to_string(),
            // The agent's region, not the host's
            "AWS_REGION=eu-west-1".to_string(),
            "AWS_DEFAULT_REGION=eu-west-1".to_string(),
            // The secret was already there
            "NANDI_LLM_PROXY_TOKEN=tok".to_string(),
        ] {
            assert!(env.contains(&expected), "{expected}: {env:?}");
        }
        assert!(placeholder.starts_with("nandi-") && !placeholder.contains("tok"));
        assert!(env.iter().all(|v| !v.starts_with("AWS_SESSION_TOKEN=")));
        for secret in ["s3cr3t", "temp-secret", "temp-token", "ASIATEMP", "AKIA"] {
            assert!(
                env.iter().all(|v| !v.contains(secret)),
                "{secret} entered the container env"
            );
        }
        // No AWS call at start
        assert!(policies.lock().unwrap().is_empty());

        // Signed out, the agent still starts; without regions its calls go
        // to the host's region
        let offline = EgressState::new(Secrets::in_memory());
        let proxy: Capabilities = serde_yaml::from_str(
            "aws:\n  mode: proxy\n  services:\n    - service: ec2\n      actions: [DescribeInstances]\n",
        )
        .unwrap();
        let env = offline.container_env(&skill(proxy), "tok").await.unwrap();
        assert!(env.contains(&"AWS_REGION=us-east-1".to_string()), "{env:?}");
        assert!(env.contains(&"AWS_SECRET_ACCESS_KEY=tok".to_string()));
    }

    #[test]
    fn agents_without_an_aws_config_get_no_helper_folder() {
        let proxy: Capabilities = serde_yaml::from_str("aws:\n  mode: proxy\n").unwrap();
        for caps in [proxy, allow_hosts(&["example.com"])] {
            assert_eq!(aws_helper_dir(&skill(caps)).unwrap(), None);
        }
    }

    #[test]
    fn reads_recent_entries_newest_first() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("egress.log");
        assert!(read_recent(&path, 20).is_empty());

        let mut log = String::from("not json\n");
        for i in 0..25 {
            let entry = EgressLogEntry {
                ts: i as f64,
                agent_id: "a".into(),
                kind: EgressKind::Fetch,
                target: format!("GET https://example.com/{i}"),
                allowed: true,
                status: Some(200),
                duration_ms: Some(1.0),
                error: None,
            };
            log.push_str(&serde_json::to_string(&entry).unwrap());
            log.push('\n');
        }
        std::fs::write(&path, log).unwrap();

        let entries = read_recent(&path, 20);
        assert_eq!(entries.len(), 20);
        assert_eq!(entries[0].ts, 24.0);
        assert_eq!(entries[19].ts, 5.0);
    }
}
