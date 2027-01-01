//! Container ports an agent opens to this computer (`ports:` in agent.md),
//! for a dev server or a preview the person wants to open.
//!
//! An agent container sits only on the internal `nandi-agents` network, so
//! Docker can't publish its ports. For each port Nandi starts a small
//! relay container (the egress relay's `relay.py` from `nandi-runtime`)
//! on the default bridge and the agent's network. It publishes one port on
//! the host's **127.0.0.1 only** (never 0.0.0.0) and forwards it to the
//! agent's port. It carries traffic in only: the agent gains no way out.
//!
//! ```text
//! browser ──127.0.0.1:53124──▶ nandi-port-<tag>-<agent>-3000 ──nandi-agents──▶ agent:3000
//! ```
//!
//! The host port is the container port when that is free on 127.0.0.1,
//! else one the OS picks ([`choose_host_port`]). The mappings live in
//! memory for the agent's page (`get_agent_ports`); a port that couldn't
//! open is logged and left out. The relays go when the container stops.

use std::collections::HashMap;
use std::net::{Ipv4Addr, TcpListener};
use std::sync::{LazyLock, Mutex};

use bollard::models::{ContainerCreateBody, NetworkConnectRequest};
use bollard::query_parameters::{
    CreateContainerOptions, ListContainersOptionsBuilder, RemoveContainerOptions,
};
use bollard::Docker;
use serde::Serialize;
use specta::Type;

use crate::runtime::{AgentUser, DEFAULT_RUNTIME_IMAGE};
use crate::sandbox::{SandboxSpec, BRIDGE_NETWORK};
use crate::services::domain::net_guard;

/// The only address a port is published on
pub const BIND_ADDRESS: Ipv4Addr = Ipv4Addr::LOCALHOST;
/// Names the agent container a relay serves, so it goes with it
pub(crate) const FOR_LABEL: &str = "org.nandi.port-for";
const RELAY_MEMORY_MB: u32 = 64;

/// One open port: where the person reaches the agent's container port
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PortMapping {
    pub container_port: u16,
    pub host_port: u16,
    /// `http://127.0.0.1:<host port>`
    pub url: String,
}

impl PortMapping {
    pub fn new(container_port: u16, host_port: u16) -> Self {
        Self {
            container_port,
            host_port,
            url: format!("http://{BIND_ADDRESS}:{host_port}"),
        }
    }
}

/// Agent ID → (its container's ID, its open ports)
type OpenPorts = HashMap<String, (String, Vec<PortMapping>)>;

static OPEN: LazyLock<Mutex<OpenPorts>> = LazyLock::new(Mutex::default);

fn open() -> std::sync::MutexGuard<'static, OpenPorts> {
    OPEN.lock().unwrap_or_else(|e| e.into_inner())
}

/// Forgets every open port (their relays were removed with a sandbox reset)
pub fn forget_all() {
    open().clear();
}

/// Forgets one open port (its relay was stopped from Settings)
pub fn forget_port(agent_id: &str, container_port: u16) {
    if let Some((_, ports)) = open().get_mut(agent_id) {
        ports.retain(|m| m.container_port != container_port);
    }
}

/// The agent's open ports, for its page. Empty when its container isn't
/// running or it opens none.
pub fn mappings(agent_id: &str) -> Vec<PortMapping> {
    open()
        .get(agent_id)
        .map(|(_, ports)| ports.clone())
        .unwrap_or_default()
}

/// Every host port any agent's page is published on now: Nandi's own
/// listeners, never reached through an agent's network.allow
pub fn host_ports() -> Vec<u16> {
    open()
        .values()
        .flat_map(|(_, ports)| ports.iter().map(|p| p.host_port))
        .collect()
}

/// Whether `url` is a page on one of `agent_id`'s own open ports
/// (`http://127.0.0.1:<host port>/...`) and nothing else on this computer
pub fn own_port(agent_id: &str, url: &str) -> bool {
    is_own_port(&mappings(agent_id), url)
}

fn is_own_port(mappings: &[PortMapping], url: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url.trim()) else {
        return false;
    };
    parsed.scheme() == "http"
        && parsed.host_str().is_some_and(net_guard::is_loopback_name)
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed
            .port()
            .is_some_and(|port| mappings.iter().any(|m| m.host_port == port))
}

/// The host port for `wanted`: itself when free, else any free one, never
/// one already given out (`taken`)
pub fn choose_host_port(
    wanted: u16,
    taken: &[u16],
    is_free: impl Fn(u16) -> bool,
    any_free: impl Fn() -> Option<u16>,
) -> Option<u16> {
    if !taken.contains(&wanted) && is_free(wanted) {
        return Some(wanted);
    }
    // A few tries: the OS may hand back one we already gave out
    (0..8)
        .filter_map(|_| any_free())
        .find(|port| !taken.contains(port))
}

fn is_free(port: u16) -> bool {
    TcpListener::bind((BIND_ADDRESS, port)).is_ok()
}

fn any_free() -> Option<u16> {
    TcpListener::bind((BIND_ADDRESS, 0))
        .and_then(|listener| listener.local_addr())
        .map(|addr| addr.port())
        .ok()
}

fn relay_name(agent_container: &str, container_port: u16) -> String {
    format!("{agent_container}-port-{container_port}")
}

/// The relay for one port: `relay.py` listening on `host_port`, published
/// on 127.0.0.1 only, forwarding to the agent's `container_port`
fn relay_config(
    agent_container: &str,
    container_id: &str,
    mapping: &PortMapping,
) -> ContainerCreateBody {
    let listen = mapping.host_port.to_string();
    let target = mapping.container_port.to_string();
    SandboxSpec::new(DEFAULT_RUNTIME_IMAGE)
        .command([
            "python",
            "/opt/nandi/relay.py",
            listen.as_str(),
            agent_container,
            target.as_str(),
        ])
        .label(FOR_LABEL, container_id)
        .label(
            crate::services::agents::INSTANCE_LABEL,
            crate::utils::nandi_config::instance_tag(),
        )
        .user(AgentUser::IMAGE)
        .network(BRIDGE_NETWORK)
        .loopback_port(mapping.host_port)
        .memory_mb(RELAY_MEMORY_MB)
        .pids(64)
        .init()
        .to_bollard()
}

/// Opens `ports` of the agent's running container on 127.0.0.1. Never
/// fails the run: a port that can't open is logged and left out.
pub async fn open_for(
    docker: &Docker,
    agent_id: &str,
    agent_container: &str,
    container_id: &str,
    network: &str,
    ports: &[u16],
) {
    let mut opened = Vec::new();
    for &port in ports {
        let taken: Vec<u16> = opened.iter().map(|m: &PortMapping| m.host_port).collect();
        let Some(host_port) = choose_host_port(port, &taken, is_free, any_free) else {
            log::warn!("No free port on 127.0.0.1 for agent '{agent_id}' port {port}");
            continue;
        };
        let mapping = PortMapping::new(port, host_port);
        match start_relay(docker, agent_container, container_id, network, &mapping).await {
            Ok(()) => {
                log::info!("Agent '{agent_id}' port {port} → {}", mapping.url);
                opened.push(mapping);
            }
            Err(e) => log::warn!("Agent '{agent_id}' port {port} didn't open: {e}"),
        }
    }
    open().insert(agent_id.to_string(), (container_id.to_string(), opened));
}

async fn start_relay(
    docker: &Docker,
    agent_container: &str,
    container_id: &str,
    network: &str,
    mapping: &PortMapping,
) -> Result<(), String> {
    let name = relay_name(agent_container, mapping.container_port);
    // The network may have been pruned since the agent started
    crate::services::egress::relay::ensure_agent_network().await?;
    remove(docker, &name).await;
    let created = docker
        .create_container(
            Some(CreateContainerOptions {
                name: Some(name.clone()),
                ..Default::default()
            }),
            relay_config(agent_container, container_id, mapping),
        )
        .await
        .map_err(|e| format!("couldn't create {name}: {e}"))?;
    let started = async {
        docker
            .connect_network(
                network,
                NetworkConnectRequest {
                    container: created.id.clone(),
                    endpoint_config: None,
                },
            )
            .await
            .map_err(|e| format!("couldn't attach {name}: {e}"))?;
        docker
            .start_container(&created.id, None)
            .await
            .map_err(|e| format!("couldn't start {name}: {e}"))
    }
    .await;
    if started.is_err() {
        remove(docker, &created.id).await;
    }
    started
}

/// Removes the port relays of the agent container `container_id`
pub async fn close_for(docker: &Docker, container_id: &str) {
    open().retain(|_, (container, _)| container != container_id);
    let filters = HashMap::from([(
        "label".to_string(),
        vec![format!("{FOR_LABEL}={container_id}")],
    )]);
    let options = ListContainersOptionsBuilder::default()
        .all(true)
        .filters(&filters)
        .build();
    let Ok(relays) = docker.list_containers(Some(options)).await else {
        return;
    };
    for relay in relays {
        if let Some(id) = relay.id {
            remove(docker, &id).await;
        }
    }
}

async fn remove(docker: &Docker, name_or_id: &str) {
    let options = RemoveContainerOptions {
        force: true,
        ..Default::default()
    };
    let _ = docker.remove_container(name_or_id, Some(options)).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_agent_s_own_ports_count_as_its_own() {
        let open = [PortMapping::new(3000, 53_124)];
        assert!(is_own_port(&open, "http://127.0.0.1:53124/chart.html"));
        assert!(is_own_port(&open, "http://localhost:53124/"));
        assert!(!is_own_port(&open, "http://127.0.0.1:3000/"));
        assert!(!is_own_port(&open, "http://127.0.0.1:53125/"));
        assert!(!is_own_port(&open, "https://127.0.0.1:53124/"));
        assert!(!is_own_port(&open, "http://evil.com:53124/"));
        assert!(!is_own_port(&open, "http://u:p@127.0.0.1:53124/"));
        assert!(!is_own_port(&[], "http://127.0.0.1:53124/"));
    }

    #[test]
    fn the_wanted_port_is_kept_when_free() {
        assert_eq!(
            choose_host_port(3000, &[], |_| true, || Some(53_124)),
            Some(3000)
        );
    }

    #[test]
    fn a_taken_port_gets_a_free_one() {
        assert_eq!(
            choose_host_port(3000, &[], |_| false, || Some(53_124)),
            Some(53_124)
        );
        // Never one already given to this agent
        let next = std::cell::Cell::new(53_124);
        let any = || {
            let port = next.get();
            next.set(port + 1);
            Some(port)
        };
        assert_eq!(
            choose_host_port(3000, &[3000, 53_124], |_| true, any),
            Some(53_125)
        );
        assert_eq!(choose_host_port(3000, &[], |_| false, || None), None);
    }

    #[test]
    fn ports_open_on_loopback_only() {
        assert_eq!(BIND_ADDRESS.to_string(), "127.0.0.1");
        let mapping = PortMapping::new(3000, 53_124);
        assert_eq!(mapping.url, "http://127.0.0.1:53124");
        let body = relay_config("nandi-agent-x-dev", "abc", &mapping);
        let bindings = body
            .host_config
            .and_then(|h| h.port_bindings)
            .expect("published");
        assert_eq!(bindings.len(), 1);
        for binding in bindings.values().flatten().flatten() {
            assert_eq!(binding.host_ip.as_deref(), Some("127.0.0.1"));
            assert_eq!(binding.host_port.as_deref(), Some("53124"));
        }
        assert_eq!(
            body.cmd.unwrap(),
            [
                "python",
                "/opt/nandi/relay.py",
                "53124",
                "nandi-agent-x-dev",
                "3000"
            ]
        );
        assert_eq!(body.labels.unwrap()[FOR_LABEL], "abc");
    }

    #[test]
    fn a_real_free_port_binds() {
        let port = any_free().expect("a free port");
        assert!(is_free(port));
        let _held = TcpListener::bind((BIND_ADDRESS, port)).unwrap();
        assert!(!is_free(port));
    }
}
