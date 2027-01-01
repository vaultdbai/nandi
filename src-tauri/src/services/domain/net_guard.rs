//! Which addresses Nandi may reach. Pure: the egress proxy
//! (`services/egress/address.rs`) and the host's own requests to servers a
//! person named (`services/connectors/remote.rs`) both ask here.
//!
//! Three kinds of internal address:
//!
//! | Kind                                                        | Reached by the host's remote requests      |
//! | ----------------------------------------------------------- | ------------------------------------------ |
//! | This computer: loopback, unspecified                        | never                                      |
//! | [`never_reachable`]: link-local (cloud metadata), multicast | never, whoever chose it                    |
//! | [`is_private`]: RFC 1918, CGNAT, IPv6 unique-local          | only a server the person chose ([`Reach`]) |
//!
//! An IPv6 address carrying an IPv4 one (mapped, compatible, NAT64) is
//! judged by the IPv4 address.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// How far a request may reach on the network
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    /// Public addresses only: anything a server's answer named
    Internet,
    /// Public addresses and private networks: a server the person chose,
    /// such as a company's MCP server on `10.x`
    PrivateNetwork,
}

/// Any internal address: this computer, a private network, or one never
/// reached. The egress proxy refuses these unless a rule names the IP, or
/// (a private network only) names the host exactly (`egress::address`)
pub fn is_internal(ip: IpAddr) -> bool {
    is_this_computer(ip) || never_reachable(ip) || is_private(ip)
}

/// Docker's API ports: an agent that reaches them controls the host's
/// containers
pub const DOCKER_API_PORTS: [u16; 2] = [2375, 2376];

/// Why `port`, on this computer, is never reached by an agent, whatever its
/// rules say; `None` for any other port. `nandi` is Nandi's own ports (its
/// server and its egress proxy), read at runtime by the caller.
pub fn refused_local_port(port: u16, nandi: &[u16]) -> Option<String> {
    if port == 0 {
        Some("0 isn't a port".to_string())
    } else if nandi.contains(&port) {
        Some(format!(
            "port {port} is Nandi's own: an agent that reached it could approve its own actions"
        ))
    } else if DOCKER_API_PORTS.contains(&port) {
        Some(format!(
            "port {port} is Docker's API: an agent that reached it could control this computer"
        ))
    } else {
        None
    }
}

/// Loopback or unspecified: this computer itself
pub fn is_this_computer(ip: IpAddr) -> bool {
    match classify(ip) {
        Ip::V4(ip) => ip.is_loopback() || ip.is_unspecified() || ip.octets()[0] == 0,
        Ip::V6(ip) => ip.is_loopback() || ip.is_unspecified(),
    }
}

/// Never reached, whoever chose it: link-local (with cloud metadata,
/// 169.254.169.254), unspecified, multicast, broadcast and reserved
pub fn never_reachable(ip: IpAddr) -> bool {
    match classify(ip) {
        Ip::V4(ip) => {
            ip.is_link_local()
                || ip.is_unspecified()
                || ip.octets()[0] == 0
                || ip.is_multicast()
                || ip.is_broadcast()
                // 240.0.0.0/4, reserved
                || ip.octets()[0] >= 240
                || ip == METADATA_IN_CGNAT
        }
        Ip::V6(ip) => {
            ip.is_unspecified()
                || ip.is_unicast_link_local()
                || ip.is_multicast()
                || ip == METADATA_IN_UNIQUE_LOCAL
        }
    }
}

/// Alibaba Cloud's metadata endpoint, inside CGNAT
const METADATA_IN_CGNAT: Ipv4Addr = Ipv4Addr::new(100, 100, 100, 200);
/// AWS's IPv6 metadata endpoint, inside unique-local `fd00::/8`
const METADATA_IN_UNIQUE_LOCAL: Ipv6Addr = Ipv6Addr::new(0xfd00, 0xec2, 0, 0, 0, 0, 0, 0x254);

/// A private network: RFC 1918, CGNAT (100.64.0.0/10), IPv6 unique-local
pub fn is_private(ip: IpAddr) -> bool {
    match classify(ip) {
        Ip::V4(ip) => {
            let [a, b, ..] = ip.octets();
            ip.is_private() || (a == 100 && (b & 0b1100_0000) == 64)
        }
        Ip::V6(ip) => ip.is_unique_local(),
    }
}

enum Ip {
    V4(Ipv4Addr),
    V6(Ipv6Addr),
}

/// The IPv4 address inside an IPv6 one when there is one: `::ffff:a.b.c.d`,
/// `::a.b.c.d` (which covers `::1` and `::`) and NAT64's `64:ff9b::a.b.c.d`
fn classify(ip: IpAddr) -> Ip {
    match ip {
        IpAddr::V4(ip) => Ip::V4(ip),
        IpAddr::V6(ip) => {
            if ip.segments()[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
                let [.., a, b, c, d] = ip.octets();
                return Ip::V4(Ipv4Addr::new(a, b, c, d));
            }
            match ip.to_ipv4() {
                Some(v4) => Ip::V4(v4),
                None => Ip::V6(ip),
            }
        }
    }
}

/// The IP a URL's host names, when it's a literal (IPv6 comes in brackets)
pub fn host_ip(host: &str) -> Option<IpAddr> {
    host.trim_start_matches('[')
        .trim_end_matches(']')
        .parse()
        .ok()
}

/// A host name only this computer answers: `localhost` and `*.localhost`.
/// A `*.local` name is an ordinary name (company Active Directory domains
/// use it): it is judged after it resolves, like any other
fn is_local_name(host: &str) -> bool {
    let name = host.trim_end_matches('.').to_ascii_lowercase();
    name == "localhost" || name.ends_with(".localhost")
}

/// The two names an agent's own-port URL may use: `127.0.0.1` and `localhost`
/// exactly. Narrower than [`names_this_computer`]
pub fn is_loopback_name(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost")
}

/// A URL host that is this computer: a local name, loopback or unspecified
pub fn names_this_computer(host: &str) -> bool {
    match host_ip(host) {
        Some(ip) => is_this_computer(ip),
        None => is_local_name(host),
    }
}

/// Why `what` (a host, or "a name points to an IP, which") at `ip` is
/// outside `reach`
fn refusal(what: &str, ip: IpAddr, reach: Reach) -> Option<String> {
    if is_this_computer(ip) {
        return Some(format!(
            "{what} is this computer; Nandi doesn't connect to servers on it"
        ));
    }
    if never_reachable(ip) {
        return Some(format!(
            "{what} is a cloud metadata or reserved address; Nandi never connects there"
        ));
    }
    if is_private(ip) && reach == Reach::Internet {
        return Some(format!(
            "{what} is a private network address; only the server you added may be on your network"
        ));
    }
    None
}

/// Why a URL host is outside `reach`, judged without DNS: a local name, or
/// an IP literal outside `reach`
pub fn host_refusal(host: &str, reach: Reach) -> Option<String> {
    match host_ip(host) {
        Some(ip) => refusal(host, ip, reach),
        None => is_local_name(host).then(|| {
            format!("{host} is a server on this computer; Nandi doesn't connect to servers on it")
        }),
    }
}

/// An `https://` URL whose host is within `reach` as far as its text says.
/// Resolve the name and check [`resolved_addresses`] before connecting
pub fn remote_url(url: &str, reach: Reach) -> Result<reqwest::Url, String> {
    let parsed =
        reqwest::Url::parse(url.trim()).map_err(|_| format!("'{url}' isn't an address"))?;
    if parsed.scheme() != "https" {
        return Err(format!("{url} must be an https:// address"));
    }
    let host = match parsed.host_str() {
        Some(host) if !host.is_empty() => host.to_ascii_lowercase(),
        _ => return Err(format!("'{url}' names no server")),
    };
    match host_refusal(&host, reach) {
        Some(reason) => Err(reason),
        None => Ok(parsed),
    }
}

/// `host` resolved to `addrs`: every one must be within `reach`, or a
/// rebound name could reach this computer, its network or cloud metadata
pub fn resolved_addresses(host: &str, addrs: &[IpAddr], reach: Reach) -> Result<(), String> {
    if addrs.is_empty() {
        return Err(format!("{host} has no address"));
    }
    match addrs
        .iter()
        .find_map(|ip| refusal(&format!("{host} points to {ip}, which"), *ip, reach))
    {
        Some(reason) => Err(reason),
        None => Ok(()),
    }
}

/// How far a URL a server's answer named may reach: a private network only
/// on the chosen server's own host, the internet anywhere else
pub fn answer_reach(server: &reqwest::Url, url: &str) -> Reach {
    let host = |u: &reqwest::Url| u.host_str().map(str::to_ascii_lowercase);
    let same_host = reqwest::Url::parse(url.trim())
        .ok()
        .and_then(|u| host(&u))
        .is_some_and(|h| Some(h) == host(server));
    if same_host {
        Reach::PrivateNetwork
    } else {
        Reach::Internet
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_name_is_only_the_two_exact_names() {
        assert!(is_loopback_name("127.0.0.1"));
        assert!(is_loopback_name("localhost"));
        for other in [
            "LOCALHOST",
            "::1",
            "[::1]",
            "127.0.0.2",
            "a.localhost",
            "0.0.0.0",
            "",
        ] {
            assert!(!is_loopback_name(other), "{other}");
        }
    }

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn internal_addresses_are_the_host_and_its_networks() {
        let internal = [
            "127.0.0.1",
            "10.0.0.5",
            "172.16.0.1",
            "172.16.4.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "100.127.255.254",
            "0.0.0.0",
            "224.0.0.1",
            "255.255.255.255",
            "240.0.0.1",
            "::",
            "::1",
            "fd00::1",
            "fc00::1",
            "fe80::1",
            "ff02::1",
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
            "::ffff:10.0.0.5",
            "::127.0.0.1",
            "64:ff9b::a9fe:a9fe",
        ];
        let public = [
            "93.184.216.34",
            "100.128.0.1",
            "172.32.0.1",
            "2606:4700::1111",
            "::ffff:93.184.216.34",
        ];
        for text in internal {
            assert!(is_internal(ip(text)), "{text}");
        }
        for text in public {
            assert!(!is_internal(ip(text)), "{text}");
        }
    }

    #[test]
    fn each_internal_address_has_its_kind() {
        let never = [
            "169.254.169.254",
            "::ffff:169.254.169.254",
            "64:ff9b::a9fe:a9fe",
            "fe80::1",
            "224.0.0.1",
            "ff02::1",
            "255.255.255.255",
            "240.0.0.1",
        ];
        let private = [
            "10.0.0.5",
            "172.16.0.1",
            "192.168.1.1",
            "100.64.0.1",
            "fd00::1",
            "::ffff:10.0.0.5",
        ];
        for text in never {
            assert!(never_reachable(ip(text)), "{text}");
            assert!(!is_private(ip(text)), "{text}");
        }
        for text in private {
            assert!(is_private(ip(text)), "{text}");
            assert!(
                !never_reachable(ip(text)) && !is_this_computer(ip(text)),
                "{text}"
            );
        }
        for text in ["127.0.0.1", "::1", "::ffff:127.0.0.1"] {
            assert!(
                is_this_computer(ip(text)) && !is_private(ip(text)),
                "{text}"
            );
        }
        // Metadata endpoints inside private ranges: never reached, even
        // where the private network may be
        for text in ["100.100.100.200", "fd00:ec2::254", "::ffff:100.100.100.200"] {
            assert!(never_reachable(ip(text)), "{text}");
            let host = url_host(text);
            let err = remote_url(&format!("https://{host}/"), Reach::PrivateNetwork).unwrap_err();
            assert!(err.contains("cloud metadata"), "{text}: {err}");
        }
        assert!(!never_reachable(ip("100.100.100.201")));
        assert!(!never_reachable(ip("fd00:ec2::253")));
    }

    /// `ip` as a URL writes it: IPv6 in brackets
    fn url_host(text: &str) -> String {
        match ip(text) {
            IpAddr::V4(_) => text.to_string(),
            IpAddr::V6(_) => format!("[{text}]"),
        }
    }

    #[test]
    fn this_computer_is_loopback_and_unspecified_only() {
        let this_computer = [
            "localhost",
            "a.localhost",
            "127.0.0.1",
            "[::1]",
            "0.0.0.0",
            "[::ffff:127.0.0.1]",
        ];
        for host in this_computer {
            assert!(names_this_computer(host), "{host}");
        }
        for host in [
            "10.0.0.5",
            "[fd00::1]",
            "example.com",
            "93.184.216.34",
            "mcp.corp.local",
        ] {
            assert!(!names_this_computer(host), "{host}");
        }
    }

    #[test]
    fn a_company_local_server_can_be_saved_but_localhost_needs_this_computer() {
        use crate::services::domain::mcp_server::plan_url;
        assert_eq!(plan_url("https://mcp.corp.local/mcp"), Ok(None));
        for url in ["https://localhost/mcp", "https://foo.localhost/mcp"] {
            assert!(plan_url(url).unwrap().is_some(), "{url}");
        }
    }

    #[test]
    fn a_chosen_server_may_be_on_a_private_network_never_on_metadata() {
        let never = [
            "http://mcp.example.com/mcp",
            "http://10.0.0.5/mcp",
            "https://169.254.169.254/latest/meta-data",
            "https://[fe80::1]/",
            "https://[::ffff:169.254.169.254]/",
            "https://[::ffff:127.0.0.1]/",
            "https://localhost/mcp",
            "https://localhost./mcp",
            "https://127.1/",
            "https://2130706433/",
            "https://224.0.0.1/",
            "file:///etc/passwd",
            "not a url",
        ];
        for url in never {
            assert!(remote_url(url, Reach::PrivateNetwork).is_err(), "{url}");
            assert!(remote_url(url, Reach::Internet).is_err(), "{url}");
        }
        for reach in [Reach::Internet, Reach::PrivateNetwork] {
            assert!(remote_url("https://mcp.corp.local/mcp", reach).is_ok());
        }
        assert!(remote_url("https://foo.localhost/mcp", Reach::PrivateNetwork).is_err());
        let private = [
            "https://10.0.0.5/mcp",
            "https://192.168.1.1/",
            "https://172.16.0.1/",
            "https://100.64.0.1/",
            "https://[fd00::1]/",
        ];
        for url in private {
            assert!(remote_url(url, Reach::PrivateNetwork).is_ok(), "{url}");
            let err = remote_url(url, Reach::Internet).unwrap_err();
            assert!(err.contains("private network"), "{url}: {err}");
        }
        for reach in [Reach::Internet, Reach::PrivateNetwork] {
            let url = remote_url("https://mcp.linear.app/mcp", reach).unwrap();
            assert_eq!(url.as_str(), "https://mcp.linear.app/mcp");
            assert!(remote_url("https://93.184.216.34/", reach).is_ok());
        }
    }

    #[test]
    fn a_name_is_refused_when_any_address_is_outside_its_reach() {
        let public = ip("93.184.216.34");
        let private = ip("10.0.0.5");
        let metadata = ip("169.254.169.254");
        let chosen = Reach::PrivateNetwork;
        assert!(resolved_addresses("mcp.corp", &[public], Reach::Internet).is_ok());
        assert!(resolved_addresses("mcp.corp", &[private], chosen).is_ok());
        let err = resolved_addresses("mcp.corp", &[private], Reach::Internet).unwrap_err();
        assert!(err.contains("private network"), "{err}");
        let err = resolved_addresses("mcp.corp", &[private, metadata], chosen).unwrap_err();
        assert!(err.contains("169.254.169.254"), "{err}");
        assert!(resolved_addresses("mcp.corp", &[ip("127.0.0.1")], chosen).is_err());
        assert!(resolved_addresses("mcp.corp", &[], chosen).is_err());
    }

    #[test]
    fn an_answer_may_reach_the_private_network_only_on_the_servers_host() {
        let server = reqwest::Url::parse("https://mcp.corp/mcp").unwrap();
        assert_eq!(
            answer_reach(&server, "https://MCP.corp/.well-known/x"),
            Reach::PrivateNetwork
        );
        assert_eq!(
            answer_reach(&server, "https://auth.corp/token"),
            Reach::Internet
        );
        assert_eq!(answer_reach(&server, "not a url"), Reach::Internet);
    }
}
