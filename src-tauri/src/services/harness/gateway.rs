//! The LiteLLM gateway: an Anthropic-Messages proxy in front of Bedrock,
//! so Claude Code can drive third-party Bedrock models. It is the official
//! LiteLLM image, unchanged; Nandi only renders its config (from
//! `runtimes/nandi-harness/litellm-config-template.yaml`) and runs it:
//!
//! - container `nandi-litellm` on the `nandi-harness` Docker network (its way
//!   to Bedrock), published on `127.0.0.1:4000` only. Another `NANDI_HOME`
//!   runs its own, `nandi-litellm-<instance tag>` on `nandi-harness-<instance
//!   tag>` and a free loopback port ([`GatewayHome`]), with its own config,
//!   key and AWS identity. A home
//!   never removes another home's gateway. Coding agents never
//!   reach it directly: the egress proxy fronts it on its `/anthropic`
//!   route ([`GatewayService::session_upstream`]), checks the session's
//!   proxy token, adds the master key on the host and forwards only model
//!   calls, so the admin routes stay out of an agent's reach
//! - AWS credentials and a per-start master key go in as container
//!   environment (Docker API body, never a file or a command line); the
//!   rendered config holds neither. The master key never leaves the host
//!   and this container
//!
//! LiteLLM's per-session virtual keys need a Postgres database
//! (`DATABASE_URL`); the proxy's per-session token gives the same
//! isolation without one.
//! - one gateway, one model at a time

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use bollard::models::NetworkCreateRequest;
use bollard::query_parameters::{CreateContainerOptions, RemoveContainerOptions};
use bollard::Docker;
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::db::{now_ms, ts};
use crate::model::Timestamp;
use crate::sandbox::{self, SandboxSpec};
use crate::services::egress::model_proxy::{ModelUpstream, Secret, UpstreamAuth};
use crate::services::events::{self, EventBus, NandiEvent};
use crate::services::problems::{self, ProblemCode, Report, RetryAction};
use crate::services::AppState;

/// The official image, pinned (released 2026-09)
pub const LITELLM_IMAGE: &str = "ghcr.io/berriai/litellm:v1.102.0";
/// The default home's container; other homes add their tag
pub const CONTAINER_NAME: &str = "nandi-litellm";
/// The default home's Docker network for the gateway; other homes add
/// their tag
pub const NETWORK: &str = "nandi-harness";
/// The default home's port; other homes take a free one
pub const PORT: u16 = 4000;
/// LiteLLM is a Python server with many providers loaded
const GATEWAY_MEMORY_MB: u32 = 2048;
/// The model name Claude Code asks the gateway for
pub const MODEL_ALIAS: &str = "nandi-bedrock";
pub const SMALL_MODEL_ALIAS: &str = "nandi-bedrock-small";
const TEMPLATE: &str =
    include_str!("../../../../runtimes/nandi-harness/litellm-config-template.yaml");
/// Inside the container
const CONFIG_PATH: &str = "/app/nandi-litellm.yaml";
const READY_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LitellmGatewayStatus {
    pub running: bool,
    /// For host sessions, e.g. `http://127.0.0.1:4000`
    pub endpoint: Option<String>,
    /// The Bedrock model it serves
    pub model: Option<String>,
    pub container_id: Option<String>,
    pub started_at: Option<Timestamp>,
    pub error: Option<String>,
}

impl NandiEvent for LitellmGatewayStatus {
    const NAME: &'static str = super::BEDROCK_GATEWAY_STATUS;
}

/// Which gateway is this home's: its container name, its network, and the
/// loopback port it listens on (`None`: a free one, picked at each start)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewayHome {
    pub container: String,
    pub network: String,
    pub port: Option<u16>,
}

impl GatewayHome {
    /// The default home: `nandi-litellm` on `nandi-harness` and 4000, as
    /// always. Any other home (`scope`, its instance tag): `nandi-litellm-<tag>`
    /// on `nandi-harness-<tag>` and a free port, so it never takes the
    /// default home's port, container or network.
    pub fn for_scope(scope: Option<&str>) -> Self {
        match scope {
            None => Self {
                container: CONTAINER_NAME.to_string(),
                network: NETWORK.to_string(),
                port: Some(PORT),
            },
            Some(tag) => Self {
                container: format!("{CONTAINER_NAME}-{tag}"),
                network: format!("{NETWORK}-{tag}"),
                port: None,
            },
        }
    }

    /// This process's home
    pub fn current() -> Self {
        let tag = crate::utils::nandi_config::instance_tag();
        Self::for_scope((!crate::utils::nandi_config::is_default_home()).then_some(tag))
    }

    /// The port to start on: the fixed one, else one the OS says is free
    fn pick_port(&self) -> Result<u16, String> {
        match self.port {
            Some(port) => Ok(port),
            None => std::net::TcpListener::bind(("127.0.0.1", 0))
                .and_then(|listener| listener.local_addr())
                .map(|addr| addr.port())
                .map_err(|e| format!("No free port for the gateway: {e}")),
        }
    }
}

/// The running gateway, as this app run started it
struct Running {
    model: String,
    port: u16,
    master_key: String,
    container_id: String,
    started_at: Timestamp,
}

pub struct GatewayService {
    bus: EventBus,
    config_dir: PathBuf,
    home: GatewayHome,
    running: Mutex<Option<Running>>,
}

/// Bedrock model IDs are `[A-Za-z0-9._:/-]`; anything else could break
/// out of the YAML string it's put in
pub fn valid_model_id(model: &str) -> bool {
    !model.is_empty()
        && model.len() <= 256
        && model
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._:/-".contains(c))
}

/// The LiteLLM config for `model` (no secrets: those are env references)
pub fn render_config(model: &str) -> Result<String, String> {
    if !valid_model_id(model) {
        return Err(format!("'{model}' is not a Bedrock model ID"));
    }
    let model = model.strip_prefix("bedrock/").unwrap_or(model);
    let rendered = TEMPLATE
        .replace("{{MODEL_ALIAS}}", MODEL_ALIAS)
        .replace("{{SMALL_MODEL_ALIAS}}", SMALL_MODEL_ALIAS)
        .replace("{{BEDROCK_MODEL}}", model);
    // Must still be YAML LiteLLM can read
    serde_yaml::from_str::<serde_yaml::Value>(&rendered).map_err(|e| e.to_string())?;
    Ok(rendered)
}

/// The AWS identity the gateway calls Bedrock as, resolved on the host
/// (`aws_auth::gateway_keys`): temporary keys from the profile, else the
/// Bedrock API key. Only the gateway's own container gets them, never an
/// agent's. `Debug` prints no key.
#[derive(Clone, Default, PartialEq)]
pub struct GatewayAwsKeys {
    pub region: Option<String>,
    pub access_key_id: Option<String>,
    pub secret_access_key: Option<String>,
    pub session_token: Option<String>,
    /// A Bedrock API key (`AWS_BEARER_TOKEN_BEDROCK`)
    pub bearer_token: Option<String>,
}

impl std::fmt::Debug for GatewayAwsKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GatewayAwsKeys")
            .field("region", &self.region)
            .field("access_key_id", &self.access_key_id.is_some())
            .field("bearer_token", &self.bearer_token.is_some())
            .finish_non_exhaustive()
    }
}

impl GatewayAwsKeys {
    /// The names the AWS SDK in LiteLLM reads
    fn env(&self) -> Vec<String> {
        let region = self
            .region
            .as_deref()
            .unwrap_or(super::aws_auth::DEFAULT_REGION);
        let mut env = vec![format!("AWS_REGION={region}")];
        for (name, value) in [
            ("AWS_ACCESS_KEY_ID", &self.access_key_id),
            ("AWS_SECRET_ACCESS_KEY", &self.secret_access_key),
            ("AWS_SESSION_TOKEN", &self.session_token),
            ("AWS_BEARER_TOKEN_BEDROCK", &self.bearer_token),
        ] {
            if let Some(value) = value.as_ref().filter(|v| !v.is_empty()) {
                env.push(format!("{name}={value}"));
            }
        }
        env
    }
}

/// The container's environment: AWS credentials and the master key
fn container_env(keys: &GatewayAwsKeys, master_key: &str) -> Vec<String> {
    let mut env = vec![format!("LITELLM_MASTER_KEY={master_key}")];
    env.extend(keys.env());
    env
}

/// The gateway container: LiteLLM's own image as its own user, with a
/// writable root (it writes its own files), on the harness network and the
/// host's loopback. Its environment holds the provider credentials, so it
/// is only ever created through bollard, never on a command line.
fn container_spec(
    model: &str,
    network: &str,
    port: u16,
    config_file: &std::path::Path,
    env: Vec<String>,
) -> SandboxSpec {
    SandboxSpec::new(LITELLM_IMAGE)
        .image_user()
        .writable_root()
        .label("nandi.harness", "1")
        .label(
            crate::services::agents::INSTANCE_LABEL,
            crate::utils::nandi_config::instance_tag(),
        )
        .label("nandi.gateway.model", model)
        .network(network)
        .loopback_port(port)
        .memory_mb(GATEWAY_MEMORY_MB)
        .bind(
            &config_file.display().to_string(),
            CONFIG_PATH,
            sandbox::Access::ReadOnly,
        )
        .env(env)
        .command(["--config", CONFIG_PATH, "--port", &port.to_string()])
}

fn docker() -> Result<Docker, String> {
    Docker::connect_with_local_defaults().map_err(|e| format!("Docker is not available: {e}"))
}

/// Creates this home's `nandi-harness` network if it's missing, keeping
/// the problems record in step
pub async fn ensure_network() -> Result<(), String> {
    let result = create_network_if_missing(&GatewayHome::current().network).await;
    let source = "network:harness";
    match &result {
        Ok(()) => problems::clear_source(source),
        Err(e) => problems::report(
            Report::new(source, ProblemCode::NetworkCreateFailed, e)
                .retry(RetryAction::HarnessNetwork),
        ),
    }
    result
}

async fn create_network_if_missing(network: &str) -> Result<(), String> {
    let docker = docker()?;
    if docker.inspect_network(network, None).await.is_ok() {
        return Ok(());
    }
    let request = NetworkCreateRequest {
        name: network.to_string(),
        driver: Some("bridge".to_string()),
        labels: Some(HashMap::from([(
            "nandi.harness".to_string(),
            "1".to_string(),
        )])),
        ..Default::default()
    };
    match docker.create_network(request).await {
        Ok(_) => Ok(()),
        // Created concurrently
        Err(_) if docker.inspect_network(network, None).await.is_ok() => Ok(()),
        Err(e) => Err(format!("Could not create the {network} network: {e}")),
    }
}

impl GatewayService {
    /// This home's gateway; `config_dir` is under the home
    pub fn new(bus: EventBus, config_dir: PathBuf) -> Self {
        Self::for_home(bus, config_dir, GatewayHome::current())
    }

    pub fn for_home(bus: EventBus, config_dir: PathBuf, home: GatewayHome) -> Self {
        Self {
            bus,
            config_dir,
            home,
            running: Mutex::new(None),
        }
    }

    /// The only container this service creates or removes
    pub fn container_name(&self) -> &str {
        &self.home.container
    }

    /// The gateway as the egress proxy reaches it, with the master key the
    /// proxy adds on the host; `None` when it isn't running
    pub fn session_upstream(&self) -> Option<ModelUpstream> {
        let running = self.running.lock().ok()?;
        let running = running.as_ref()?;
        Some(ModelUpstream::anthropic(
            format!("http://127.0.0.1:{}", running.port),
            UpstreamAuth::Bearer(Secret::new(running.master_key.clone())),
        ))
    }

    /// The Bedrock model the gateway serves, if it runs
    pub fn model(&self) -> Option<String> {
        self.running.lock().ok()?.as_ref().map(|r| r.model.clone())
    }

    /// (Re)starts the gateway for `model` with `credentials`; returns once
    /// it answers its health check
    pub async fn start(
        &self,
        model: &str,
        keys: &GatewayAwsKeys,
    ) -> Result<LitellmGatewayStatus, String> {
        let config = render_config(model)?;
        tokio::fs::create_dir_all(&self.config_dir)
            .await
            .map_err(|e| e.to_string())?;
        let config_file = self.config_dir.join("litellm.yaml");
        tokio::fs::write(&config_file, config)
            .await
            .map_err(|e| format!("Could not write the gateway config: {e}"))?;

        // A sandbox reset in progress finishes first
        let _start = crate::services::egress::reset::starting().await;
        let docker = docker()?;
        // Pulled when missing, through the host's Docker
        crate::services::images::pull::ensure_with(
            crate::services::images::pull::is_here(LITELLM_IMAGE),
            async {
                crate::services::images::pull::pull(LITELLM_IMAGE, |line| {
                    log::debug!("[pull litellm] {line}")
                })
                .await
                .map_err(|failure| failure.message())
            },
        )
        .await?;
        ensure_network().await?;
        // Only this home's gateway: another home's keeps running
        let name = self.container_name();
        remove(&docker, name).await;
        let port = self.home.pick_port()?;
        let master_key = format!("sk-nandi-{}", uuid::Uuid::new_v4().simple());
        let body = container_spec(
            model,
            &self.home.network,
            port,
            &config_file,
            container_env(keys, &master_key),
        )
        .to_bollard();
        let options = CreateContainerOptions {
            name: Some(name.to_string()),
            ..Default::default()
        };
        let created = docker
            .create_container(Some(options), body)
            .await
            .map_err(|e| format!("Could not create the gateway container: {e}"))?;
        if let Err(e) = docker.start_container(&created.id, None).await {
            remove(&docker, name).await;
            return Err(format!("Could not start the gateway: {e}"));
        }
        if let Err(e) = wait_ready(port).await {
            remove(&docker, name).await;
            return Err(e);
        }
        let started_at = ts(now_ms());
        if let Ok(mut running) = self.running.lock() {
            *running = Some(Running {
                model: model.to_string(),
                port,
                master_key,
                container_id: created.id,
                started_at,
            });
        }
        let status = self.status().await;
        events::emit(&self.bus, &status);
        Ok(status)
    }

    /// Forgets the running record (its container was removed under it), so
    /// the next harness run starts the gateway again
    pub fn forget(&self) {
        if let Ok(mut running) = self.running.lock() {
            *running = None;
        }
    }

    pub async fn stop(&self) -> Result<LitellmGatewayStatus, String> {
        self.forget();
        remove(&docker()?, self.container_name()).await;
        let status = self.status().await;
        events::emit(&self.bus, &status);
        Ok(status)
    }

    /// What this app run started, checked against Docker
    pub async fn status(&self) -> LitellmGatewayStatus {
        let known = self.running.lock().ok().and_then(|r| {
            r.as_ref().map(|r| {
                (
                    r.model.clone(),
                    r.port,
                    r.container_id.clone(),
                    r.started_at,
                )
            })
        });
        let Some((model, port, container_id, started_at)) = known else {
            return LitellmGatewayStatus::default();
        };
        let running = match crate::runtime::container_running(&container_id).await {
            Ok(running) => running,
            Err(e) => {
                return LitellmGatewayStatus {
                    error: Some(e),
                    ..LitellmGatewayStatus::default()
                }
            }
        };
        LitellmGatewayStatus {
            running,
            endpoint: running.then(|| format!("http://127.0.0.1:{port}")),
            model: Some(model),
            container_id: Some(container_id),
            started_at: Some(started_at),
            error: (!running).then(|| "The gateway container stopped".to_string()),
        }
    }
}

/// Removes the container `name` (this home's gateway, never another's)
async fn remove(docker: &Docker, name: &str) {
    let options = RemoveContainerOptions {
        force: true,
        ..Default::default()
    };
    let _ = docker.remove_container(name, Some(options)).await;
}

/// Polls LiteLLM's liveness endpoint until it answers
async fn wait_ready(port: u16) -> Result<(), String> {
    let client = reqwest::Client::new();
    let url = format!("http://127.0.0.1:{port}/health/liveliness");
    let deadline = tokio::time::Instant::now() + READY_TIMEOUT;
    while tokio::time::Instant::now() < deadline {
        if let Ok(response) = client
            .get(&url)
            .timeout(Duration::from_secs(2))
            .send()
            .await
        {
            if response.status().is_success() {
                return Ok(());
            }
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    Err(format!(
        "The gateway did not become ready within {}s",
        READY_TIMEOUT.as_secs()
    ))
}

/// Starts the gateway with the AWS identity Bedrock sessions use
pub async fn start_litellm_gateway(
    state: &AppState,
    model: &str,
) -> Result<LitellmGatewayStatus, String> {
    let credentials = super::aws_auth::gateway_keys(state, None, None).await?;
    state.litellm_gateway().start(model, &credentials).await
}

pub async fn stop_litellm_gateway(state: &AppState) -> Result<LitellmGatewayStatus, String> {
    state.litellm_gateway().stop().await
}

pub async fn get_litellm_gateway_status(state: &AppState) -> Result<LitellmGatewayStatus, String> {
    Ok(state.litellm_gateway().status().await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_template_renders_for_a_bedrock_model() {
        let rendered = render_config("meta.llama3-3-70b-instruct-v1:0").unwrap();
        let yaml: serde_yaml::Value = serde_yaml::from_str(&rendered).unwrap();
        let models = yaml["model_list"].as_sequence().unwrap();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0]["model_name"], MODEL_ALIAS);
        assert_eq!(
            models[0]["litellm_params"]["model"],
            "bedrock/meta.llama3-3-70b-instruct-v1:0"
        );
        assert_eq!(
            models[0]["litellm_params"]["aws_region_name"],
            "os.environ/AWS_REGION"
        );
        assert_eq!(
            yaml["general_settings"]["master_key"],
            "os.environ/LITELLM_MASTER_KEY"
        );
        assert!(!rendered.contains("{{"), "every placeholder filled");
        // An already-prefixed ID isn't doubled
        let prefixed: serde_yaml::Value =
            serde_yaml::from_str(&render_config("bedrock/us.deepseek.r1-v1:0").unwrap()).unwrap();
        assert_eq!(
            prefixed["model_list"][0]["litellm_params"]["model"],
            "bedrock/us.deepseek.r1-v1:0"
        );
    }

    #[test]
    fn model_ids_cannot_inject_yaml() {
        for bad in ["", "x\"\nmaster_key: 1", "a b", "model'"] {
            assert!(render_config(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn credentials_are_env_not_config() {
        let keys = GatewayAwsKeys {
            access_key_id: Some("AKIA".into()),
            secret_access_key: Some("secret".into()),
            region: Some("eu-central-1".into()),
            ..GatewayAwsKeys::default()
        };
        let env = container_env(&keys, "sk-nandi-x");
        assert!(!format!("{keys:?}").contains("secret"));
        assert!(env.contains(&"AWS_SECRET_ACCESS_KEY=secret".to_string()));
        assert!(env.contains(&"AWS_REGION=eu-central-1".to_string()));
        assert!(env.contains(&"LITELLM_MASTER_KEY=sk-nandi-x".to_string()));
        let rendered = render_config("amazon.nova-pro-v1:0").unwrap();
        assert!(!rendered.contains("secret"));
    }

    #[test]
    fn the_gateway_listens_on_loopback_only_and_reads_its_config() {
        let body = container_spec(
            "amazon.nova-pro-v1:0",
            NETWORK,
            PORT,
            std::path::Path::new("/c/litellm.yaml"),
            vec!["LITELLM_MASTER_KEY=sk-nandi-x".to_string()],
        )
        .to_bollard();
        assert_eq!(body.image.as_deref(), Some(LITELLM_IMAGE));
        assert_eq!(
            body.labels.as_ref().unwrap()["nandi.gateway.model"],
            "amazon.nova-pro-v1:0"
        );
        let host = body.host_config.unwrap();
        assert_eq!(host.network_mode.as_deref(), Some(NETWORK));
        assert_eq!(host.cap_drop, Some(vec!["ALL".to_string()]));
        assert_eq!(
            host.security_opt,
            Some(vec!["no-new-privileges".to_string()])
        );
        let bindings = host.port_bindings.unwrap();
        let binding = &bindings[&format!("{PORT}/tcp")].as_ref().unwrap()[0];
        assert_eq!(binding.host_ip.as_deref(), Some("127.0.0.1"));
        let config = &host.mounts.unwrap()[0];
        assert_eq!(config.target.as_deref(), Some(CONFIG_PATH));
        assert_eq!(config.read_only, Some(true));
    }

    #[tokio::test]
    async fn not_running_until_started() {
        let (bus, _) = crate::services::events::tests::bus();
        let service = GatewayService::new(bus, std::env::temp_dir());
        assert_eq!(service.status().await, LitellmGatewayStatus::default());
        assert_eq!(service.session_upstream(), None);
        assert_eq!(service.model(), None);
    }

    #[test]
    fn sessions_reach_the_gateway_only_through_the_proxy_on_the_host() {
        let (bus, _) = crate::services::events::tests::bus();
        let service = GatewayService::new(bus, std::env::temp_dir());
        *service.running.lock().unwrap() = Some(Running {
            model: "meta.llama".into(),
            port: PORT,
            master_key: "sk-nandi-master".into(),
            container_id: "c".into(),
            started_at: ts(now_ms()),
        });
        assert_eq!(
            service.session_upstream(),
            Some(ModelUpstream::anthropic(
                "http://127.0.0.1:4000",
                UpstreamAuth::Bearer(Secret::new("sk-nandi-master")),
            ))
        );
    }

    #[test]
    fn a_forgotten_gateway_is_started_again() {
        let (bus, _) = crate::services::events::tests::bus();
        let service = GatewayService::new(bus, std::env::temp_dir());
        *service.running.lock().unwrap() = Some(Running {
            model: "meta.llama".into(),
            port: PORT,
            master_key: "k".into(),
            container_id: "c".into(),
            started_at: ts(now_ms()),
        });
        assert!(service.model().is_some());
        service.forget();
        assert_eq!(service.model(), None);
        assert_eq!(service.session_upstream(), None);
    }

    #[test]
    fn the_default_home_keeps_its_gateway_and_others_get_their_own() {
        let default = GatewayHome::for_scope(None);
        assert_eq!(default.container, "nandi-litellm");
        assert_eq!(default.pick_port(), Ok(PORT));
        let other = GatewayHome::for_scope(Some("ab12cd34"));
        assert_eq!(other.container, "nandi-litellm-ab12cd34");
        assert_eq!(default.network, "nandi-harness");
        assert_eq!(other.network, "nandi-harness-ab12cd34");
        assert_eq!(other.port, None, "never the default home's port");
        let picked = other.pick_port().unwrap();
        assert_ne!(picked, 0);
        // The picked port is listened on inside the container and on loopback
        let body = container_spec(
            "amazon.nova-pro-v1:0",
            &other.network,
            picked,
            std::path::Path::new("/c"),
            vec![],
        )
        .to_bollard();
        let host = body.host_config.unwrap();
        assert_eq!(host.network_mode.as_deref(), Some("nandi-harness-ab12cd34"));
        let bindings = host.port_bindings.unwrap();
        assert!(bindings.contains_key(&format!("{picked}/tcp")));
        assert!(body.cmd.unwrap().contains(&picked.to_string()));
    }

    #[test]
    fn a_service_touches_only_its_own_container_and_port() {
        let (bus, _) = crate::services::events::tests::bus();
        let other = GatewayService::for_home(
            bus,
            std::env::temp_dir(),
            GatewayHome::for_scope(Some("ab12cd34")),
        );
        assert_eq!(other.container_name(), "nandi-litellm-ab12cd34");
        *other.running.lock().unwrap() = Some(Running {
            model: "meta.llama".into(),
            port: 41234,
            master_key: "sk-nandi-other".into(),
            container_id: "c".into(),
            started_at: ts(now_ms()),
        });
        assert_eq!(
            other.session_upstream(),
            Some(ModelUpstream::anthropic(
                "http://127.0.0.1:41234",
                UpstreamAuth::Bearer(Secret::new("sk-nandi-other")),
            ))
        );
        assert_eq!(other.model().as_deref(), Some("meta.llama"));
    }
}
