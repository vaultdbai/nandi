//! Direct HTTP for Nandi's own Claude calls (`claude_route`): the
//! Anthropic Messages API (Anthropic, a gateway, Foundry), or Bedrock's
//! `invoke` with the same body. No process starts, and tools are the API's
//! own `tool_use` blocks.
//!
//! The credential is added by the upstream on the host
//! (`ModelUpstream::signed_post`): a key, a gateway token or SigV4 as the
//! user's AWS identity. A Claude subscription token is refused here: only
//! Claude Code sends it (owner, 2026-12-27).
//!
//! Errors read like the CLI route's (`Claude Code: …`), and a refused
//! credential says "authentication failed", so a run's blocker reads the
//! same either way (`requests::blocker::is_runtime_auth`).

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use serde_json::Value;

use super::anthropic::{self, API_VERSION};
use super::{LlmRequest, LlmResponse, CONNECT_TIMEOUT, REQUEST_TIMEOUT};
use crate::services::egress::model_proxy::{ModelApi, ModelUpstream, UpstreamAuth};

/// The Anthropic version Bedrock's `invoke` takes in the body
const BEDROCK_VERSION: &str = "bedrock-2023-05-31";

/// The network settings in Claude Code's settings (`env` in
/// `~/.claude/settings.json`, or the environment) that the CLI would
/// follow: a corporate proxy and an extra CA. reqwest already follows the
/// system's proxy and trust store; these cover a proxy or CA set for
/// Claude Code only. The proxy URL may carry a password: never printed.
#[derive(Clone, Default, PartialEq, Eq, Hash)]
pub struct NetSettings {
    proxy: Option<String>,
    no_proxy: Option<String>,
    /// `NODE_EXTRA_CA_CERTS`: a PEM file
    extra_ca: Option<String>,
}

impl NetSettings {
    pub fn from_settings(own: &HashMap<String, String>) -> Self {
        let first = |names: &[&str]| {
            names
                .iter()
                .find_map(|name| own.get(*name).filter(|v| !v.trim().is_empty()))
                .map(|v| v.trim().to_string())
        };
        Self {
            proxy: first(&["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy"]),
            no_proxy: first(&["NO_PROXY", "no_proxy"]),
            extra_ca: first(&["NODE_EXTRA_CA_CERTS"]),
        }
    }
}

/// The client for `net`: a connect bound, a whole-call deadline, and no
/// redirects (one would carry the host's credential somewhere else). Built
/// once per setting.
pub(super) fn client_for(net: &NetSettings) -> Result<reqwest::Client, String> {
    static CLIENTS: OnceLock<Mutex<HashMap<NetSettings, reqwest::Client>>> = OnceLock::new();
    let clients = CLIENTS.get_or_init(Mutex::default);
    let mut clients = clients.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(client) = clients.get(net) {
        return Ok(client.clone());
    }
    let mut builder = reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(REQUEST_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none());
    if let Some(proxy) = &net.proxy {
        let proxy = reqwest::Proxy::all(proxy)
            .map_err(|_| "Claude Code: the proxy in Claude Code's settings is not a URL")?
            .no_proxy(
                net.no_proxy
                    .as_deref()
                    .and_then(reqwest::NoProxy::from_string),
            );
        builder = builder.proxy(proxy);
    }
    if let Some(path) = &net.extra_ca {
        // As Node does: an unreadable file is skipped with a warning
        match std::fs::read(path)
            .map_err(|e| e.to_string())
            .and_then(|pem| reqwest::Certificate::from_pem_bundle(&pem).map_err(|e| e.to_string()))
        {
            Ok(certs) => {
                for cert in certs {
                    builder = builder.add_root_certificate(cert);
                }
            }
            Err(e) => log::warn!("NODE_EXTRA_CA_CERTS ({path}) not read: {e}"),
        }
    }
    let client = builder
        .build()
        .map_err(|e| format!("Claude Code: could not set up HTTP: {e}"))?;
    clients.insert(net.clone(), client.clone());
    Ok(client)
}

/// The client with only the system's proxy and trust store
#[cfg(test)]
pub(super) fn client() -> reqwest::Client {
    client_for(&NetSettings::default()).expect("failed to build HTTP client")
}

/// Calls one model on one upstream
pub struct ClaudeHttp<'a> {
    client: &'a reqwest::Client,
}

impl<'a> ClaudeHttp<'a> {
    pub fn new(client: &'a reqwest::Client) -> Self {
        Self { client }
    }

    /// One completion of `request` on `model` (as `upstream` names it)
    pub async fn complete(
        &self,
        upstream: &ModelUpstream,
        model: &str,
        request: &LlmRequest,
        max_tokens: u32,
    ) -> Result<LlmResponse, String> {
        if is_subscription(&upstream.auth) {
            return Err(
                "Claude Code: a Claude subscription signs in through Claude Code only".to_string(),
            );
        }
        let (path, body) = call(upstream.api, model, request, max_tokens)?;
        let body = serde_json::to_vec(&body).map_err(|e| e.to_string())?;
        let via = via(upstream);
        let (url, credential) = upstream
            .signed_post(&path, &body)
            .await
            .map_err(|e| format!("Claude Code: {e}"))?;

        let mut http = self
            .client
            .post(url)
            .header("content-type", "application/json")
            .body(body);
        if upstream.api == ModelApi::Anthropic {
            http = http.header("anthropic-version", API_VERSION);
        }
        for (name, value) in credential {
            http = http.header(name, value);
        }
        let response = http
            .send()
            .await
            .map_err(|e| format!("Claude Code: could not reach {via}: {}", e.without_url()))?;
        let status = response.status().as_u16();
        let text = response.text().await.unwrap_or_default();
        if !(200..300).contains(&status) {
            return Err(call_error(status, &text, &via));
        }
        let json: Value = serde_json::from_str(&text)
            .map_err(|e| format!("Claude Code: unexpected answer from {via}: {e}"))?;
        anthropic::parse_response(&json)
    }
}

/// A Claude subscription token, also one pasted into Claude Code's
/// settings as a key or gateway token (`sk-ant-oat…`, as `claude
/// setup-token` and the sign-in make them)
pub(super) fn is_subscription(auth: &UpstreamAuth) -> bool {
    match auth {
        UpstreamAuth::ClaudeSubscription(_) => true,
        UpstreamAuth::ApiKey(secret) | UpstreamAuth::Bearer(secret) => {
            secret.expose().trim().starts_with("sk-ant-oat")
        }
        UpstreamAuth::AwsSigV4(_) => false,
    }
}

/// The path and body of one call on `api`
fn call(
    api: ModelApi,
    model: &str,
    request: &LlmRequest,
    max_tokens: u32,
) -> Result<(String, Value), String> {
    let mut body = anthropic::request_body(model, request, max_tokens);
    match api {
        ModelApi::Anthropic => Ok(("/v1/messages".to_string(), body)),
        ModelApi::Bedrock => {
            // Bedrock takes the model in the path and the version in the body
            if let Some(object) = body.as_object_mut() {
                object.remove("model");
                object.insert("anthropic_version".into(), BEDROCK_VERSION.into());
            }
            Ok((format!("/model/{}/invoke", path_segment(model)), body))
        }
        ModelApi::OpenAi => Err("Claude Code: not a Claude API".to_string()),
    }
}

/// `model` percent-encoded as one path segment (`…-v1:0` → `…-v1%3A0`)
fn path_segment(model: &str) -> String {
    model
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Who answers, in words: Anthropic, Bedrock, or the gateway's host
fn via(upstream: &ModelUpstream) -> String {
    match upstream.api {
        ModelApi::Bedrock => "Bedrock".to_string(),
        _ if upstream.base_url == ModelUpstream::ANTHROPIC_URL => "Anthropic".to_string(),
        _ => reqwest::Url::parse(&upstream.base_url)
            .ok()
            .and_then(|url| url.host_str().map(str::to_string))
            .unwrap_or_else(|| "the model gateway".to_string()),
    }
}

/// A refused call in the CLI route's words. A refused credential says
/// "authentication failed", as Claude Code's own sign-in errors do
fn call_error(status: u16, body: &str, via: &str) -> String {
    let message = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|json| {
            // Anthropic: {"error": {"message"}}; Bedrock: {"message"}
            json.pointer("/error/message")
                .or_else(|| json.get("message"))
                .or_else(|| json.get("Message"))
                .and_then(|v| v.as_str().map(str::to_string))
        })
        .unwrap_or_else(|| body.chars().take(300).collect());
    match status {
        401 | 403 => format!("Claude Code: authentication failed on {via} ({status}): {message}"),
        _ => format!("Claude Code: {via} API error ({status}): {message}"),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::{Arc, Mutex};

    use axum::body::{to_bytes, Body};
    use axum::extract::State;
    use axum::http::{Request, StatusCode};
    use axum::response::{IntoResponse, Response};
    use axum::routing::post;
    use axum::Router;
    use futures_util::FutureExt;
    use serde_json::json;

    use super::*;
    use crate::llm::{Message, ToolCall, ToolSpec};
    use crate::services::egress::credentials::{SignInFn, SignInKeys};
    use crate::services::egress::model_proxy::Secret;
    use crate::services::egress::sigv4::AwsSigner;

    /// What reached the fake provider: path, headers, body
    #[derive(Debug, Clone, Default)]
    pub(crate) struct Seen {
        pub path: String,
        pub headers: Vec<(String, String)>,
        pub body: Value,
    }

    impl Seen {
        pub fn header(&self, name: &str) -> Option<&str> {
            self.headers
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.as_str())
        }
    }

    type Log = Arc<Mutex<Vec<Seen>>>;

    /// A fake Messages / Bedrock API on loopback: it records each call and
    /// answers with `answers` in turn (status, body)
    pub(crate) async fn fake_provider(answers: Vec<(u16, Value)>) -> (String, Log) {
        #[derive(Clone)]
        struct Fake {
            log: Log,
            answers: Arc<Mutex<Vec<(u16, Value)>>>,
        }
        async fn answer(State(fake): State<Fake>, request: Request<Body>) -> Response {
            let (parts, body) = request.into_parts();
            let body = to_bytes(body, usize::MAX).await.unwrap();
            fake.log.lock().unwrap().push(Seen {
                path: parts.uri.path().to_string(),
                headers: parts
                    .headers
                    .iter()
                    .map(|(n, v)| (n.to_string(), v.to_str().unwrap_or_default().to_string()))
                    .collect(),
                body: serde_json::from_slice(&body).unwrap_or(Value::Null),
            });
            let (status, body) = fake.answers.lock().unwrap().remove(0);
            (StatusCode::from_u16(status).unwrap(), axum::Json(body)).into_response()
        }
        let log: Log = Arc::default();
        let fake = Fake {
            log: log.clone(),
            answers: Arc::new(Mutex::new(answers)),
        };
        let app = Router::new()
            .route("/v1/messages", post(answer))
            .route("/model/{model}/invoke", post(answer))
            .with_state(fake);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (format!("http://{address}"), log)
    }

    pub(crate) fn tool_use_answer() -> Value {
        json!({
            "content": [
                {"type": "text", "text": "Listing."},
                {"type": "tool_use", "id": "toolu_1", "name": "shell", "input": {"cmd": "ls"}}
            ],
            "stop_reason": "tool_use",
            "usage": {"input_tokens": 20, "output_tokens": 9, "cache_read_input_tokens": 4}
        })
    }

    pub(crate) fn text_answer(text: &str) -> Value {
        json!({
            "content": [{"type": "text", "text": text}],
            "stop_reason": "end_turn",
            "usage": {"input_tokens": 30, "output_tokens": 2}
        })
    }

    fn request(messages: Vec<Message>) -> LlmRequest {
        LlmRequest {
            model: "claude:claude-sonnet-5".into(),
            system: Some("Be brief".into()),
            messages,
            tools: vec![ToolSpec {
                name: "shell".into(),
                description: "Run a command".into(),
                input_schema: json!({"type": "object"}),
            }],
            max_tokens: None,
        }
    }

    fn keyed(base: &str) -> ModelUpstream {
        ModelUpstream::anthropic(base, UpstreamAuth::ApiKey(Secret::new("sk-ant-key")))
    }

    #[tokio::test]
    async fn a_tool_call_round_trip_uses_real_tool_blocks() {
        let (base, log) =
            fake_provider(vec![(200, tool_use_answer()), (200, text_answer("a.txt"))]).await;
        let client = client();
        let http = ClaudeHttp::new(&client);
        let upstream = keyed(&base);
        let mut history = vec![Message::User {
            content: "list files".into(),
        }];

        let first = http
            .complete(
                &upstream,
                "claude-sonnet-5",
                &request(history.clone()),
                1000,
            )
            .await
            .unwrap();
        assert_eq!(
            first.tool_calls,
            vec![ToolCall {
                id: "toolu_1".into(),
                name: "shell".into(),
                arguments: json!({"cmd": "ls"}),
            }]
        );
        assert_eq!(first.stop_reason.as_deref(), Some("tool_use"));
        assert_eq!(first.usage.input_tokens, 20);
        assert_eq!(first.usage.cache_hit_tokens, 4);

        history.push(Message::Assistant {
            content: first.content,
            tool_calls: first.tool_calls,
            reasoning: None,
        });
        history.push(Message::Tool {
            tool_call_id: "toolu_1".into(),
            name: "shell".into(),
            content: "a.txt".into(),
            is_error: false,
        });
        let second = http
            .complete(&upstream, "claude-sonnet-5", &request(history), 1000)
            .await
            .unwrap();
        assert_eq!(second.content, "a.txt");
        assert!(second.tool_calls.is_empty());

        let seen = log.lock().unwrap().clone();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0].path, "/v1/messages");
        assert_eq!(seen[0].header("x-api-key"), Some("sk-ant-key"));
        assert_eq!(seen[0].header("anthropic-version"), Some(API_VERSION));
        assert_eq!(seen[0].body["model"], "claude-sonnet-5");
        assert_eq!(seen[0].body["tools"][0]["name"], "shell");
        // The tool's result went back as a tool_result block
        let turns = seen[1].body["messages"].as_array().unwrap();
        assert_eq!(turns[1]["content"][1]["type"], "tool_use");
        assert_eq!(turns[2]["content"][0]["type"], "tool_result");
        assert_eq!(turns[2]["content"][0]["tool_use_id"], "toolu_1");
    }

    #[tokio::test]
    async fn a_gateway_token_goes_as_a_bearer() {
        let (base, log) = fake_provider(vec![(200, text_answer("hi"))]).await;
        let upstream = ModelUpstream::anthropic(&base, UpstreamAuth::Bearer(Secret::new("gw")));
        ClaudeHttp::new(&client())
            .complete(&upstream, "corp-sonnet", &request(vec![]), 100)
            .await
            .unwrap();
        let seen = log.lock().unwrap()[0].clone();
        assert_eq!(seen.header("authorization"), Some("Bearer gw"));
        assert_eq!(seen.header("x-api-key"), None);
        assert_eq!(seen.header("anthropic-beta"), None);
    }

    #[tokio::test]
    async fn a_proxy_in_claude_codes_settings_is_followed() {
        // The fake provider stands in for the corporate proxy: the call to
        // an unreachable host arrives there
        let (proxy, log) = fake_provider(vec![(200, text_answer("via proxy"))]).await;
        let own: HashMap<String, String> = [("HTTPS_PROXY".to_string(), proxy)].into();
        let client = client_for(&NetSettings::from_settings(&own)).unwrap();
        let upstream = keyed("http://claude.invalid");
        let response = ClaudeHttp::new(&client)
            .complete(&upstream, "claude-sonnet-5", &request(vec![]), 100)
            .await
            .unwrap();
        assert_eq!(response.content, "via proxy");
        assert_eq!(
            log.lock().unwrap()[0].header("host"),
            Some("claude.invalid")
        );
    }

    #[test]
    fn network_settings_come_from_claude_codes_settings() {
        let own: HashMap<String, String> = [
            ("https_proxy", "http://proxy.corp:8080"),
            ("NO_PROXY", "localhost"),
            ("NODE_EXTRA_CA_CERTS", " C:/corp/ca.pem "),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let net = NetSettings::from_settings(&own);
        assert_eq!(net.proxy.as_deref(), Some("http://proxy.corp:8080"));
        assert_eq!(net.no_proxy.as_deref(), Some("localhost"));
        assert_eq!(net.extra_ca.as_deref(), Some("C:/corp/ca.pem"));
        // A missing CA file is skipped, as Node does
        assert!(client_for(&net).is_ok());
        assert!(NetSettings::from_settings(&HashMap::new()) == NetSettings::default());
    }

    fn fake_sign_in() -> SignInFn {
        Arc::new(|_profile| {
            async {
                Ok(SignInKeys {
                    access_key: "AKIDEXAMPLE".into(),
                    secret_key: "secret".into(),
                    session_token: Some("session".into()),
                    expires_at: None,
                    region: "us-east-1".into(),
                })
            }
            .boxed()
        })
    }

    #[tokio::test]
    async fn bedrock_is_signed_on_the_host_with_sigv4() {
        let (base, log) = fake_provider(vec![(200, tool_use_answer())]).await;
        let signer = AwsSigner::new("bedrock", "us-east-1", Some("corp".into()), fake_sign_in());
        let upstream = ModelUpstream {
            api: ModelApi::Bedrock,
            base_url: base,
            auth: UpstreamAuth::AwsSigV4(signer),
        };

        let response = ClaudeHttp::new(&client())
            .complete(
                &upstream,
                "us.anthropic.claude-sonnet-5-v1:0",
                &request(vec![Message::User {
                    content: "hi".into(),
                }]),
                500,
            )
            .await
            .unwrap();

        assert_eq!(response.tool_calls.len(), 1);
        let seen = log.lock().unwrap()[0].clone();
        assert_eq!(
            seen.path,
            "/model/us.anthropic.claude-sonnet-5-v1%3A0/invoke"
        );
        assert!(seen
            .header("authorization")
            .unwrap()
            .starts_with("AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/"));
        assert_eq!(seen.header("x-amz-security-token"), Some("session"));
        assert_eq!(seen.header("anthropic-version"), None);
        assert_eq!(seen.body["anthropic_version"], BEDROCK_VERSION);
        assert!(seen.body.get("model").is_none());
        assert_eq!(seen.body["tools"][0]["name"], "shell");
    }

    #[tokio::test]
    async fn a_subscription_token_is_never_sent() {
        let (base, log) = fake_provider(vec![(200, text_answer("hi"))]).await;
        let upstream = ModelUpstream::anthropic(
            &base,
            UpstreamAuth::ClaudeSubscription(Secret::new("sk-ant-oat01")),
        );
        let error = ClaudeHttp::new(&client())
            .complete(&upstream, "claude-sonnet-5", &request(vec![]), 100)
            .await
            .unwrap_err();
        assert!(error.contains("through Claude Code only"), "{error}");
        // Nor one pasted into Claude Code's settings as a key or token
        for auth in [
            UpstreamAuth::ApiKey(Secret::new("sk-ant-oat01-pasted")),
            UpstreamAuth::Bearer(Secret::new(" sk-ant-oat01-pasted")),
        ] {
            let upstream = ModelUpstream::anthropic(&base, auth);
            let error = ClaudeHttp::new(&client())
                .complete(&upstream, "claude-sonnet-5", &request(vec![]), 100)
                .await
                .unwrap_err();
            assert!(error.contains("through Claude Code only"), "{error}");
            assert!(!error.contains("pasted"), "{error}");
        }
        assert!(log.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn errors_read_like_the_cli_routes() {
        let (base, _) = fake_provider(vec![
            (
                401,
                json!({"type": "error", "error": {"type": "authentication_error", "message": "invalid x-api-key"}}),
            ),
            (529, json!({"error": {"message": "Overloaded"}})),
        ])
        .await;
        let client = client();
        let http = ClaudeHttp::new(&client);
        let upstream = keyed(&base);

        let auth = http
            .complete(&upstream, "claude-sonnet-5", &request(vec![]), 100)
            .await
            .unwrap_err();
        assert!(
            auth.starts_with("Claude Code: authentication failed"),
            "{auth}"
        );
        assert!(auth.contains("invalid x-api-key"), "{auth}");
        // The run's blocker reads it as a sign-in problem, as for the CLI
        assert!(auth.to_lowercase().contains("authentication failed"));

        let busy = http
            .complete(&upstream, "claude-sonnet-5", &request(vec![]), 100)
            .await
            .unwrap_err();
        assert_eq!(busy, "Claude Code: 127.0.0.1 API error (529): Overloaded");
    }

    #[test]
    fn bedrock_errors_and_names() {
        assert_eq!(
            call_error(403, r#"{"message":"not authorized"}"#, "Bedrock"),
            "Claude Code: authentication failed on Bedrock (403): not authorized"
        );
        assert_eq!(path_segment("arn:aws:x/y"), "arn%3Aaws%3Ax%2Fy");
        assert_eq!(
            via(&ModelUpstream::anthropic(
                ModelUpstream::ANTHROPIC_URL,
                UpstreamAuth::ApiKey(Secret::new("k"))
            )),
            "Anthropic"
        );
    }
}
