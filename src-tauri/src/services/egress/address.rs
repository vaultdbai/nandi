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
//! | This computer: loopback, unspecified                     | a rule names the IP and port (`127.0.0.1:8080`) |
//! | Never reachable: link-local (cloud metadata), multicast  | a rule names the IP                             |
//!
//! Even then, some ports on this computer are never reached: Nandi's own
//! (its server and its egress proxy, read at runtime) and Docker's API
//! ([`net_guard::refused_local_port`]). The check is here, not only in the
//! Settings form, so a hand-edited agent.md can't get around it.
//!
//! The proxy runs on the host, so it dials this computer's own loopback:
//! `localhost` and `host.docker.internal` (what a container calls the host)
//! resolve to `127.0.0.1` ([`resolve`]), the port the person named.
//!
//! A wildcard (`*.corp.example`, `*`) never reaches a private address by
//! name: it also matches names like `10-0-0-1.nip.io` that point anywhere.
//! Nandi connects to the addresses checked here, never resolving again.
//! The tunnel, `/fetch` and `read_page` (`connectors::web_search`) all ask
//! here.

use std::net::{IpAddr, SocketAddr};
use std::sync::Mutex;

use crate::services::domain::{net_guard, site_pattern};

/// The loopback ports Nandi listens on now, besides the proxy's own
static LISTENING: Mutex<Vec<u16>> = Mutex::new(Vec::new());

fn listening() -> std::sync::MutexGuard<'static, Vec<u16>> {
    LISTENING.lock().unwrap_or_else(|e| e.into_inner())
}

/// A port Nandi listens on, held while it does: it goes when dropped
pub struct OwnPort(u16);

/// Records that Nandi listens on `port` until the returned guard is dropped
/// (a browser's door, a sign-in redirect), so no agent reaches it
pub fn hold_port(port: u16) -> OwnPort {
    listening().push(port);
    OwnPort(port)
}

impl Drop for OwnPort {
    fn drop(&mut self) {
        let mut ports = listening();
        if let Some(at) = ports.iter().position(|p| *p == self.0) {
            ports.remove(at);
        }
    }
}

/// Records the port Nandi's own server listens on (for as long as the
/// process runs), so no agent reaches it
pub fn note_server_port(port: u16) {
    listening().push(port);
}

/// Nandi's own ports now: the server, the egress proxy, the browsers'
/// doors, the sign-in redirects, and the ports agents' pages are published
/// on (another agent's dev server isn't one an agent may reach)
pub fn nandi_ports() -> Vec<u16> {
    let mut ports = vec![
        crate::http::DEFAULT_SERVER_PORT,
        super::PROXY_PORT,
        super::proxy_port(),
    ];
    ports.extend(listening().iter());
    ports.extend(crate::services::agent_ports::host_ports());
    ports
}

/// Whether `ip` is an address of this computer itself: loopback, Docker's
/// bridge gateway where the proxy listens too, or any address of one of its
/// network interfaces (a socket binds there only then)
fn is_host_address(ip: IpAddr) -> bool {
    net_guard::is_this_computer(ip)
        || super::is_bridge_gateway(ip)
        || std::net::TcpListener::bind((ip, 0)).is_ok()
}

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

/// `host:port` as addresses: an IP literal as is, the names for this
/// computer (`localhost`, `::1`, `host.docker.internal`) as its IPv4
/// loopback, any other name through DNS
pub async fn resolve(host: &str, port: u16) -> Result<Vec<SocketAddr>, String> {
    if site_pattern::is_this_computer_name(&host.to_ascii_lowercase()) {
        return Ok(vec![SocketAddr::new(IpAddr::from([127, 0, 0, 1]), port)]);
    }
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
    // A port on this computer that is never reached, named or not
    let nandi = nandi_ports();
    let mut refused_port = None;
    let resolved: Vec<SocketAddr> = resolved
        .iter()
        .copied()
        .filter(|addr| {
            // Only a refused port is worth judging the address of
            let reason = net_guard::refused_local_port(addr.port(), &nandi)
                .filter(|_| is_host_address(addr.ip()));
            refused_port = refused_port.take().or(reason.clone());
            reason.is_none()
        })
        .collect();
    if let (true, Some(reason)) = (resolved.is_empty(), refused_port) {
        return Err(format!("{host}: {reason}"));
    }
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

    /// The rule for one port reaches that port on this computer and nothing
    /// else, and Nandi's own ports and Docker's are never reached
    #[tokio::test]
    async fn one_named_port_on_this_computer_is_all_that_is_reached() {
        let rule_3000 = || Named {
            exactly: false,
            ip: |ip: IpAddr| ip == IpAddr::from([127, 0, 0, 1]),
        };
        let addrs = reachable("127.0.0.1", 3000, rule_3000()).await.unwrap();
        assert_eq!(addrs, [SocketAddr::from(([127, 0, 0, 1], 3000))]);
        // `localhost` and the container's name for the host land on the
        // same host port
        for name in ["localhost", "host.docker.internal"] {
            let addrs = reachable(name, 3000, rule_3000()).await.unwrap();
            assert_eq!(addrs, [SocketAddr::from(([127, 0, 0, 1], 3000))], "{name}");
        }
        // Without a rule naming the address, none is reached
        for name in ["localhost", "host.docker.internal", "127.0.0.1", "::1"] {
            assert!(
                reachable(name, 3000, by_name(true)).await.is_err(),
                "{name}"
            );
        }

        // Even a rule that names the address and port can't reach these
        note_server_port(48123);
        let door = hold_port(48124);
        let everything = Named {
            exactly: true,
            ip: |_: IpAddr| true,
        };
        for port in [
            17463,
            11435,
            48123,
            48124,
            crate::services::egress::proxy_port(),
            2375,
            2376,
        ] {
            let error = reachable("127.0.0.1", port, everything).await.unwrap_err();
            assert!(
                error.contains("Nandi's own") || error.contains("Docker"),
                "{port}: {error}"
            );
        }
        assert!(reachable("127.0.0.1", 3001, everything).await.is_ok());
        // A held port is refused until its guard drops
        drop(door);
        assert!(reachable("127.0.0.1", 48124, everything).await.is_ok());
    }

    /// The same ports on Docker's bridge gateway (the proxy listens there
    /// too) and not on a public address
    #[tokio::test]
    async fn nandi_ports_are_refused_on_the_bridge_gateway_too() {
        let gateway: IpAddr = "172.17.0.1".parse().unwrap();
        super::super::GATEWAYS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(gateway);
        let everything = Named {
            exactly: true,
            ip: |_: IpAddr| true,
        };
        let proxy = crate::services::egress::proxy_port();
        let error = reachable("172.17.0.1", proxy, everything)
            .await
            .unwrap_err();
        assert!(error.contains("Nandi's own"), "{error}");
        let error = reachable("172.17.0.1", 2375, everything).await.unwrap_err();
        assert!(error.contains("Docker"), "{error}");
        // Another port there is not this module's business
        assert!(reachable("172.17.0.1", 3000, everything).await.is_ok());
        // A public address with Nandi's port number is just that
        assert!(reachable("93.184.216.34", proxy, everything).await.is_ok());
    }

    /// `::1`, `localhost` and `host.docker.internal` all land on the one
    /// port the rule `127.0.0.1:<port>` names
    #[tokio::test]
    async fn every_name_for_this_computer_lands_on_the_named_port() {
        let rule = Named {
            exactly: false,
            ip: |ip: IpAddr| ip == IpAddr::from([127, 0, 0, 1]),
        };
        for name in ["::1", "[::1]", "localhost", "host.docker.internal"] {
            let addrs = reachable(name, 3000, rule).await.unwrap();
            assert_eq!(addrs, [SocketAddr::from(([127, 0, 0, 1], 3000))], "{name}");
        }
    }
}
