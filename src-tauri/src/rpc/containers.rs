//! Running containers: what Nandi has started on this computer (Settings > This computer).

use crate::services::containers::{self, ContainerRow};

super::commands! {
    /// This home's Nandi containers: agents' sandboxes and browsers, port relays and the network relay
    fn list_containers(state) -> Vec<ContainerRow> => containers::list(&state).await;

    /// Stops one of this home's Nandi containers by ID. Refuses any other container
    fn stop_container(state, id: String) -> () => containers::stop(&state, &id).await;

    /// Stops the sandboxes and browsers nobody is using: no run, open port or window
    fn stop_idle_containers(state) -> () => containers::stop_idle(&state).await;
}
