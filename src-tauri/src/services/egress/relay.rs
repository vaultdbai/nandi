//! The agents' network and its one way out.
//!
//! Every agent container (Nandi's tool sandbox and the coding agents' one)
//! joins only `nandi-agents`, a Docker network created `--internal`: no
//! route to the internet or to the host. The `nandi-egress` relay sits on
//! that network and on Docker's default bridge, and forwards whatever
//! reaches it to the host egress proxy. The proxy authenticates each
//! request by the agent's proxy token and enforces its agent.md, so a
//! process that ignores `HTTPS_PROXY` simply can't get out.
//!
//! ```text
//! agent ──nandi-agents──▶ nandi-egress:11435 ──bridge──▶ host.docker.internal:<proxy port>
//! ```
//!
//! A home other than `~/.nandi` gets its own network and relay, named with
//! its instance tag (`nandi-agents-<tag>`, `nandi-egress-<tag>`), so two
//! Nandis on one machine never share a way out. Agents still dial
//! `nandi-egress`: the relay carries that alias on its home's network.
//!
//! On Docker Desktop `host.docker.internal` reaches the host's loopback,
//! where the proxy listens. On a Linux engine it's the default bridge's
//! gateway, so the proxy listens on that one address too
//! ([`super::listen_on_bridge_gateway`]).
//!
//! The relay runs from whichever sandbox image is starting an agent: a
//! Python script in `nandi-runtime`, a Node one in `nandi-harness`.

use std::collections::HashMap;

use bollard::models::{
    ContainerCreateBody, EndpointSettings, NetworkConnectRequest, NetworkCreateRequest,
};
use bollard::query_parameters::{CreateContainerOptions, RemoveContainerOptions};
use bollard::Docker;

use crate::sandbox::{SandboxSpec, BRIDGE_NETWORK};
use crate::services::problems::{self, ProblemCode, Report, RetryAction};

/// The relay's host name, as agents reach it on [`agent_network`]: its
/// container name in the default home, an alias on the network in others
pub const RELAY_HOST: &str = "nandi-egress";
/// Where the relay listens on [`agent_network`]
pub const RELAY_PORT: u16 = 11435;
/// Names the host proxy port the relay forwards to, so a relay left from
/// a run whose proxy took another port is replaced
const TARGET_LABEL: &str = "org.nandi.egress.target";
const RELAY_MEMORY_MB: u32 = 64;

/// How a sandbox image runs the relay
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayImage {
    /// `nandi-runtime`: Python
    Runtime,
    /// `nandi-harness`: Node
    Harness,
    /// `nandi-connectors`: Node
    Connectors,
}

impl RelayImage {
    fn image(self) -> &'static str {
        match self {
            Self::Runtime => crate::runtime::DEFAULT_RUNTIME_IMAGE,
            Self::Harness => crate::services::harness::HARNESS_IMAGE,
            Self::Connectors => crate::runtime::CONNECTORS_IMAGE,
        }
    }

    /// The sandbox image that runs the relay
    fn sandbox_image(self) -> crate::services::images::SandboxImage {
        use crate::services::images::SandboxImage;
        match self {
            Self::Runtime => SandboxImage::Runtime,
            Self::Harness => SandboxImage::Harness,
            Self::Connectors => SandboxImage::Connectors,
        }
    }

    fn command(self, target_port: u16) -> Vec<String> {
        let (interpreter, script) = match self {
            Self::Runtime => ("python", "/opt/nandi/relay.py"),
            Self::Harness | Self::Connectors => ("node", "/opt/nandi/relay.mjs"),
        };
        [
            interpreter,
            script,
            &RELAY_PORT.to_string(),
            "host.docker.internal",
            &target_port.to_string(),
        ]
        .iter()
        .map(|s| s.to_string())
        .collect()
    }
}

/// The internal network this home's agents join
pub fn agent_network() -> String {
    crate::utils::nandi_config::per_home_name("nandi-agents")
}

/// This home's relay container
pub fn relay_container() -> String {
    crate::utils::nandi_config::per_home_name(RELAY_HOST)
}

fn docker() -> Result<Docker, String> {
    Docker::connect_with_local_defaults().map_err(|e| format!("Docker is not available: {e}"))
}

/// Creates [`agent_network`] (internal) and starts the relay if either is
/// missing. Agents must not start without both: they'd have no way out,
/// or (on a non-internal network) one that skips the proxy.
///
/// The relay's own image is pulled first when it is missing, so a reset or
/// a pilot start on a computer without it still comes back.
pub async fn ensure_ready(image: RelayImage) -> Result<(), String> {
    crate::services::images::ensure(image.sandbox_image()).await?;
    let docker = docker()?;
    ensure_network(&docker, &agent_network()).await?;
    reach_the_proxy(&docker).await?;
    ensure_relay(&docker, image).await
}

/// Makes the host proxy listen where the relay dials it. The relay is on
/// Docker's default bridge and dials `host.docker.internal`, which
/// `host-gateway` maps to that bridge's gateway on a Linux engine
/// (`docker network inspect bridge`): the proxy listens there too. Docker
/// Desktop (Windows, macOS) forwards `host.docker.internal` to the host's
/// loopback, where the proxy already is.
async fn reach_the_proxy(docker: &Docker) -> Result<(), String> {
    if !cfg!(target_os = "linux") {
        return Ok(());
    }
    let bridge = docker
        .inspect_network("bridge", None)
        .await
        .map_err(|e| format!("Could not read Docker's bridge network: {e}"))?;
    match bridge_gateway(bridge.ipam.and_then(|ipam| ipam.config).unwrap_or_default()) {
        Some(gateway) => super::listen_on_bridge_gateway(gateway),
        None => Err("Docker's bridge network has no IPv4 gateway".to_string()),
    }
}

/// The first IPv4 gateway of a network's address pools
fn bridge_gateway(config: Vec<bollard::models::IpamConfig>) -> Option<std::net::IpAddr> {
    config
        .into_iter()
        .filter_map(|pool| pool.gateway?.parse::<std::net::IpAddr>().ok())
        .find(std::net::IpAddr::is_ipv4)
}

/// Creates [`agent_network`] if it's missing (also Try again on Home)
pub(crate) async fn ensure_agent_network() -> Result<(), String> {
    ensure_network(&docker()?, &agent_network()).await
}

/// [`ensure_agent_network`] for a network named `name` (the sandbox suite)
#[cfg(test)]
pub(crate) async fn ensure_network_named(name: &str) -> Result<(), String> {
    create_network_if_missing(&docker()?, name).await
}

/// [`create_network_if_missing`], keeping the problems record in step
async fn ensure_network(docker: &Docker, name: &str) -> Result<(), String> {
    let result = create_network_if_missing(docker, name).await;
    let source = "network:agents";
    match &result {
        Ok(()) => problems::clear_source(source),
        Err(e) => problems::report(
            Report::new(source, ProblemCode::NetworkCreateFailed, e)
                .retry(RetryAction::AgentNetwork),
        ),
    }
    result
}

async fn create_network_if_missing(docker: &Docker, name: &str) -> Result<(), String> {
    if let Ok(network) = docker.inspect_network(name, None).await {
        // A same-named network that isn't internal would let agents out
        return if network.internal == Some(true) {
            Ok(())
        } else {
            Err(format!(
                "The Docker network {name} exists but isn't internal. Remove it \
                 (docker network rm {name}) and Nandi recreates it."
            ))
        };
    }
    let request = NetworkCreateRequest {
        name: name.to_string(),
        driver: Some("bridge".to_string()),
        internal: Some(true),
        labels: Some(HashMap::from([(
            "nandi.agents".to_string(),
            "1".to_string(),
        )])),
        ..Default::default()
    };
    match docker.create_network(request).await {
        Ok(_) => Ok(()),
        // Created concurrently
        Err(_) if docker.inspect_network(name, None).await.is_ok() => Ok(()),
        Err(e) => Err(format!("Could not create the {name} network: {e}")),
    }
}

async fn ensure_relay(docker: &Docker, image: RelayImage) -> Result<(), String> {
    let target = super::proxy_port();
    let (name, network) = (relay_container(), agent_network());
    if let Ok(info) = docker.inspect_container(&name, None).await {
        let running = info.state.and_then(|s| s.running).unwrap_or(false);
        let same_target = info
            .config
            .and_then(|c| c.labels)
            .and_then(|labels| labels.get(TARGET_LABEL).cloned())
            == Some(target.to_string());
        let network_id = docker
            .inspect_network(&network, None)
            .await
            .ok()
            .and_then(|n| n.id);
        let on_network = info
            .network_settings
            .and_then(|s| s.networks)
            .is_some_and(|networks| attached_to(&networks, &network, network_id.as_deref()));
        if running && same_target && on_network {
            return Ok(());
        }
    }
    remove(docker).await;
    let created = docker
        .create_container(
            Some(CreateContainerOptions {
                name: Some(name.clone()),
                ..Default::default()
            }),
            relay_config(image, target),
        )
        .await
        .map_err(|e| format!("Could not create the egress relay: {e}"))?;
    let started = async {
        docker
            .connect_network(&network, relay_endpoint(created.id.clone()))
            .await
            .map_err(|e| format!("Could not attach the egress relay: {e}"))?;
        docker
            .start_container(&created.id, None)
            .await
            .map_err(|e| format!("Could not start the egress relay: {e}"))
    }
    .await;
    if started.is_err() {
        remove(docker).await;
    }
    started?;
    log::info!("Started the egress relay ({name} → host port {target})");
    Ok(())
}

/// Whether a container's endpoints include `name` on the network that has
/// `network_id` now. After `docker network prune` and a re-create, the name
/// is the same but the ID differs, and the container is on a dead network.
fn attached_to(
    networks: &HashMap<String, EndpointSettings>,
    name: &str,
    network_id: Option<&str>,
) -> bool {
    networks.get(name).is_some_and(|endpoint| {
        network_id.is_none_or(|id| endpoint.network_id.as_deref() == Some(id))
    })
}

/// Whether Docker's error says a network is gone (pruned or removed under a
/// container that still names it)
pub(crate) fn network_is_gone(error: &str) -> bool {
    let error = error.to_lowercase();
    error.contains("network") && (error.contains("not found") || error.contains("no such network"))
}

/// Whether a failed container start is worth one more try: the network is
/// gone and this was the first try. Then Nandi removes its container, makes
/// the network again (`ensure_ready`) and creates the container afresh.
pub(crate) fn should_recreate(error: &str, already_retried: bool) -> bool {
    !already_retried && network_is_gone(error)
}

/// The relay joins its home's agent network under [`RELAY_HOST`]
fn relay_endpoint(container: String) -> NetworkConnectRequest {
    NetworkConnectRequest {
        container,
        endpoint_config: Some(EndpointSettings {
            aliases: Some(vec![RELAY_HOST.to_string()]),
            ..Default::default()
        }),
    }
}

fn relay_config(image: RelayImage, target_port: u16) -> ContainerCreateBody {
    SandboxSpec::new(image.image())
        // Past the harness image's entrypoint (it only sets up Codex)
        .entrypoint("")
        .command(image.command(target_port))
        .label("nandi.egress", "1")
        .label(
            crate::services::agents::INSTANCE_LABEL,
            crate::utils::nandi_config::instance_tag(),
        )
        .label(TARGET_LABEL, &target_port.to_string())
        // The default bridge: its way to the host
        .network(BRIDGE_NETWORK)
        .reaches_host()
        .memory_mb(RELAY_MEMORY_MB)
        .pids(64)
        .init()
        .to_bollard()
}

async fn remove(docker: &Docker) {
    let options = RemoveContainerOptions {
        force: true,
        ..Default::default()
    };
    let _ = docker
        .remove_container(&relay_container(), Some(options))
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_relay_forwards_to_the_host_proxy_and_holds_nothing() {
        let config = relay_config(RelayImage::Harness, 12345);
        assert_eq!(
            config.cmd.as_deref().unwrap(),
            [
                "node",
                "/opt/nandi/relay.mjs",
                "11435",
                "host.docker.internal",
                "12345"
            ]
        );
        assert_eq!(config.entrypoint.as_deref(), Some(&[][..]));
        assert_eq!(config.labels.as_ref().unwrap()[TARGET_LABEL], "12345");
        assert!(config.env.is_none(), "no secrets or tokens");
        let host = config.host_config.unwrap();
        assert_eq!(host.network_mode.as_deref(), Some("bridge"));
        assert_eq!(host.readonly_rootfs, Some(true));
        assert_eq!(host.cap_drop.as_deref(), Some(&["ALL".to_string()][..]));

        let python = relay_config(RelayImage::Runtime, PROXY);
        assert_eq!(python.cmd.unwrap()[..2], ["python", "/opt/nandi/relay.py"]);
    }

    #[test]
    fn a_container_on_a_re_created_network_is_not_attached() {
        let endpoint = |id: &str| EndpointSettings {
            network_id: Some(id.to_string()),
            ..Default::default()
        };
        let networks = HashMap::from([("nandi-agents".to_string(), endpoint("old"))]);
        assert!(attached_to(&networks, "nandi-agents", Some("old")));
        assert!(!attached_to(&networks, "nandi-agents", Some("new")));
        assert!(!attached_to(&networks, "other", Some("old")));
        assert!(attached_to(&networks, "nandi-agents", None));
    }

    #[test]
    fn a_missing_network_is_recreated_once() {
        let gone = "Failed to start: network nandi-agents not found";
        assert!(network_is_gone(gone));
        assert!(network_is_gone("Error: No such network: abc"));
        assert!(!network_is_gone("port is already allocated"));
        assert!(should_recreate(gone, false));
        assert!(!should_recreate(gone, true));
        assert!(!should_recreate("image not found", false));
    }

    #[test]
    fn agents_reach_the_relay_by_one_name_in_every_home() {
        let endpoint = relay_endpoint("abc".into());
        assert_eq!(endpoint.container, "abc");
        assert_eq!(
            endpoint.endpoint_config.unwrap().aliases.unwrap(),
            [RELAY_HOST]
        );
        assert!(relay_container().starts_with(RELAY_HOST));
        assert!(agent_network().starts_with("nandi-agents"));
    }

    #[test]
    fn the_proxy_listens_on_the_bridge_s_ipv4_gateway() {
        use bollard::models::IpamConfig;
        let pool = |gateway: Option<&str>| IpamConfig {
            gateway: gateway.map(str::to_string),
            ..Default::default()
        };
        assert_eq!(
            bridge_gateway(vec![
                pool(None),
                pool(Some("fd00::1")),
                pool(Some("172.17.0.1")),
            ]),
            Some("172.17.0.1".parse().unwrap())
        );
        assert_eq!(bridge_gateway(vec![pool(Some("not an ip"))]), None);
        assert_eq!(bridge_gateway(Vec::new()), None);
    }

    const PROXY: u16 = super::super::PROXY_PORT;
}
