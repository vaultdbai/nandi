//! The host's own requests to a server a person named: an HTTP MCP server
//! and every address its OAuth sign-in points to. Nandi sends tokens and
//! secret headers with these, from the host, so a URL must never reach this
//! computer or a cloud metadata endpoint, and reaches a private network
//! only where the person chose it (`domain::net_guard`, [`Reach`]):
//!
//! - `https://` only, and no IP literal outside its reach
//! - the name is resolved here and every address must be within its reach
//! - the client is pinned to the addresses checked, so the name isn't
//!   resolved again (DNS rebinding), and follows no redirects
//!
//! The sign-in's loopback redirect listener (`mcp_oauth::free_port`) is
//! Nandi's own receiver, not a remote server: it doesn't come here.

use std::net::{IpAddr, SocketAddr};

use crate::services::domain::net_guard::{self, Reach};

/// Which servers the host may reach. Only [`RemoteGuard::CHECKED`] exists
/// outside tests
#[derive(Debug, Clone, Copy)]
pub struct RemoteGuard {
    #[cfg(test)]
    loopback_http: bool,
}

impl RemoteGuard {
    /// Every URL checked: `https://`, within its reach, every resolved
    /// address too
    pub const CHECKED: Self = Self {
        #[cfg(test)]
        loopback_http: false,
    };

    /// Tests' servers listen on `http://127.0.0.1`: this guard lets those
    /// through, and checks everything else as [`RemoteGuard::CHECKED`]
    #[cfg(test)]
    pub const TEST_LOOPBACK: Self = Self {
        loopback_http: true,
    };

    /// `url` checked within `reach`, with the addresses its host resolved to
    pub async fn check(
        &self,
        url: &str,
        reach: Reach,
    ) -> Result<(reqwest::Url, Vec<SocketAddr>), String> {
        if let Some(found) = self.test_server(url) {
            return Ok(found);
        }
        let url = net_guard::remote_url(url, reach)?;
        let host = url.host_str().unwrap_or_default().to_string();
        let port = url.port_or_known_default().unwrap_or(443);
        let addrs = resolved(&host, port, reach).await?;
        Ok((url, addrs))
    }

    /// A client for `url` once it's checked: pinned to the checked
    /// addresses and following no redirects. Callers add timeouts
    pub async fn builder(&self, url: &str, reach: Reach) -> Result<reqwest::ClientBuilder, String> {
        let (url, addrs) = self.check(url, reach).await?;
        let builder = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none());
        Ok(match url.host_str() {
            Some(host) if net_guard::host_ip(host).is_none() => {
                builder.resolve_to_addrs(host, &addrs)
            }
            _ => builder,
        })
    }

    #[cfg(test)]
    fn test_server(&self, url: &str) -> Option<(reqwest::Url, Vec<SocketAddr>)> {
        if self.loopback_http {
            test_loopback(url)
        } else {
            None
        }
    }

    /// Outside tests no server skips the checks
    #[cfg(not(test))]
    fn test_server(&self, _url: &str) -> Option<(reqwest::Url, Vec<SocketAddr>)> {
        None
    }
}

/// `host:port` resolved, every address within `reach`
async fn resolved(host: &str, port: u16, reach: Reach) -> Result<Vec<SocketAddr>, String> {
    let addrs: Vec<SocketAddr> = match net_guard::host_ip(host) {
        Some(ip) => vec![SocketAddr::new(ip, port)],
        None => tokio::net::lookup_host((host, port))
            .await
            .map_err(|e| format!("Couldn't find {host}: {e}"))?
            .collect(),
    };
    let ips: Vec<IpAddr> = addrs.iter().map(SocketAddr::ip).collect();
    net_guard::resolved_addresses(host, &ips, reach)?;
    Ok(addrs)
}

/// An `http://` URL on a loopback IP literal, as tests' servers are
#[cfg(test)]
fn test_loopback(url: &str) -> Option<(reqwest::Url, Vec<SocketAddr>)> {
    let parsed = reqwest::Url::parse(url).ok()?;
    let ip = net_guard::host_ip(parsed.host_str()?)?;
    if parsed.scheme() != "http" || !ip.is_loopback() {
        return None;
    }
    let port = parsed.port_or_known_default()?;
    Some((parsed, vec![SocketAddr::new(ip, port)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GUARD: RemoteGuard = RemoteGuard::CHECKED;

    #[tokio::test]
    async fn never_this_computer_cloud_metadata_or_plain_http() {
        let refused = [
            "http://mcp.example.com/mcp",
            "http://10.0.0.5/mcp",
            "https://169.254.169.254/latest/meta-data",
            "https://[fe80::1]/mcp",
            "https://[::ffff:127.0.0.1]/mcp",
            "https://localhost/mcp",
        ];
        for url in refused {
            for reach in [Reach::Internet, Reach::PrivateNetwork] {
                assert!(GUARD.check(url, reach).await.is_err(), "{url}");
            }
        }
        for reach in [Reach::Internet, Reach::PrivateNetwork] {
            let (url, addrs) = GUARD
                .check("https://93.184.216.34/mcp", reach)
                .await
                .unwrap();
            assert_eq!(url.as_str(), "https://93.184.216.34/mcp");
            assert_eq!(addrs, [SocketAddr::from(([93, 184, 216, 34], 443))]);
        }
    }

    #[tokio::test]
    async fn a_private_network_only_where_the_person_chose_it() {
        for url in [
            "https://10.0.0.5/mcp",
            "https://192.168.1.1/mcp",
            "https://172.16.0.1/mcp",
            "https://100.64.0.1/mcp",
            "https://[fd00::1]/mcp",
        ] {
            assert!(
                GUARD.check(url, Reach::PrivateNetwork).await.is_ok(),
                "{url}"
            );
            let err = GUARD.check(url, Reach::Internet).await.unwrap_err();
            assert!(err.contains("private network"), "{url}: {err}");
        }
    }

    #[tokio::test]
    async fn an_answer_on_the_servers_own_private_host_passes() {
        let server = reqwest::Url::parse("https://10.0.0.5/mcp").unwrap();
        let same = "https://10.0.0.5/.well-known/oauth-protected-resource";
        let other = "https://10.0.0.6/.well-known/oauth-protected-resource";
        let reach = net_guard::answer_reach(&server, same);
        assert!(GUARD.check(same, reach).await.is_ok());
        let reach = net_guard::answer_reach(&server, other);
        let err = GUARD.check(other, reach).await.unwrap_err();
        assert!(err.contains("private network"), "{err}");
    }

    #[tokio::test]
    async fn a_name_that_resolves_to_loopback_is_refused() {
        // Through the resolver, as a rebound name would be
        let err = resolved("localhost", 443, Reach::PrivateNetwork)
            .await
            .unwrap_err();
        assert!(err.contains("this computer"), "{err}");
    }

    #[tokio::test]
    async fn the_test_guard_lets_only_loopback_http_through() {
        let guard = RemoteGuard::TEST_LOOPBACK;
        let chosen = Reach::PrivateNetwork;
        assert!(guard
            .check("http://127.0.0.1:8080/mcp", chosen)
            .await
            .is_ok());
        assert!(guard
            .check("http://169.254.169.254/", chosen)
            .await
            .is_err());
        assert!(guard.check("http://10.0.0.5/", chosen).await.is_err());
        assert!(guard
            .check("http://mcp.example.com/", chosen)
            .await
            .is_err());
        assert!(GUARD
            .check("http://127.0.0.1:8080/mcp", chosen)
            .await
            .is_err());
    }
}
