//! The host's own requests to a server a person named: an HTTP MCP server
//! and every address its OAuth sign-in points to. Nandi sends tokens and
//! secret headers with these, from the host, so a URL must never reach this
//! computer, its network or a cloud metadata endpoint:
//!
//! - `https://` only, and no internal IP literal (`domain::net_guard`)
//! - the name is resolved here and every address must be on the internet
//! - the client is pinned to the addresses checked, so the name isn't
//!   resolved again (DNS rebinding), and follows no redirects
//!
//! The sign-in's loopback redirect listener (`mcp_oauth::free_port`) is
//! Nandi's own receiver, not a remote server: it doesn't come here.

use std::net::{IpAddr, SocketAddr};

use crate::services::domain::net_guard;

/// Which servers the host may reach. Only [`RemoteGuard::INTERNET`] exists
/// outside tests
#[derive(Debug, Clone, Copy)]
pub struct RemoteGuard {
    #[cfg(test)]
    loopback_http: bool,
}

impl RemoteGuard {
    /// `https://` servers on the internet
    pub const INTERNET: Self = Self {
        #[cfg(test)]
        loopback_http: false,
    };

    /// Tests' servers listen on `http://127.0.0.1`: this guard lets those
    /// through, and checks everything else as [`RemoteGuard::INTERNET`]
    #[cfg(test)]
    pub const TEST_LOOPBACK: Self = Self {
        loopback_http: true,
    };

    /// `url` checked, with the addresses its host resolved to
    pub async fn check(&self, url: &str) -> Result<(reqwest::Url, Vec<SocketAddr>), String> {
        if let Some(found) = self.test_server(url) {
            return Ok(found);
        }
        let url = net_guard::remote_url(url)?;
        let host = url.host_str().unwrap_or_default().to_string();
        let port = url.port_or_known_default().unwrap_or(443);
        let addrs = resolved(&host, port).await?;
        Ok((url, addrs))
    }

    /// A client for `url` once it's checked: pinned to the checked
    /// addresses and following no redirects. Callers add timeouts
    pub async fn builder(&self, url: &str) -> Result<reqwest::ClientBuilder, String> {
        let (url, addrs) = self.check(url).await?;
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

/// `host:port` resolved, every address on the internet
async fn resolved(host: &str, port: u16) -> Result<Vec<SocketAddr>, String> {
    let addrs: Vec<SocketAddr> = match net_guard::host_ip(host) {
        Some(ip) => vec![SocketAddr::new(ip, port)],
        None => tokio::net::lookup_host((host, port))
            .await
            .map_err(|e| format!("Couldn't find {host}: {e}"))?
            .collect(),
    };
    let ips: Vec<IpAddr> = addrs.iter().map(SocketAddr::ip).collect();
    net_guard::internet_addresses(host, &ips)?;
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

    #[tokio::test]
    async fn only_https_servers_on_the_internet_are_reached() {
        let refused = [
            "http://mcp.example.com/mcp",
            "https://169.254.169.254/latest/meta-data",
            "https://10.0.0.5/mcp",
            "https://192.168.1.1/mcp",
            "https://172.16.0.1/mcp",
            "https://100.64.0.1/mcp",
            "https://[::ffff:127.0.0.1]/mcp",
            "https://[fd00::1]/mcp",
            "https://[fe80::1]/mcp",
            "https://localhost/mcp",
        ];
        for url in refused {
            assert!(RemoteGuard::INTERNET.check(url).await.is_err(), "{url}");
        }
        let (url, addrs) = RemoteGuard::INTERNET
            .check("https://93.184.216.34/mcp")
            .await
            .unwrap();
        assert_eq!(url.as_str(), "https://93.184.216.34/mcp");
        assert_eq!(addrs, [SocketAddr::from(([93, 184, 216, 34], 443))]);
    }

    #[tokio::test]
    async fn a_name_that_resolves_to_loopback_is_refused() {
        // Through the resolver, as a rebound name would be
        let err = resolved("localhost", 443).await.unwrap_err();
        assert!(err.contains("internal address"), "{err}");
    }

    #[tokio::test]
    async fn the_test_guard_lets_only_loopback_http_through() {
        let guard = RemoteGuard::TEST_LOOPBACK;
        assert!(guard.check("http://127.0.0.1:8080/mcp").await.is_ok());
        assert!(guard.check("http://169.254.169.254/").await.is_err());
        assert!(guard.check("http://10.0.0.5/").await.is_err());
        assert!(guard.check("http://mcp.example.com/").await.is_err());
        assert!(RemoteGuard::INTERNET
            .check("http://127.0.0.1:8080/mcp")
            .await
            .is_err());
    }
}
