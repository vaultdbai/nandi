//! Where Nandi may connect once a request is allowed.
//!
//! Names are resolved on the host, so an allowed name that points at the
//! host itself or its network (DNS rebinding, or a `*` rule) would reach what
//! no agent should: loopback services, the LAN, a cloud metadata endpoint.
//! After resolving, each address is judged ([`pick`]):
//!
//! | Address ([`net_guard`])                                  | Reached when                                    |
//! | -------------------------------------------------------- | ----------------------------------------------- |
//! | Public                                                   | the rules allow the host                        |
//! | Private network: RFC 1918, CGNAT, IPv6 unique-local      | a rule names the host exactly, or names the IP  |
//! | This computer: loopback, unspecified                     | a rule names the IP (`127.0.0.1:8080`)          |
//! | Never reachable: link-local (cloud metadata), multicast  | a rule names the IP                             |
//!
//! A wildcard (`*.corp.example`, `*`) never reaches a private address by
//! name: it also matches names like `10-0-0-1.nip.io` that point anywhere.
//! Nandi connects to the addresses checked here, never resolving again.
//! The tunnel, `/fetch` and `read_page` (`connectors::web_search`) all ask
//! here.

use std::net::{IpAddr, SocketAddr};

use crate::services::domain::net_guard;

/// What the agent's rules say about one host they allow
#[derive(Clone, Copy)]
pub struct Named<F: Fn(IpAddr) -> bool> {
    /// A rule names the host exactly, not by a wildcard
    /// (`Capabilities::names_host_exactly`)
    pub exactly: bool,
    /// Whether a rule names this IP itself (`Capabilities::names_address`)
    pub ip: F,
}

/// The addresses `host:port` may be reached at: an IP literal as is, a name
/// as resolved, then judged by [`pick`].
pub async fn reachable<F: Fn(IpAddr) -> bool>(
    host: &str,
    port: u16,
    named: Named<F>,
) -> Result<Vec<SocketAddr>, String> {
    let resolved = resolve(host, port).await?;
    pick(host, &resolved, named)
}

/// `host:port` as addresses: an IP literal as is, a name through DNS
pub async fn resolve(host: &str, port: u16) -> Result<Vec<SocketAddr>, String> {
    match net_guard::host_ip(host) {
        Some(ip) => Ok(vec![SocketAddr::new(ip, port)]),
        None => Ok(tokio::net::lookup_host((host, port))
            .await
            .map_err(|e| format!("Couldn't resolve {host}: {e}"))?
            .collect()),
    }
}

/// The addresses of `resolved` the rules let Nandi reach (see the module's
/// table); an error says why none is
pub fn pick<F: Fn(IpAddr) -> bool>(
    host: &str,
    resolved: &[SocketAddr],
    named: Named<F>,
) -> Result<Vec<SocketAddr>, String> {
    let allowed = |ip: IpAddr| {
        if !net_guard::is_internal(ip) || (named.ip)(ip) {
            return true;
        }
        named.exactly
            && net_guard::is_private(ip)
            && !net_guard::is_this_computer(ip)
            && !net_guard::never_reachable(ip)
    };
    let reachable: Vec<SocketAddr> = resolved
        .iter()
        .copied()
        .filter(|addr| allowed(addr.ip()))
        .collect();
    match (reachable.is_empty(), resolved.first()) {
        (false, _) => Ok(reachable),
        (true, Some(addr)) => Err(refusal(host, addr.ip())),
        (true, None) => Err(format!("{host} has no address")),
    }
}

/// Why `host`, at `ip`, isn't reached
fn refusal(host: &str, ip: IpAddr) -> String {
    if net_guard::is_this_computer(ip) {
        format!(
            "{host} is {ip}, an internal address on this computer. Name that IP and its port in network.allow to reach it"
        )
    } else if net_guard::never_reachable(ip) {
        format!("{host} is {ip}, a link-local or reserved internal address agents don't reach")
    } else {
        format!(
            "{host} is {ip}, an internal address. Add the exact name {host} (not a * wildcard) or name the IP in network.allow"
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addr(text: &str) -> SocketAddr {
        SocketAddr::new(text.parse().unwrap(), 443)
    }

    fn by_name(exactly: bool) -> Named<fn(IpAddr) -> bool> {
        Named {
            exactly,
            ip: |_| false,
        }
    }

    /// (how the rules name the host, what it resolves to, reached?, what
    /// the refusal says)
    #[test]
    fn an_exact_name_reaches_its_private_address_and_nothing_closer() {
        let cases: [(bool, &str, bool, &str); 10] = [
            (true, "10.1.2.3", true, ""),
            (true, "172.16.4.5", true, ""),
            (true, "192.168.1.10", true, ""),
            (true, "100.64.0.9", true, ""),
            (true, "fd12:3456::1", true, ""),
            (true, "93.184.216.34", true, ""),
            (true, "127.0.0.1", false, "this computer"),
            (true, "169.254.169.254", false, "link-local"),
            (true, "100.100.100.200", false, "link-local"),
            (false, "10.1.2.3", false, "exact name"),
        ];
        for (exactly, ip, reached, says) in cases {
            let result = pick("wiki.corp.example", &[addr(ip)], by_name(exactly));
            match result {
                Ok(addrs) => {
                    assert!(reached, "{ip} (exact: {exactly}) was reached");
                    assert_eq!(addrs, [addr(ip)]);
                }
                Err(error) => {
                    assert!(!reached, "{ip} (exact: {exactly}): {error}");
                    assert!(error.contains(says), "{ip}: {error}");
                }
            }
        }
    }

    #[test]
    fn a_rebound_name_keeps_only_what_it_may_reach() {
        let resolved = [addr("127.0.0.1"), addr("10.0.0.7")];
        let addrs = pick("wiki.corp.example", &resolved, by_name(true)).unwrap();
        assert_eq!(addrs, [addr("10.0.0.7")]);
        assert!(pick("wiki.corp.example", &resolved, by_name(false)).is_err());
    }

    #[tokio::test]
    async fn an_ip_rule_still_reaches_this_computer() {
        let nobody = by_name(false);
        let named = Named {
            exactly: false,
            ip: |ip: IpAddr| ip == IpAddr::from([127, 0, 0, 1]),
        };

        // A name that resolves to loopback (as a rebound name would)
        let error = reachable("localhost", 443, nobody).await.unwrap_err();
        assert!(error.contains("internal address"), "{error}");
        // Named exactly, loopback still needs its IP named
        assert!(reachable("localhost", 443, by_name(true)).await.is_err());
        assert!(reachable("169.254.169.254", 80, nobody).await.is_err());

        let addrs = reachable("127.0.0.1", 8080, named).await.unwrap();
        assert_eq!(addrs, [SocketAddr::from(([127, 0, 0, 1], 8080))]);
        let public = reachable("93.184.216.34", 443, nobody).await.unwrap();
        assert_eq!(public.len(), 1);
    }
}
