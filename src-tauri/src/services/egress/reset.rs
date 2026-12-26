//! "Reset sandbox": removes Nandi's own containers and networks, then makes
//! the agent network and the egress relay again. For when Docker's state
//! drifted (a `docker network prune`, a half-started container, a dead
//! network). Only what Nandi labelled is touched: never other containers,
//! volumes or images.

use std::collections::HashMap;

use bollard::models::{ContainerSummary, Network};
use bollard::query_parameters::{ListContainersOptionsBuilder, RemoveContainerOptions};
use bollard::Docker;
use serde::{Deserialize, Serialize};
use specta::Type;

use super::relay::{self, RelayImage};
use crate::db;
use crate::services::AppState;

/// A label on every container Nandi creates (agent, egress relay,
/// harness and gateway, connector, pilot, port relay)
const CONTAINER_LABELS: [&str; 6] = [
    crate::services::agents::AGENT_ID_LABEL,
    "nandi.egress",
    "nandi.harness",
    "nandi.connector",
    "nandi.pilot",
    "org.nandi.port-for",
];

/// What a reset removed
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SandboxReset {
    pub containers_removed: u32,
    pub networks_removed: u32,
    /// Things Docker wouldn't remove (the sandbox is still made again)
    pub warnings: Vec<String>,
}

/// Whether a container is Nandi's: it carries one of Nandi's labels, and
/// if it names an instance, that is this one
pub(crate) fn is_nandi_container(labels: &HashMap<String, String>, instance: &str) -> bool {
    let ours = CONTAINER_LABELS.iter().any(|key| labels.contains_key(*key));
    let instance_ok = labels
        .get(crate::services::agents::INSTANCE_LABEL)
        .is_none_or(|tag| tag == instance);
    ours && instance_ok
}

/// Whether a network is one of this home's: its name is one `own` names
/// and it carries Nandi's label
pub(crate) fn is_nandi_network(
    name: &str,
    labels: &HashMap<String, String>,
    own: &[String],
) -> bool {
    own.iter().any(|n| n == name)
        && (labels.contains_key("nandi.agents") || labels.contains_key("nandi.harness"))
}

/// Why a reset must wait, or `None` when it may go ahead
pub(crate) fn refusal(active_runs: usize) -> Option<String> {
    (active_runs > 0).then(|| {
        let runs = if active_runs == 1 {
            "1 run is".to_string()
        } else {
            format!("{active_runs} runs are")
        };
        format!("{runs} still going. Stop or finish it, then reset the sandbox.")
    })
}

fn nandi_containers(all: Vec<ContainerSummary>, instance: &str) -> Vec<(String, String)> {
    all.into_iter()
        .filter(|c| is_nandi_container(&c.labels.clone().unwrap_or_default(), instance))
        .filter_map(|c| {
            let name = c
                .names
                .and_then(|n| n.into_iter().next())
                .unwrap_or_default();
            Some((c.id?, name.trim_start_matches('/').to_string()))
        })
        .collect()
}

fn nandi_networks(all: Vec<Network>, own: &[String]) -> Vec<String> {
    all.into_iter()
        .filter_map(|n| {
            let name = n.name?;
            is_nandi_network(&name, &n.labels.unwrap_or_default(), own).then_some(name)
        })
        .collect()
}

/// Stops and removes Nandi's containers and this home's networks, then
/// creates the agent network and the egress relay again. Refuses while a
/// run is active.
pub async fn reset_sandbox(state: &AppState) -> Result<SandboxReset, String> {
    let active = state
        .db()
        .call(|conn| db::active_runs(conn))
        .await?
        .len();
    if let Some(reason) = refusal(active) {
        return Err(reason);
    }
    let docker = Docker::connect_with_local_defaults()
        .map_err(|e| format!("Docker is not available: {e}"))?;
    let mut report = SandboxReset::default();

    let options = ListContainersOptionsBuilder::default().all(true).build();
    let all = docker
        .list_containers(Some(options))
        .await
        .map_err(|e| format!("Could not list Docker's containers: {e}"))?;
    for (id, name) in nandi_containers(all, crate::utils::nandi_config::instance_tag()) {
        let remove = RemoveContainerOptions {
            force: true,
            ..Default::default()
        };
        match docker.remove_container(&id, Some(remove)).await {
            Ok(()) => report.containers_removed += 1,
            Err(bollard::errors::Error::DockerResponseServerError {
                status_code: 404, ..
            }) => {}
            Err(e) => report.warnings.push(format!("{name}: {e}")),
        }
    }
    crate::services::agent_ports::forget_all();

    let own = [
        relay::agent_network(),
        crate::services::harness::gateway::GatewayHome::current().network,
    ];
    let networks = docker
        .list_networks(None::<bollard::query_parameters::ListNetworksOptions>)
        .await
        .map_err(|e| format!("Could not list Docker's networks: {e}"))?;
    for name in nandi_networks(networks, &own) {
        match docker.remove_network(&name).await {
            Ok(()) => report.networks_removed += 1,
            Err(e) => report.warnings.push(format!("{name}: {e}")),
        }
    }

    relay::ensure_ready(RelayImage::Runtime).await?;
    crate::services::harness::gateway::ensure_network().await?;
    log::info!(
        "Sandbox reset: {} containers, {} networks removed",
        report.containers_removed,
        report.networks_removed
    );
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn only_containers_with_nandi_labels_are_selected() {
        assert!(is_nandi_container(&labels(&[("nandi.agent.id", "a")]), "me"));
        assert!(is_nandi_container(&labels(&[("nandi.egress", "1")]), "me"));
        assert!(is_nandi_container(&labels(&[("nandi.harness", "1")]), "me"));
        assert!(is_nandi_container(
            &labels(&[("org.nandi.port-for", "abc")]),
            "me"
        ));
        assert!(!is_nandi_container(&labels(&[]), "me"));
        assert!(!is_nandi_container(
            &labels(&[("com.docker.compose.project", "x")]),
            "me"
        ));
    }

    #[test]
    fn another_instances_agent_is_left_alone() {
        let theirs = labels(&[("nandi.agent.id", "a"), ("nandi.instance", "other")]);
        assert!(!is_nandi_container(&theirs, "me"));
        let ours = labels(&[("nandi.agent.id", "a"), ("nandi.instance", "me")]);
        assert!(is_nandi_container(&ours, "me"));
    }

    #[test]
    fn only_this_homes_labelled_networks_are_selected() {
        let own = ["nandi-agents".to_string(), "nandi-harness".to_string()];
        let tagged = labels(&[("nandi.agents", "1")]);
        assert!(is_nandi_network("nandi-agents", &tagged, &own));
        assert!(!is_nandi_network("nandi-agents", &labels(&[]), &own));
        assert!(!is_nandi_network("bridge", &tagged, &own));
        assert!(!is_nandi_network("other-agents", &tagged, &own));
    }

    #[test]
    fn listings_are_filtered_to_nandi_items() {
        let container = |id: &str, pairs: &[(&str, &str)]| ContainerSummary {
            id: Some(id.to_string()),
            names: Some(vec![format!("/{id}-name")]),
            labels: Some(labels(pairs)),
            ..Default::default()
        };
        let picked = nandi_containers(
            vec![
                container("a", &[("nandi.agent.id", "x")]),
                container("b", &[]),
            ],
            "me",
        );
        assert_eq!(picked, [("a".to_string(), "a-name".to_string())]);

        let network = |name: &str, pairs: &[(&str, &str)]| Network {
            name: Some(name.to_string()),
            labels: Some(labels(pairs)),
            ..Default::default()
        };
        let own = ["nandi-agents".to_string()];
        let picked = nandi_networks(
            vec![
                network("nandi-agents", &[("nandi.agents", "1")]),
                network("mine", &[]),
            ],
            &own,
        );
        assert_eq!(picked, ["nandi-agents"]);
    }

    #[test]
    fn a_reset_waits_for_active_runs() {
        assert_eq!(refusal(0), None);
        assert!(refusal(1).unwrap().starts_with("1 run is still going"));
        assert!(refusal(3).unwrap().starts_with("3 runs are still going"));
    }
}
