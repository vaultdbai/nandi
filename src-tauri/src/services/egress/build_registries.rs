//! The company's pip and npm registries for image builds and tool installs.
//!
//! A build or an install is not an agent: it has no `network.allow`. So its
//! proxy identity (`build:<purpose>:<id>`) gets the registries' virtual
//! hosts here, in code ([`capabilities`]), and nothing else. The identity's
//! token is temporary ([`crate::runtime::TemporaryToken`]): it is revoked
//! when the build or install ends, so a token left in a log or a cache is
//! already dead.
//!
//! What goes where:
//!
//! | Carries                         | Where                                    | Why it is safe                                                                                         |
//! | ------------------------------- | ---------------------------------------- | ------------------------------------------------------------------------------------------------------ |
//! | the temporary proxy token       | the `HTTP_PROXY` build argument          | Docker's predefined proxy arguments (`HTTP_PROXY`, `HTTPS_PROXY`, `NO_PROXY`, ...) are left out of the image's history and metadata unless the Dockerfile redeclares them with `ARG`; Nandi's Dockerfiles never do. And the token is dead after the build |
//! | the virtual host, no credential | `PIP_INDEX_URL`, `PIP_TRUSTED_HOST` args | Names `pip.nandi.internal`, never the real registry or its entry                                       |
//!
//! The registry's own token (the Lock box entry) never comes here: the
//! proxy adds it on the host ([`super::registry_proxy`]).
//!
//! The build runs on the agents' network (`networkmode`), where the only
//! way out is the relay and the proxy. Anything else the build fetches
//! (apt, a base image's own downloads) is refused there, so a Dockerfile
//! step that needs the open internet fails soft or loudly, and a registry
//! build never reaches around the proxy.

use std::collections::HashMap;

use super::capabilities::{Capabilities, HostRule, NetworkCapabilities};
use super::registry_proxy::{NPM_HOST, PIP_HOST};
use super::relay::{self, RELAY_HOST, RELAY_PORT};
use crate::runtime::TemporaryToken;
use crate::services::domain::settings::PackageRegistries;

/// Proxy identities of builds and installs start with this. Agent IDs have
/// no `:`, so no agent can take one.
const IDENTITY_PREFIX: &str = "build:";

/// What a build or install proxy identity may reach: the registries'
/// virtual hosts, and nothing else
pub(super) fn capabilities(identity: &str) -> Option<Capabilities> {
    identity.starts_with(IDENTITY_PREFIX).then(|| Capabilities {
        aws: None,
        network: NetworkCapabilities {
            allow: [PIP_HOST, NPM_HOST]
                .into_iter()
                .map(|host| HostRule {
                    host: host.to_string(),
                    methods: Vec::new(),
                })
                .collect(),
        },
    })
}

/// The registries for one build or install: the temporary token, and how
/// to say it to Docker. Dropping it revokes the token.
pub struct BuildRegistries {
    token: TemporaryToken,
    registries: PackageRegistries,
}

/// A session for `purpose` (`layer`, `tools`), when a pip or npm registry
/// is set and this process's proxy runs; `None` means build as before
pub fn start(purpose: &str) -> Option<BuildRegistries> {
    let server = super::SERVER.get()?;
    let registries = (server.context.registries)();
    if registries.pip.is_none() && registries.npm.is_none() {
        return None;
    }
    let identity = format!(
        "{IDENTITY_PREFIX}{purpose}:{}",
        uuid::Uuid::new_v4().simple()
    );
    Some(BuildRegistries {
        token: server.context.tokens.issue_temporary(&identity),
        registries,
    })
}

impl BuildRegistries {
    /// The Docker network to build or install on: the agents', whose only
    /// way out is the proxy
    pub fn network(&self) -> String {
        relay::agent_network()
    }

    /// The registries that are set, for messages
    pub fn registries(&self) -> &PackageRegistries {
        &self.registries
    }

    /// `HTTP_PROXY`: the one place the temporary token goes
    fn proxy_url(&self) -> String {
        format!(
            "http://nandi:{}@{RELAY_HOST}:{RELAY_PORT}",
            self.token.token()
        )
    }

    /// The proxy as a host process reaches it (loopback, `port`): for the
    /// registry test, which fetches like a container but without Docker
    pub(super) fn proxy_address(&self, port: u16) -> String {
        format!("http://nandi:{}@127.0.0.1:{port}", self.token.token())
    }

    /// Build arguments for a Docker build ([`build_args`])
    pub fn build_args(&self) -> HashMap<String, String> {
        build_args(&self.proxy_url(), &self.registries)
    }

    /// Environment for a `docker` process that runs an install, passed by
    /// name so the token is never on a command line: the proxy with its
    /// token, and the npm registry's virtual host
    pub fn install_env(&self) -> Vec<(String, String)> {
        let mut env = vec![
            ("HTTP_PROXY".to_string(), self.proxy_url()),
            ("NO_PROXY".to_string(), no_proxy()),
        ];
        env.extend(
            super::registry_proxy::registry_env(&self.registries)
                .into_iter()
                .filter_map(|pair| {
                    pair.split_once('=')
                        .map(|(name, value)| (name.to_string(), value.to_string()))
                }),
        );
        env
    }
}

fn no_proxy() -> String {
    format!("{RELAY_HOST},localhost,127.0.0.1")
}

/// Build arguments when registries are set. Only `HTTP_PROXY` carries the
/// token; the pip variables name the virtual host and hold no credential.
/// `NO_PROXY` never lists the virtual hosts. No `HTTPS_PROXY`: the build
/// has nothing it may reach over https.
pub(crate) fn build_args(
    proxy_url: &str,
    registries: &PackageRegistries,
) -> HashMap<String, String> {
    let mut args = HashMap::from([
        ("HTTP_PROXY".to_string(), proxy_url.to_string()),
        ("NO_PROXY".to_string(), no_proxy()),
    ]);
    // npm's own variable (NPM_CONFIG_REGISTRY) is for installs; a layer build
    // only runs pip
    for pair in super::registry_proxy::registry_env(registries) {
        if let Some((name, value)) = pair.split_once('=') {
            if name.starts_with("PIP_") {
                args.insert(name.to_string(), value.to_string());
            }
        }
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::ProxyTokens;
    use crate::services::domain::settings::RegistryUpstream;

    const SECRET: &str = "TOKEN-DO-NOT-LEAK-0123456789";

    fn registries() -> PackageRegistries {
        let upstream = |url: &str| RegistryUpstream {
            url: url.to_string(),
            entry: "company-artifactory".to_string(),
        };
        PackageRegistries {
            docker: None,
            pip: Some(upstream("https://art.example.com/api/pypi/pypi/simple")),
            npm: Some(upstream("https://art.example.com/api/npm/npm/")),
        }
    }

    #[test]
    fn the_build_token_is_revoked_after_the_build() {
        let tokens = ProxyTokens::default();
        let guard = tokens.issue_temporary("build:layer:one");
        let token = guard.token().to_string();
        assert_eq!(
            tokens.agent_for(&token).as_deref(),
            Some("build:layer:one"),
            "valid during the build"
        );
        drop(guard);
        assert_eq!(tokens.agent_for(&token), None, "rejected after the build");
    }

    #[test]
    fn dropping_one_build_token_keeps_another_build_s() {
        let tokens = ProxyTokens::default();
        let (first, second) = (
            tokens.issue_temporary("build:layer:a"),
            tokens.issue_temporary("build:tools:b"),
        );
        let kept = second.token().to_string();
        drop(first);
        assert!(tokens.agent_for(&kept).is_some());
    }

    #[test]
    fn build_args_hold_no_registry_secret() {
        let proxy = format!("http://nandi:{SECRET}@{RELAY_HOST}:{RELAY_PORT}");
        let args = build_args(&proxy, &registries());
        for (name, value) in &args {
            if name == "HTTP_PROXY" {
                assert!(value.contains(SECRET));
            } else {
                assert!(!value.contains(SECRET), "{name} carries the token");
            }
            // Neither the real registry nor its Lock box entry
            assert!(!value.contains("art.example.com"), "{name}: {value}");
            assert!(!value.contains("company-artifactory"), "{name}: {value}");
        }
        assert_eq!(
            args["PIP_INDEX_URL"], "http://pip.nandi.internal/simple/",
            "no credentials in the index URL"
        );
        assert_eq!(args["PIP_TRUSTED_HOST"], PIP_HOST);
        assert!(!args["NO_PROXY"].contains("nandi.internal"));
        assert!(!args.contains_key("HTTPS_PROXY"));
    }

    #[test]
    fn a_build_identity_reaches_only_the_registries() {
        let caps = capabilities("build:layer:x").unwrap();
        let hosts: Vec<&str> = caps.network.allow.iter().map(|r| r.host.as_str()).collect();
        assert_eq!(hosts, [PIP_HOST, NPM_HOST]);
        assert!(capabilities("some-agent").is_none());
    }
}
