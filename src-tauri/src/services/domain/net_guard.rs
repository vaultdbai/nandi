//! Which addresses are on the internet. Pure: the egress proxy
//! (`services/egress/address.rs`) and the host's own requests to servers a
//! person named (`services/connectors/remote.rs`) both ask here, so a name
//! or URL can't reach this computer, its network or a cloud metadata
//! endpoint.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// The host itself or a private network: loopback, unspecified, private
/// (RFC 1918), link-local (with cloud metadata, 169.254.169.254), CGNAT
/// (100.64.0.0/10), unique-local, multicast, reserved or broadcast. An IPv6
/// address carrying an IPv4 one (mapped, compatible, NAT64) is judged by it
pub fn is_internal(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_internal_v4(ip),
        IpAddr::V6(ip) => match embedded_v4(ip) {
            Some(v4) => is_internal_v4(v4),
            None => is_internal_v6(ip),
        },
    }
}

/// Loopback or unspecified: this computer itself
pub fn is_this_computer(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_this_computer_v4(ip),
        IpAddr::V6(ip) => match embedded_v4(ip) {
            Some(v4) => is_this_computer_v4(v4),
            None => ip.is_loopback() || ip.is_unspecified(),
        },
    }
}

/// The IPv4 address inside an IPv6 one: `::ffff:a.b.c.d`, `::a.b.c.d`
/// (which covers `::1` and `::`) and NAT64's `64:ff9b::a.b.c.d`
fn embedded_v4(ip: Ipv6Addr) -> Option<Ipv4Addr> {
    let s = ip.segments();
    if s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        let [.., a, b, c, d] = ip.octets();
        return Some(Ipv4Addr::new(a, b, c, d));
    }
    ip.to_ipv4()
}

fn is_this_computer_v4(ip: Ipv4Addr) -> bool {
    ip.is_loopback() || ip.is_unspecified() || ip.octets()[0] == 0
}

fn is_internal_v4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    let cgnat = a == 100 && (b & 0b1100_0000) == 64;
    is_this_computer_v4(ip)
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
        // 240.0.0.0/4, reserved
        || a >= 240
        || cgnat
}

fn is_internal_v6(ip: Ipv6Addr) -> bool {
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_unique_local()
        || ip.is_unicast_link_local()
        || ip.is_multicast()
}

/// The IP a URL's host names, when it's a literal (IPv6 comes in brackets)
pub fn host_ip(host: &str) -> Option<IpAddr> {
    host.trim_start_matches('[')
        .trim_end_matches(']')
        .parse()
        .ok()
}

/// A host name only this computer answers: `localhost`, `*.localhost`,
/// and `*.local` (multicast DNS on this network)
fn is_local_name(host: &str) -> bool {
    let name = host.trim_end_matches('.').to_ascii_lowercase();
    name == "localhost" || name.ends_with(".localhost") || name.ends_with(".local")
}

/// A URL host that is this computer: a local name, loopback or unspecified
pub fn names_this_computer(host: &str) -> bool {
    match host_ip(host) {
        Some(ip) => is_this_computer(ip),
        None => is_local_name(host),
    }
}

/// Why a URL host isn't a server on the internet, judged without DNS: a
/// local name, or an IP literal in an internal range
pub fn internal_host(host: &str) -> Option<String> {
    match host_ip(host) {
        Some(ip) if is_internal(ip) => Some(format!(
            "{host} is an internal address; Nandi reaches only servers on the internet"
        )),
        Some(_) => None,
        None => is_local_name(host).then(|| {
            format!("{host} is a server on this computer; Nandi reaches only servers on the internet")
        }),
    }
}

/// An `https://` URL whose host is on the internet as far as its text says.
/// Resolve the name and check [`internet_addresses`] before connecting
pub fn remote_url(url: &str) -> Result<reqwest::Url, String> {
    let parsed =
        reqwest::Url::parse(url.trim()).map_err(|_| format!("'{url}' isn't an address"))?;
    if parsed.scheme() != "https" {
        return Err(format!("{url} must be an https:// address"));
    }
    let host = match parsed.host_str() {
        Some(host) if !host.is_empty() => host.to_ascii_lowercase(),
        _ => return Err(format!("'{url}' names no server")),
    };
    match internal_host(&host) {
        Some(reason) => Err(reason),
        None => Ok(parsed),
    }
}

/// `host` resolved to `addrs`: every one must be on the internet, or a
/// rebound name could reach this computer or its network
pub fn internet_addresses(host: &str, addrs: &[IpAddr]) -> Result<(), String> {
    if addrs.is_empty() {
        return Err(format!("{host} has no address"));
    }
    match addrs.iter().find(|ip| is_internal(**ip)) {
        Some(ip) => Err(format!(
            "{host} points to {ip}, an internal address; Nandi reaches only servers on the internet"
        )),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        for ip in internal {
            assert!(is_internal(ip.parse().unwrap()), "{ip}");
        }
        for ip in public {
            assert!(!is_internal(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn this_computer_is_loopback_and_unspecified_only() {
        let this_computer = [
            "localhost",
            "a.localhost",
            "printer.local",
            "127.0.0.1",
            "[::1]",
            "0.0.0.0",
            "[::ffff:127.0.0.1]",
        ];
        for host in this_computer {
            assert!(names_this_computer(host), "{host}");
        }
        for host in ["10.0.0.5", "[fd00::1]", "example.com", "93.184.216.34"] {
            assert!(!names_this_computer(host), "{host}");
        }
    }

    #[test]
    fn only_https_urls_on_the_internet_pass() {
        let refused = [
            "http://mcp.example.com/mcp",
            "https://169.254.169.254/latest/meta-data",
            "https://10.0.0.5/mcp",
            "https://192.168.1.1/",
            "https://172.16.0.1/",
            "https://100.64.0.1/",
            "https://[::ffff:127.0.0.1]/",
            "https://[fd00::1]/",
            "https://[fe80::1]/",
            "https://localhost/mcp",
            "https://localhost./mcp",
            "https://127.1/",
            "https://2130706433/",
            "file:///etc/passwd",
            "not a url",
        ];
        for url in refused {
            assert!(remote_url(url).is_err(), "{url}");
        }
        assert_eq!(
            remote_url("https://mcp.linear.app/mcp").unwrap().as_str(),
            "https://mcp.linear.app/mcp"
        );
        assert!(remote_url("https://93.184.216.34/").is_ok());
    }

    #[test]
    fn a_name_is_refused_when_any_address_is_internal() {
        let public: IpAddr = "93.184.216.34".parse().unwrap();
        let metadata: IpAddr = "169.254.169.254".parse().unwrap();
        assert!(internet_addresses("mcp.example.com", &[public]).is_ok());
        let err = internet_addresses("mcp.example.com", &[public, metadata]).unwrap_err();
        assert!(err.contains("169.254.169.254"), "{err}");
        assert!(internet_addresses("mcp.example.com", &[]).is_err());
    }
}
