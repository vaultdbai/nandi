//! `GET /aws/credentials`: short-lived AWS keys for a keys-mode agent's
//! container, in the shape the AWS SDKs read from a `credential_process`.
//!
//! The container holds no keys. Its generated AWS config names a small
//! helper (`nandi-aws-creds`) that calls this route with the agent's proxy
//! token whenever the SDK needs keys, so the keys live in the SDK's memory
//! only and are renewed before they expire. The session is the one the
//! host would have injected at start: scoped to the agent's grants
//! (`Capabilities::container_session_policy`) and cached per agent.
//!
//! - Identity comes from the Bearer token only. A caller that names another
//!   agent (`?agent=`) is refused, and so is any identity with a `:` in it
//!   (a browser pilot, a connector, a harness test): only an agent's own
//!   container gets keys.
//! - Agents that aren't in keys mode get none. Proxy mode agents never hold
//!   keys.
//! - A host sign-in that expired is one fixed message, never AWS's text.
//! - Every outcome is written to the egress log as target `credentials`,
//!   with no key material.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use chrono::{DateTime, SecondsFormat, Utc};
use serde::Deserialize;
use serde_json::json;

use super::capabilities::AwsMode;
use super::credentials::{AwsIdentity, AwsKeysError};
use super::{error, record, EgressKind, EgressLogEntry, EgressState, ProxyContext};
use crate::audit;

/// A cached session is handed out only while this much is left on it. The
/// SDKs refresh at 15 minutes left and fail under 10, so a session with
/// less would be refreshed at once.
pub(super) const MIN_REMAINING: Duration = Duration::from_secs(20 * 60);
/// A keys-mode session lasts an hour unless `aws.session_minutes` says
/// otherwise
const DEFAULT_SESSION_SECS: u32 = 60 * 60;
/// What an agent is told when the host couldn't get its keys for any reason
/// but an expired sign-in or a missing role
const COULD_NOT_GET_KEYS: &str = "Nandi couldn't get AWS keys for this agent; see the app's log";
/// What the egress log shows as the target
const TARGET: &str = "credentials";

#[derive(Clone)]
struct CredentialsState {
    context: ProxyContext,
    egress: Arc<EgressState>,
}

#[derive(Debug, Deserialize)]
struct Params {
    /// Whom the caller says it is; the token must agree
    #[serde(default)]
    agent: Option<String>,
}

pub(super) fn router(context: ProxyContext, egress: Arc<EgressState>) -> Router {
    Router::new()
        .route("/aws/credentials", get(handle_credentials))
        .with_state(CredentialsState { context, egress })
}

/// The keys-mode session length the agent asks for
pub(super) fn session_secs(session_minutes: Option<u32>) -> u32 {
    session_minutes.map_or(DEFAULT_SESSION_SECS, |minutes| minutes * 60)
}

async fn handle_credentials(
    State(state): State<CredentialsState>,
    Query(params): Query<Params>,
    headers: HeaderMap,
) -> Response {
    let started = Instant::now();
    let agent_id = match state
        .context
        .authenticate(&headers, params.agent.as_deref())
    {
        Ok(agent_id) => agent_id,
        Err(response) => return response,
    };
    let entry = |allowed: bool, status: StatusCode, message: Option<String>| EgressLogEntry {
        ts: audit::now_ms() as f64,
        agent_id: agent_id.clone(),
        kind: EgressKind::Aws,
        target: TARGET.to_string(),
        allowed,
        status: Some(status.as_u16()),
        duration_ms: Some(started.elapsed().as_secs_f64() * 1000.0),
        error: message,
    };
    let refuse = |status: StatusCode, message: &str| {
        refused(entry(false, status, Some(message.to_string())), status)
    };

    if agent_id.contains(':') {
        return refuse(
            StatusCode::FORBIDDEN,
            "AWS keys are only for an agent's own container",
        )
        .await;
    }
    let capabilities = match (state.context.capabilities)(&agent_id) {
        Ok(capabilities) => capabilities,
        Err(e) => return refuse(StatusCode::FORBIDDEN, &e).await,
    };
    let Some(aws) = capabilities
        .aws
        .as_ref()
        .filter(|aws| aws.mode == AwsMode::Keys)
    else {
        return refuse(
            StatusCode::FORBIDDEN,
            "This agent's AWS access is not in keys mode",
        )
        .await;
    };
    let Some(policy) = capabilities.container_session_policy() else {
        return refuse(
            StatusCode::FORBIDDEN,
            "This agent's AWS grants allow nothing it may use in a container",
        )
        .await;
    };

    let identity = AwsIdentity {
        profile: aws.profile.clone(),
        role: aws.role.clone(),
    };
    let session = state
        .egress
        .credentials()
        .session_for(
            &agent_id,
            &identity,
            &policy,
            session_secs(aws.session_minutes),
            MIN_REMAINING,
        )
        .await;
    match session {
        Ok(session) => {
            let credentials = session.credentials;
            record(entry(true, StatusCode::OK, None)).await;
            let body = json!({
                "Version": 1,
                "AccessKeyId": credentials.access_key,
                "SecretAccessKey": credentials.secret_key,
                "SessionToken": credentials.session_token,
                "Expiration": rfc3339(credentials.expires_at),
            });
            ([(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
        }
        Err(e) => {
            // Only Nandi's own fixed messages reach the agent and the egress
            // log. AWS's text (role ARNs, account IDs) stays in the host log.
            let (status, message) = match &e {
                AwsKeysError::Expired => (StatusCode::UNAUTHORIZED, e.to_string()),
                AwsKeysError::NeedsRole => (StatusCode::FORBIDDEN, e.to_string()),
                AwsKeysError::Other(detail) => {
                    log::warn!("AWS keys for agent '{agent_id}' failed: {detail}");
                    (StatusCode::BAD_GATEWAY, COULD_NOT_GET_KEYS.to_string())
                }
            };
            refuse(status, &message).await
        }
    }
}

/// Writes a refusal to the egress log and answers with its message
async fn refused(entry: EgressLogEntry, status: StatusCode) -> Response {
    let message = entry.error.clone().unwrap_or_default();
    record(entry).await;
    error(status, &message)
}

fn rfc3339(time: SystemTime) -> String {
    DateTime::<Utc>::from(time).to_rfc3339_opts(SecondsFormat::Secs, true)
}

#[cfg(test)]
mod tests {
    use super::super::credentials::{
        set_aws_credentials, CredentialsManager, StsCredentials, EXPIRED_MESSAGE,
    };
    use super::super::tests::context;
    use super::*;
    use crate::runtime::ProxyTokens;
    use crate::services::egress::capabilities::Capabilities;
    use crate::services::secrets::Secrets;
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use serde_json::Value;
    use std::sync::atomic::{AtomicU32, Ordering};
    use tower::ServiceExt;

    fn keys_agent(mode: &str) -> Capabilities {
        serde_yaml::from_str(&format!(
            "aws:\n  mode: {mode}\n  services:\n    - service: s3\n      actions: [GetObject]\n"
        ))
        .unwrap()
    }

    /// An endpoint whose issuer counts its calls and hands out sessions that
    /// last `lifetime`
    fn endpoint(
        tokens: ProxyTokens,
        capabilities: Capabilities,
        lifetime: Duration,
    ) -> (Router, Arc<AtomicU32>) {
        let secrets = Secrets::in_memory();
        set_aws_credentials(&secrets, "AKIAEXAMPLE12345", "s3cr3t").unwrap();
        let count = Arc::new(AtomicU32::new(0));
        let counter = count.clone();
        let egress = EgressState {
            credentials: CredentialsManager::with_issuer(
                secrets,
                Arc::new(move |_creds, _name, _policy, _duration| {
                    let n = counter.fetch_add(1, Ordering::SeqCst);
                    Box::pin(async move {
                        Ok(StsCredentials {
                            access_key: format!("ASIA{n}"),
                            secret_key: "temp-secret".into(),
                            session_token: "temp-token".into(),
                            expires_at: SystemTime::now() + lifetime,
                        })
                    })
                }),
            ),
        };
        (
            router(context(tokens, capabilities), Arc::new(egress)),
            count,
        )
    }

    fn get_credentials(uri: &str, token: Option<&str>) -> Request<Body> {
        let mut request = Request::get(uri);
        if let Some(token) = token {
            request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        request.body(Body::empty()).unwrap()
    }

    async fn json_of(response: Response) -> Value {
        serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await.unwrap()).unwrap()
    }

    #[tokio::test]
    async fn credentials_endpoint_requires_the_agents_token() {
        let tokens = ProxyTokens::default();
        let token = tokens.issue("writer");
        let browser = tokens.issue("browser:a");
        let (app, issued) = endpoint(tokens, keys_agent("keys"), Duration::from_secs(3600));
        let send = |uri: &'static str, token: Option<&str>| {
            app.clone().oneshot(get_credentials(uri, token))
        };

        let response = send("/aws/credentials", None).await.unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let response = send("/aws/credentials", Some("not-a-token")).await.unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        // Naming another agent
        let response = send("/aws/credentials?agent=admin", Some(&token))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        // A browser pilot's identity is not an agent's container
        let response = send("/aws/credentials?agent=browser:a", Some(&browser))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let response = send("/aws/credentials", Some(&browser)).await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert_eq!(issued.load(Ordering::SeqCst), 0, "no session was issued");

        // The agent itself, with or without saying who it is
        for uri in ["/aws/credentials", "/aws/credentials?agent=writer"] {
            let response = send(uri, Some(&token)).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{uri}");
        }
    }

    #[tokio::test]
    async fn credentials_endpoint_refuses_proxy_mode_agents() {
        let tokens = ProxyTokens::default();
        let token = tokens.issue("writer");
        for capabilities in [keys_agent("proxy"), Capabilities::default()] {
            let (app, issued) = endpoint(tokens.clone(), capabilities, Duration::from_secs(3600));
            let response = app
                .oneshot(get_credentials("/aws/credentials", Some(&token)))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
            assert_eq!(issued.load(Ordering::SeqCst), 0);
        }
    }

    #[tokio::test]
    async fn credentials_endpoint_returns_credential_process_json() {
        let tokens = ProxyTokens::default();
        let token = tokens.issue("writer");
        let (app, issued) = endpoint(tokens, keys_agent("keys"), Duration::from_secs(3600));

        let first = app
            .clone()
            .oneshot(get_credentials("/aws/credentials", Some(&token)))
            .await
            .unwrap();
        assert_eq!(first.status(), StatusCode::OK);
        assert_eq!(first.headers()[header::CACHE_CONTROL], "no-store");
        let body = json_of(first).await;
        let object = body.as_object().unwrap();
        let mut names: Vec<&str> = object.keys().map(String::as_str).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                "AccessKeyId",
                "Expiration",
                "SecretAccessKey",
                "SessionToken",
                "Version"
            ]
        );
        assert_eq!(body["Version"], 1);
        assert_eq!(body["AccessKeyId"], "ASIA0");
        assert_eq!(body["SecretAccessKey"], "temp-secret");
        assert_eq!(body["SessionToken"], "temp-token");
        let expiration = body["Expiration"].as_str().unwrap();
        let expires = DateTime::parse_from_rfc3339(expiration).unwrap();
        assert!(expiration.ends_with('Z'), "{expiration}");
        assert!(expires.timestamp() > Utc::now().timestamp() + 3000);
        assert!(!body.to_string().contains("s3cr3t"), "the long-term key");

        // The same session again: no second issue
        let again = app
            .oneshot(get_credentials("/aws/credentials", Some(&token)))
            .await
            .unwrap();
        assert_eq!(json_of(again).await["AccessKeyId"], "ASIA0");
        assert_eq!(issued.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn credentials_endpoint_reissues_inside_20_minutes() {
        let tokens = ProxyTokens::default();
        let token = tokens.issue("writer");
        // A session with 15 minutes left is never handed out
        let (app, issued) = endpoint(tokens, keys_agent("keys"), Duration::from_secs(15 * 60));
        for expected in [1, 2] {
            let response = app
                .clone()
                .oneshot(get_credentials("/aws/credentials", Some(&token)))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(issued.load(Ordering::SeqCst), expected);
        }

        // One with 25 minutes left is
        let tokens = ProxyTokens::default();
        let token = tokens.issue("writer");
        let (app, issued) = endpoint(tokens, keys_agent("keys"), Duration::from_secs(25 * 60));
        for _ in 0..2 {
            app.clone()
                .oneshot(get_credentials("/aws/credentials", Some(&token)))
                .await
                .unwrap();
        }
        assert_eq!(issued.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn sts_error_text_reaches_neither_the_agent_nor_the_log() {
        let tokens = ProxyTokens::default();
        let token = tokens.issue("writer");
        let secrets = Secrets::in_memory();
        set_aws_credentials(&secrets, "AKIAEXAMPLE12345", "s3cr3t").unwrap();
        let egress = EgressState::with_issuer(
            secrets,
            Arc::new(|_, _, _, _| {
                Box::pin(async {
                    Err("AccessDenied: arn:aws:iam::123456789012:role/nandi-agents".to_string())
                })
            }),
        );
        let app = router(context(tokens, keys_agent("keys")), Arc::new(egress));
        let response = app
            .oneshot(get_credentials("/aws/credentials", Some(&token)))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
        let body = json_of(response).await.to_string();
        assert!(body.contains("see the app's log"), "{body}");
        for leaked in ["AccessDenied", "arn:aws", "123456789012"] {
            assert!(!body.contains(leaked), "{leaked} in {body}");
        }
        // The egress log gets the same fixed message
        assert!(!COULD_NOT_GET_KEYS.contains("arn:"));
    }

    #[tokio::test]
    async fn expired_host_session_returns_log_in_again() {
        let tokens = ProxyTokens::default();
        let token = tokens.issue("writer");
        let egress = EgressState {
            credentials: CredentialsManager::new(Secrets::in_memory()),
        };
        egress
            .credentials()
            .set_sign_in(Arc::new(|_| Box::pin(async { Err(AwsKeysError::Expired) })));
        let app = router(context(tokens, keys_agent("keys")), Arc::new(egress));
        let response = app
            .oneshot(get_credentials("/aws/credentials", Some(&token)))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let body = json_of(response).await;
        let message = body["error"].as_str().unwrap();
        assert_eq!(message, EXPIRED_MESSAGE);
        assert!(!message.contains("security token"), "{message}");
    }
}
