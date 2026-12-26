//! Where the proxy may connect once a request is allowed.
//!
//! Names are resolved on the host, so an allowed name that points at the
//! host itself or its network (DNS rebinding, or a `*` rule) would reach what
//! no agent should: loopback services, the LAN, a cloud metadata endpoint.
//! After resolving, an internal address ([`net_guard::is_internal`]) is
//! refused unless the agent's rule names that IP literally, and the proxy
//! connects to the addresses checked here, never resolving again. The tunnel
//! and `/fetch` both ask here.

use std::net::{IpAddr, SocketAddr};

use crate::services::domain::net_guard;

/// The addresses `host:port` may be reached at: an IP literal as is, a name
/// as resolved. An internal address is kept only when `named(ip)` (a rule
/// names that IP itself).
pub async fn reachable(
    host: &str,
    port: u16,
    named: impl Fn(IpAddr) -> bool,
) -> Result<Vec<SocketAddr>, String> {
    let resolved: Vec<SocketAddr> = match net_guard::host_ip(host) {
        Some(ip) => vec![SocketAddr::new(ip, port)],
        None => tokio::net::lookup_host((host, port))
            .await
            .map_err(|e| format!("Couldn't resolve {host}: {e}"))?
            .collect(),
    };
    let reachable: Vec<SocketAddr> = resolved
        .iter()
        .copied()
        .filter(|addr| !net_guard::is_internal(addr.ip()) || named(addr.ip()))
        .collect();
    match (reachable.is_empty(), resolved.first()) {
        (false, _) => Ok(reachable),
        (true, Some(addr)) => Err(format!(
            "{host} is {}, an internal address. Name that IP in network.allow to reach it",
            addr.ip()
        )),
        (true, None) => Err(format!("{host} has no address")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_internal_address_is_reached_only_when_a_rule_names_it() {
        let nobody = |_: IpAddr| false;
        let named = |ip: IpAddr| ip == IpAddr::from([127, 0, 0, 1]);

        // A name that resolves to loopback (as a rebound name would)
        let error = reachable("localhost", 443, nobody).await.unwrap_err();
        assert!(error.contains("internal address"), "{error}");
        assert!(reachable("169.254.169.254", 80, nobody).await.is_err());

        let addrs = reachable("127.0.0.1", 8080, named).await.unwrap();
        assert_eq!(addrs, [SocketAddr::from(([127, 0, 0, 1], 8080))]);
        let public = reachable("93.184.216.34", 443, nobody).await.unwrap();
        assert_eq!(public.len(), 1);
    }
}
