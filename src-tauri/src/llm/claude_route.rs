//! Which way Nandi's own `claude:` calls go when Claude Code can sign in
//! (`llm::dispatch`). Decided here and nowhere else, by [`choose`] (pure):
//!
//! | Claude Code is set up with                                  | Route                                         |
//! | ----------------------------------------------------------- | --------------------------------------------- |
//! | The team's Bedrock choice (`.nandi/llm.yaml`), or Bedrock    | Direct HTTP to Bedrock, SigV4 on the host     |
//! | Foundry, a gateway token or a key in its settings           | Direct HTTP to that API with that credential  |
//! | A Claude subscription sign-in, or Vertex                    | The `claude` CLI (`llm::claude_code`)         |
//!
//! Nandi never sends a subscription token itself: only Claude Code does
//! (owner, 2026-12-27). A Bedrock route with no Bedrock model ID for the
//! model keeps the CLI too, which resolves its own aliases.
//!
//! The direct routes start no process and use real tool calls. Their
//! credentials are read and added on the host (`ModelUpstream::signed_post`)
//! and reach no container.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use futures_util::future::BoxFuture;

use super::claude_code::model_alias;
use crate::services::egress::model_proxy::{ModelUpstream, UpstreamAuth};
use crate::services::harness::claude_code::{configured_upstream, uses_bedrock_or_vertex};

/// The team's Bedrock choice (`.nandi/llm.yaml` `provider: bedrock`)
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TeamBedrock {
    pub aws_profile: Option<String>,
    pub aws_region: Option<String>,
    /// A Bedrock model or inference profile ID
    pub model: Option<String>,
}

/// What Nandi's own Claude calls can sign in with on this machine
#[derive(Debug, Clone, Default)]
pub struct ClaudeSetup {
    pub team: Option<TeamBedrock>,
    /// Claude Code's settings (`detection::claude_code_env`)
    pub own: HashMap<String, String>,
}

/// Where one call goes
#[derive(Debug, Clone, PartialEq)]
pub enum ClaudeRoute {
    /// The Anthropic Messages API at `upstream` (Anthropic, a gateway,
    /// Foundry), `model` as that API names it
    Messages {
        upstream: ModelUpstream,
        model: String,
    },
    /// Bedrock runtime, signed on the host as `aws_profile`'s identity
    Bedrock {
        aws_profile: Option<String>,
        aws_region: Option<String>,
        model_id: String,
    },
    /// The `claude` CLI, through the Agent SDK bridge
    Cli,
}

impl ClaudeRoute {
    /// For the log: which way the call went
    pub fn name(&self) -> &'static str {
        match self {
            Self::Messages { .. } => "http",
            Self::Bedrock { .. } => "http-bedrock",
            Self::Cli => "cli",
        }
    }
}

/// The route for `model` (a Nandi model name such as `claude-sonnet-5`)
pub fn choose(setup: &ClaudeSetup, model: &str) -> ClaudeRoute {
    let own = &setup.own;
    if let Some(team) = &setup.team {
        return bedrock(
            team.aws_profile.clone(),
            team.aws_region.clone(),
            [team.model.clone(), setting(own, "ANTHROPIC_MODEL")],
            own,
            model,
        );
    }
    if setting(own, "CLAUDE_CODE_USE_BEDROCK").is_some() {
        return bedrock(
            setting(own, "AWS_PROFILE"),
            setting(own, "AWS_REGION"),
            [setting(own, "ANTHROPIC_MODEL"), None],
            own,
            model,
        );
    }
    if uses_bedrock_or_vertex(own) {
        return ClaudeRoute::Cli;
    }
    match configured_upstream(own) {
        // A subscription token pasted in as a key or gateway token is
        // still a subscription token: only Claude Code sends it
        Some((_, upstream)) if super::claude_http::is_subscription(&upstream.auth) => {
            ClaudeRoute::Cli
        }
        Some((_, upstream)) => ClaudeRoute::Messages {
            upstream,
            model: family_default(own, model).unwrap_or_else(|| model.to_string()),
        },
        // A subscription sign-in: only Claude Code sends its token
        None => ClaudeRoute::Cli,
    }
}

fn bedrock(
    aws_profile: Option<String>,
    aws_region: Option<String>,
    chosen: [Option<String>; 2],
    own: &HashMap<String, String>,
    model: &str,
) -> ClaudeRoute {
    match bedrock_model_id(own, chosen, model) {
        Some(model_id) => ClaudeRoute::Bedrock {
            aws_profile,
            aws_region,
            model_id,
        },
        None => ClaudeRoute::Cli,
    }
}

/// The Bedrock ID for `model`: the model itself when it is one, else
/// Claude Code's default for its family, else a chosen model (the team's,
/// then Claude Code's) of the same family, else any chosen model
fn bedrock_model_id(
    own: &HashMap<String, String>,
    chosen: [Option<String>; 2],
    model: &str,
) -> Option<String> {
    if is_bedrock_id(model) {
        return Some(model.to_string());
    }
    if let Some(id) = family_default(own, model) {
        return Some(id);
    }
    let chosen: Vec<String> = chosen.into_iter().flatten().collect();
    let family = model_alias(model);
    chosen
        .iter()
        .find(|id| family != model && id.contains(family))
        .or_else(|| chosen.first())
        .cloned()
}

/// `anthropic.…`, `us.anthropic.…`, an inference profile ARN
fn is_bedrock_id(model: &str) -> bool {
    model.contains("anthropic.") || model.starts_with("arn:")
}

/// Claude Code's `ANTHROPIC_DEFAULT_{OPUS,SONNET,HAIKU}_MODEL` for
/// `model`'s family, as Claude Code resolves its own aliases
fn family_default(own: &HashMap<String, String>, model: &str) -> Option<String> {
    let family = model_alias(model);
    if family == model {
        return None;
    }
    setting(
        own,
        &format!("ANTHROPIC_DEFAULT_{}_MODEL", family.to_uppercase()),
    )
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn setting(own: &HashMap<String, String>, name: &str) -> Option<String> {
    own.get(name).filter(|v| !v.trim().is_empty()).cloned()
}

// ---------------------------------------------------------------------------
// The host: what the setup is read from, and who signs Bedrock
// ---------------------------------------------------------------------------

/// The app side the router needs (`harness::start` sets it)
pub trait ClaudeHost: Send + Sync {
    /// Claude Code's settings and the team's Bedrock choice, read now
    fn setup(&self) -> ClaudeSetup;

    /// The Bedrock upstream for `profile` in `region`, signing on the host
    /// (`aws_auth::bedrock_upstream`)
    fn bedrock_upstream(
        &self,
        profile: Option<String>,
        region: Option<String>,
    ) -> BoxFuture<'static, Result<ModelUpstream, String>>;
}

static HOST: OnceLock<Arc<dyn ClaudeHost>> = OnceLock::new();

/// Called once at startup
pub fn set_host(host: Arc<dyn ClaudeHost>) {
    let _ = HOST.set(host);
}

#[cfg(test)]
thread_local! {
    static TEST_HOST: std::cell::RefCell<Option<Arc<dyn ClaudeHost>>> =
        const { std::cell::RefCell::new(None) };
}

/// Tests: the host on this thread (never the real machine's)
#[cfg(test)]
pub fn set_host_for_tests(host: Option<Arc<dyn ClaudeHost>>) {
    TEST_HOST.with(|cell| *cell.borrow_mut() = host);
}

/// The host, if the app has set one. Tests see only their own
pub fn host() -> Option<Arc<dyn ClaudeHost>> {
    #[cfg(test)]
    {
        TEST_HOST.with(|cell| cell.borrow().clone())
    }
    #[cfg(not(test))]
    {
        HOST.get().cloned()
    }
}

/// Tests: a host with a fixed setup and no AWS sign-in
#[cfg(test)]
pub(crate) struct FixedSetup(pub ClaudeSetup);

#[cfg(test)]
impl ClaudeHost for FixedSetup {
    fn setup(&self) -> ClaudeSetup {
        self.0.clone()
    }

    fn bedrock_upstream(
        &self,
        _profile: Option<String>,
        _region: Option<String>,
    ) -> BoxFuture<'static, Result<ModelUpstream, String>> {
        Box::pin(std::future::ready(Err("no AWS sign-in".to_string())))
    }
}

/// The model [`sign_in`] asks about when no call is in hand (`has_access`)
const PROBE_MODEL: &str = "claude-sonnet-5";

/// How `model`'s calls sign in without a pasted key, with the setup read
/// for it, or `None` when they can't. Only the CLI route needs Claude
/// Code and Node installed (`claude_sdk::usable`): a direct route works
/// on a machine with neither (owner, 2026-12-27).
pub fn sign_in(model: &str) -> Option<(ClaudeRoute, ClaudeSetup)> {
    let setup = host().map(|host| host.setup()).unwrap_or_default();
    match choose(&setup, model) {
        ClaudeRoute::Cli if !crate::services::harness::claude_sdk::usable() => None,
        route => Some((route, setup)),
    }
}

/// Whether `claude:` calls can sign in without a pasted key: a direct
/// route, or a usable Claude Code for the CLI one
pub fn has_sign_in() -> bool {
    any_sign_in().is_some()
}

/// [`sign_in`] for no model in particular (status screens)
pub fn any_sign_in() -> Option<(ClaudeRoute, ClaudeSetup)> {
    sign_in(PROBE_MODEL)
}

/// The app's host: the repo's `.nandi/llm.yaml`, Claude Code's settings
/// on this machine, and the AWS sign-in service
pub struct AppClaudeHost {
    store: crate::services::repo_store::RepoStore,
    aws_auth: Arc<crate::services::harness::aws_auth::AwsAuthService>,
    /// SigV4 upstreams by profile and region: each signer keeps its keys
    /// until shortly before they expire, so calls don't resolve them again
    signers: Arc<Mutex<HashMap<BedrockKey, ModelUpstream>>>,
}

type BedrockKey = (Option<String>, Option<String>);

impl AppClaudeHost {
    pub fn new(
        store: crate::services::repo_store::RepoStore,
        aws_auth: Arc<crate::services::harness::aws_auth::AwsAuthService>,
    ) -> Self {
        Self {
            store,
            aws_auth,
            signers: Arc::default(),
        }
    }
}

impl ClaudeHost for AppClaudeHost {
    fn setup(&self) -> ClaudeSetup {
        use crate::services::harness::detection::{claude_code_env, DetectEnv};
        let repo = crate::services::config::repo_config::harness_defaults(&self.store);
        ClaudeSetup {
            team: (repo.provider.as_deref() == Some("bedrock")).then_some(TeamBedrock {
                aws_profile: repo.aws_profile,
                aws_region: repo.aws_region,
                model: repo.model,
            }),
            own: claude_code_env(&DetectEnv::current()),
        }
    }

    fn bedrock_upstream(
        &self,
        profile: Option<String>,
        region: Option<String>,
    ) -> BoxFuture<'static, Result<ModelUpstream, String>> {
        let key = (profile.clone(), region.clone());
        if let Some(upstream) = lock(&self.signers).get(&key) {
            return Box::pin(std::future::ready(Ok(upstream.clone())));
        }
        let (aws_auth, signers) = (self.aws_auth.clone(), self.signers.clone());
        Box::pin(async move {
            let (upstream, _) = aws_auth.bedrock_upstream(profile, region).await?;
            // A Bedrock API key fallback is read again each time
            if matches!(upstream.auth, UpstreamAuth::AwsSigV4(_)) {
                lock(&signers).insert(key, upstream.clone());
            }
            Ok(upstream)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::egress::model_proxy::Secret;

    fn own(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn setup(pairs: &[(&str, &str)]) -> ClaudeSetup {
        ClaudeSetup {
            team: None,
            own: own(pairs),
        }
    }

    #[test]
    fn a_subscription_sign_in_keeps_the_cli() {
        // Nothing in Claude Code's settings: its own login (a subscription)
        assert_eq!(choose(&setup(&[]), "claude-sonnet-5"), ClaudeRoute::Cli);
        // A setup token is a subscription token too
        assert_eq!(
            choose(
                &setup(&[("CLAUDE_CODE_OAUTH_TOKEN", "sk-ant-oat01-x")]),
                "claude-sonnet-5"
            ),
            ClaudeRoute::Cli
        );
        // A subscription token pasted in as a key or a gateway token
        for name in ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"] {
            assert_eq!(
                choose(&setup(&[(name, "sk-ant-oat01-x")]), "claude-sonnet-5"),
                ClaudeRoute::Cli,
                "{name}"
            );
        }
    }

    #[test]
    fn vertex_keeps_the_cli() {
        let vertex = setup(&[
            ("CLAUDE_CODE_USE_VERTEX", "1"),
            ("ANTHROPIC_API_KEY", "sk-ant-x"),
        ]);
        assert_eq!(choose(&vertex, "claude-sonnet-5"), ClaudeRoute::Cli);
    }

    #[test]
    fn a_key_goes_direct_to_anthropic() {
        let route = choose(
            &setup(&[("ANTHROPIC_API_KEY", "sk-ant-key")]),
            "claude-sonnet-5",
        );
        assert_eq!(
            route,
            ClaudeRoute::Messages {
                upstream: ModelUpstream::anthropic(
                    ModelUpstream::ANTHROPIC_URL,
                    UpstreamAuth::ApiKey(Secret::new("sk-ant-key"))
                ),
                model: "claude-sonnet-5".into(),
            }
        );
        assert_eq!(route.name(), "http");
    }

    #[test]
    fn a_gateway_token_goes_direct_to_the_gateway_with_its_model_names() {
        let route = choose(
            &setup(&[
                ("ANTHROPIC_BASE_URL", "https://llm.corp.example"),
                ("ANTHROPIC_AUTH_TOKEN", "gw-token"),
                ("ANTHROPIC_DEFAULT_HAIKU_MODEL", "corp-haiku"),
            ]),
            "claude-haiku-5",
        );
        assert_eq!(
            route,
            ClaudeRoute::Messages {
                upstream: ModelUpstream::anthropic(
                    "https://llm.corp.example",
                    UpstreamAuth::Bearer(Secret::new("gw-token"))
                ),
                model: "corp-haiku".into(),
            }
        );
    }

    #[test]
    fn foundry_goes_direct_to_its_endpoint() {
        let route = choose(
            &setup(&[
                ("CLAUDE_CODE_USE_FOUNDRY", "1"),
                ("ANTHROPIC_FOUNDRY_RESOURCE", "corp"),
                ("ANTHROPIC_FOUNDRY_API_KEY", "foundry-key"),
            ]),
            "claude-sonnet-5",
        );
        let ClaudeRoute::Messages { upstream, .. } = route else {
            panic!("expected a direct route, got {route:?}");
        };
        assert_eq!(
            upstream.base_url,
            "https://corp.services.ai.azure.com/anthropic"
        );
        // Foundry without its key: Claude Code knows what to do, Nandi doesn't
        let keyless = setup(&[
            ("CLAUDE_CODE_USE_FOUNDRY", "1"),
            ("ANTHROPIC_FOUNDRY_RESOURCE", "corp"),
        ]);
        assert_eq!(choose(&keyless, "claude-sonnet-5"), ClaudeRoute::Cli);
    }

    #[test]
    fn the_teams_bedrock_choice_goes_direct_to_bedrock() {
        let team = ClaudeSetup {
            team: Some(TeamBedrock {
                aws_profile: Some("corp".into()),
                aws_region: Some("us-west-2".into()),
                model: Some("us.anthropic.claude-sonnet-5-v1:0".into()),
            }),
            // The team's choice wins over a key in Claude Code's settings
            own: own(&[("ANTHROPIC_API_KEY", "sk-ant-key")]),
        };
        assert_eq!(
            choose(&team, "claude-sonnet-5"),
            ClaudeRoute::Bedrock {
                aws_profile: Some("corp".into()),
                aws_region: Some("us-west-2".into()),
                model_id: "us.anthropic.claude-sonnet-5-v1:0".into(),
            }
        );
        // A Bedrock ID as the model goes as it is
        let route = choose(&team, "global.anthropic.claude-haiku-5-v1:0");
        assert!(
            matches!(&route, ClaudeRoute::Bedrock { model_id, .. } if model_id == "global.anthropic.claude-haiku-5-v1:0"),
            "{route:?}"
        );
        assert_eq!(route.name(), "http-bedrock");
    }

    #[test]
    fn claude_codes_bedrock_setup_goes_direct_with_its_family_models() {
        let bedrock = setup(&[
            ("CLAUDE_CODE_USE_BEDROCK", "1"),
            ("AWS_PROFILE", "dev"),
            ("AWS_REGION", "eu-west-1"),
            ("ANTHROPIC_MODEL", "eu.anthropic.claude-sonnet-5-v1:0"),
            (
                "ANTHROPIC_DEFAULT_HAIKU_MODEL",
                "eu.anthropic.claude-haiku-5-v1:0",
            ),
        ]);
        assert_eq!(
            choose(&bedrock, "claude-haiku-5"),
            ClaudeRoute::Bedrock {
                aws_profile: Some("dev".into()),
                aws_region: Some("eu-west-1".into()),
                model_id: "eu.anthropic.claude-haiku-5-v1:0".into(),
            }
        );
        assert!(matches!(
            choose(&bedrock, "claude-sonnet-5"),
            ClaudeRoute::Bedrock { model_id, .. } if model_id == "eu.anthropic.claude-sonnet-5-v1:0"
        ));
    }

    #[test]
    fn bedrock_without_a_model_id_keeps_the_cli() {
        // Claude Code resolves `sonnet` on Bedrock itself; Nandi can't
        let bedrock = setup(&[("CLAUDE_CODE_USE_BEDROCK", "1")]);
        assert_eq!(choose(&bedrock, "claude-sonnet-5"), ClaudeRoute::Cli);
    }
}
