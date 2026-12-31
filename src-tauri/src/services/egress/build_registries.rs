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

/// Why every route but the registries refuses a build identity
pub(super) const REFUSED: &str = "a build's proxy token reaches the package registries only";

/// Whether a proxy identity is a build or install ([`start`])
pub(super) fn is_build_identity(identity: &str) -> bool {
    identity.starts_with(IDENTITY_PREFIX)
}

/// What a build or install proxy identity may reach: the registries'
/// virtual hosts, and nothing else
pub(super) fn capabilities(identity: &str) -> Option<Capabilities> {
    is_build_identity(identity).then(|| Capabilities {
        aws: None,
        network: NetworkCapabilities {
            allow: [PIP_HOST, NPM_HOST]
                .into_iter()
                .map(|host| HostRule {
                    host: host.to_string(),
                    methods: Vec::new(),
                })
                .collect(),
            ..Default::default()
        },
    })
}

/// The registries for one build or install: the temporary token, and how
/// to say it to Docker. Dropping it revokes the token.
pub struct BuildRegistries {
    token: TemporaryToken,
    registries: PackageRegistries,
}

/// What to say when a registry is set but the proxy that serves it is not
/// running: a build then would reach the public registries instead
const PROXY_DOWN: &str =
    "Nandi's proxy isn't running, and a pip or npm registry is set in Settings. Restart Nandi (the proxy starts with it) before building, so nothing is fetched from the public registries.";

/// The registry a build or install step fetches from. A step that needs
/// pip never waits on npm and the other way round, so a half-set pair of
/// registries leaves the other step as it was before 2.1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Needs {
    Pip,
    Npm,
    /// The registry test: either one
    Either,
}

impl Needs {
    /// What a session `purpose` fetches: the layer build runs pip, the
    /// tool install runs npm
    fn of(purpose: &str) -> Self {
        match purpose {
            "layer" => Self::Pip,
            "tools" => Self::Npm,
            _ => Self::Either,
        }
    }

    fn met_by(self, registries: &PackageRegistries) -> bool {
        match self {
            Self::Pip => registries.pip.is_some(),
            Self::Npm => registries.npm.is_some(),
            Self::Either => registries.pip.is_some() || registries.npm.is_some(),
        }
    }
}

/// Whether a build uses the registries: `Ok(false)` when the registry the
/// step `needs` is not set, `Err` (fail closed) when it is set and the
/// proxy isn't running
fn plan(registries: &PackageRegistries, needs: Needs, proxy_running: bool) -> Result<bool, String> {
    if !needs.met_by(registries) {
        return Ok(false);
    }
    if proxy_running {
        Ok(true)
    } else {
        Err(PROXY_DOWN.to_string())
    }
}

/// A session for `purpose` (`layer`, `tools`): `Ok(None)` when the pip or
/// npm registry that step needs isn't set (build as before), an error when
/// it is set and the proxy isn't running
pub fn start(purpose: &str) -> Result<Option<BuildRegistries>, String> {
    let Some(read) = super::REGISTRIES.get() else {
        return Ok(None);
    };
    let registries = read();
    let server = super::SERVER.get();
    if !plan(&registries, Needs::of(purpose), server.is_some())? {
        return Ok(None);
    }
    let Some(server) = server else {
        return Err(PROXY_DOWN.to_string());
    };
    let identity = format!(
        "{IDENTITY_PREFIX}{purpose}:{}",
        uuid::Uuid::new_v4().simple()
    );
    Ok(Some(BuildRegistries {
        token: server.context.tokens.issue_temporary(&identity),
        registries,
    }))
}

impl BuildRegistries {
    /// The Docker network to build or install on: the agents', whose only
    /// way out is the proxy
    pub fn network(&self) -> String {
        relay::agent_network()
    }

    /// `text` with this session's temporary token hidden: for build and
    /// install output, which is shown and kept
    pub fn mask(&self, text: &str) -> String {
        mask_token(text, self.token.token())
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
    pub(crate) fn proxy_address(&self, port: u16) -> String {
        format!("http://nandi:{}@127.0.0.1:{port}", self.token.token())
    }

    /// Environment for an `npm` that runs on the host through the proxy (the
    /// Claude Agent SDK's install), the token in it and never on a command
    /// line. `port` is the proxy's loopback port.
    pub fn host_npm_env(&self, port: u16) -> Vec<(String, String)> {
        host_npm_env(&self.proxy_address(port))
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

/// The registry and the proxy for a host `npm`, overriding what the host's
/// own config says: the https proxy and the no-proxy list are set too, so
/// nothing in `~/.npmrc` or the environment routes around the proxy
fn host_npm_env(proxy_address: &str) -> Vec<(String, String)> {
    vec![
        (
            "npm_config_registry".to_string(),
            format!("http://{NPM_HOST}/"),
        ),
        ("npm_config_proxy".to_string(), proxy_address.to_string()),
        (
            "npm_config_https_proxy".to_string(),
            proxy_address.to_string(),
        ),
        // Names no real host, so the host's own list can't skip the proxy
        (
            "npm_config_noproxy".to_string(),
            "nandi.invalid".to_string(),
        ),
    ]
}

/// `text` with `token` replaced
pub(crate) fn mask_token(text: &str, token: &str) -> String {
    if token.is_empty() {
        return text.to_string();
    }
    text.replace(token, "[redacted]")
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
            ..Default::default()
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
    fn plan_truth_table() {
        let both = registries();
        let pip_only = PackageRegistries {
            npm: None,
            ..registries()
        };
        let npm_only = PackageRegistries {
            pip: None,
            ..registries()
        };
        let none = PackageRegistries::default();
        for running in [true, false] {
            let set = |on: bool| {
                if !on {
                    Ok(false)
                } else if running {
                    Ok(true)
                } else {
                    Err(())
                }
            };
            let got = |r: &PackageRegistries, n| plan(r, n, running).map_err(|_| ());
            assert_eq!(got(&both, Needs::Pip), set(true));
            assert_eq!(got(&both, Needs::Npm), set(true));
            assert_eq!(got(&pip_only, Needs::Pip), set(true));
            assert_eq!(
                got(&pip_only, Needs::Npm),
                set(false),
                "npm step, npm unset"
            );
            assert_eq!(
                got(&npm_only, Needs::Pip),
                set(false),
                "pip step, pip unset"
            );
            assert_eq!(got(&npm_only, Needs::Npm), set(true));
            assert_eq!(got(&pip_only, Needs::Either), set(true));
            assert_eq!(got(&npm_only, Needs::Either), set(true));
            assert_eq!(got(&none, Needs::Either), set(false));
        }
        let err = plan(&both, Needs::Pip, false).unwrap_err();
        assert!(err.contains("proxy isn't running"), "{err}");
    }

    #[test]
    fn purposes_name_their_registry() {
        assert_eq!(Needs::of("layer"), Needs::Pip);
        assert_eq!(Needs::of("tools"), Needs::Npm);
        assert_eq!(Needs::of("test"), Needs::Either);
    }

    #[test]
    fn layer_args_with_only_pip_set_keep_the_pip_index() {
        let pip_only = PackageRegistries {
            npm: None,
            ..registries()
        };
        assert!(Needs::Pip.met_by(&pip_only) && !Needs::Npm.met_by(&pip_only));
        let args = build_args("http://nandi:t@h:1", &pip_only);
        assert_eq!(args["PIP_INDEX_URL"], "http://pip.nandi.internal/simple/");
        assert!(!args.keys().any(|k| k.starts_with("NPM_")));
    }

    #[test]
    fn host_npm_env_sends_everything_through_the_proxy() {
        let env: HashMap<String, String> = host_npm_env("http://nandi:tok@127.0.0.1:9")
            .into_iter()
            .collect();
        assert_eq!(env["npm_config_registry"], "http://npm.nandi.internal/");
        assert_eq!(env["npm_config_proxy"], "http://nandi:tok@127.0.0.1:9");
        assert_eq!(env["npm_config_https_proxy"], env["npm_config_proxy"]);
        assert_eq!(env["npm_config_noproxy"], "nandi.invalid");
        assert!(!env.values().any(|v| v.contains("art.example.com")));
    }

    #[test]
    fn output_hides_the_temporary_token() {
        let token = "tok-0123456789abcdef";
        let line = format!("Fetching http://nandi:{token}@nandi-egress:11435 and {token}");
        let masked = mask_token(&line, token);
        assert!(!masked.contains(token), "{masked}");
        assert_eq!(mask_token("nothing here", token), "nothing here");
        assert_eq!(mask_token("x", ""), "x");
    }

    #[test]
    fn a_build_identity_is_refused_on_every_route_but_the_registries() {
        use super::super::tests::{allow_hosts, context};
        use axum::http::{header, HeaderMap, HeaderValue};

        let tokens = ProxyTokens::default();
        let guard = tokens.issue_temporary("build:layer:x");
        let ctx = context(tokens.clone(), allow_hosts(&[PIP_HOST, NPM_HOST]));
        let mut headers = HeaderMap::new();
        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {}", guard.token())).unwrap(),
        );
        // /llm, /aws/*, /fetch and the credentials route all authenticate
        // through this
        let refused = ctx.authenticate(&headers, None).unwrap_err();
        assert_eq!(refused.status(), axum::http::StatusCode::FORBIDDEN);

        // An agent's own token still works
        let agent = tokens.issue("agent-1");
        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {agent}")).unwrap(),
        );
        assert_eq!(ctx.authenticate(&headers, None).unwrap(), "agent-1");

        // The registries' virtual hosts are still its own
        assert!(capabilities("build:layer:x").is_some());
    }

    #[test]
    fn a_build_identity_reaches_only_the_registries() {
        let caps = capabilities("build:layer:x").unwrap();
        let hosts: Vec<&str> = caps.network.allow.iter().map(|r| r.host.as_str()).collect();
        assert_eq!(hosts, [PIP_HOST, NPM_HOST]);
        assert!(capabilities("some-agent").is_none());
    }
}
