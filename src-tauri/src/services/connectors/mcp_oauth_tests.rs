use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::extract::{Form, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use tokio::net::TcpListener;

use super::*;
use crate::services::domain::connector_package::ConnectorPackage;

type Seen = Arc<Mutex<Vec<Value>>>;

async fn listen() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    (listener, base)
}

/// An MCP server that asks for sign-in, with its own authorization server
fn auth_server(base: String, seen: Seen, with_registration: bool) -> Router {
    let prm = format!("{base}/.well-known/oauth-protected-resource/mcp");
    let b1 = base.clone();
    let b2 = base.clone();
    Router::new()
        .route(
            "/mcp",
            post(move || {
                let prm = prm.clone();
                async move {
                    let mut headers = HeaderMap::new();
                    headers.insert(
                        "www-authenticate",
                        format!(r#"Bearer resource_metadata="{prm}", scope="tickets:read offline""#)
                            .parse()
                            .unwrap(),
                    );
                    (StatusCode::UNAUTHORIZED, headers).into_response()
                }
            }),
        )
        .route(
            "/.well-known/oauth-protected-resource/mcp",
            get(move || {
                let base = b1.clone();
                async move {
                    Json(json!({"resource": format!("{base}/mcp"), "authorization_servers": [base]}))
                }
            }),
        )
        .route(
            "/.well-known/oauth-authorization-server",
            get(move || {
                let base = b2.clone();
                async move {
                    let mut doc = json!({
                        "issuer": base,
                        "authorization_endpoint": format!("{base}/authorize"),
                        "token_endpoint": format!("{base}/token"),
                        "code_challenge_methods_supported": ["S256"],
                    });
                    if with_registration {
                        doc["registration_endpoint"] = json!(format!("{base}/register"));
                    }
                    Json(doc)
                }
            }),
        )
        .route(
            "/register",
            post(|State(seen): State<Seen>, Json(body): Json<Value>| async move {
                seen.lock().unwrap().push(body);
                Json(json!({"client_id": "nandi-client-1"}))
            }),
        )
        .route(
            "/token",
            post(
                |State(seen): State<Seen>, Form(form): Form<HashMap<String, String>>| async move {
                    seen.lock().unwrap().push(json!(form));
                    Json(json!({"access_token": "fresh-access", "refresh_token": "r2", "expires_in": 3600}))
                },
            ),
        )
        .with_state(seen)
}

#[test]
fn www_authenticate_names_the_metadata_and_scope() {
    let (metadata, scope) = parse_www_authenticate(
        r#"Bearer error="invalid_token", resource_metadata="https://a.example/.well-known/oauth-protected-resource", scope="a b""#,
    );
    assert_eq!(
        metadata.as_deref(),
        Some("https://a.example/.well-known/oauth-protected-resource")
    );
    assert_eq!(scope.as_deref(), Some("a b"));
    assert_eq!(parse_www_authenticate("Basic realm=x"), (None, None));
}

#[test]
fn metadata_addresses_follow_rfc_8414() {
    assert_eq!(
        metadata_urls("https://auth.example"),
        [
            "https://auth.example/.well-known/oauth-authorization-server",
            "https://auth.example/.well-known/openid-configuration",
        ]
    );
    assert_eq!(
        metadata_urls("https://auth.example/tenant1")[0],
        "https://auth.example/.well-known/oauth-authorization-server/tenant1"
    );
}

#[tokio::test]
async fn discovery_finds_the_server_and_registers_nandi() {
    let seen: Seen = Arc::default();
    let (listener, base) = listen().await;
    let router = auth_server(base.clone(), seen.clone(), true);
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let registration = discover_and_register_with(
        RemoteGuard::TEST_LOOPBACK,
        &format!("{base}/mcp"),
        "http://127.0.0.1:5555/callback",
    )
    .await
    .unwrap();
    assert_eq!(registration.client_id, "nandi-client-1");
    assert_eq!(registration.token_url, format!("{base}/token"));
    assert_eq!(registration.scopes, ["tickets:read", "offline"]);
    assert_eq!(registration.resource, format!("{base}/mcp"));
    let registered = seen.lock().unwrap()[0].clone();
    assert_eq!(
        registered["redirect_uris"],
        json!(["http://127.0.0.1:5555/callback"])
    );
    assert_eq!(registered["token_endpoint_auth_method"], "none");
}

#[tokio::test]
async fn a_server_without_registration_says_so() {
    let (listener, base) = listen().await;
    let router = auth_server(base.clone(), Arc::default(), false);
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let err = discover_and_register_with(
        RemoteGuard::TEST_LOOPBACK,
        &format!("{base}/mcp"),
        "http://127.0.0.1:1/callback",
    )
    .await
    .err()
    .unwrap();
    assert!(err.contains("register"), "{err}");
}

async fn serve(router: Router) -> String {
    let (listener, base) = listen().await;
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    base
}

async fn discover(guard: RemoteGuard, server: &str) -> String {
    discover_and_register_with(guard, server, "http://127.0.0.1:1/callback")
        .await
        .err()
        .unwrap()
}

#[tokio::test]
async fn discovery_never_reaches_metadata_this_computer_or_plain_http() {
    // Refused before anything is sent: no server listens at these
    for server in [
        "http://mcp.example.com/mcp",
        "http://10.0.0.5/mcp",
        "https://169.254.169.254/mcp",
        "https://[fe80::1]/mcp",
        "https://[::ffff:127.0.0.1]/mcp",
        "https://localhost/mcp",
    ] {
        let err = discover(RemoteGuard::CHECKED, server).await;
        assert!(
            err.contains("https://")
                || err.contains("cloud metadata")
                || err.contains("this computer"),
            "{server}: {err}"
        );
    }
    // A test server on loopback http passes only the test guard
    let base = serve(auth_server(String::new(), Arc::default(), true)).await;
    let err = discover(RemoteGuard::CHECKED, &format!("{base}/mcp")).await;
    assert!(err.contains("https://"), "{err}");
}

/// An MCP server whose 401 names `prm` (if any) and whose authorization
/// server metadata is `doc`
fn pointing_server(prm: Option<&str>, doc: Value) -> Router {
    let challenge = match prm {
        Some(prm) => format!(r#"Bearer resource_metadata="{prm}""#),
        None => "Bearer".to_string(),
    };
    Router::new()
        .route(
            "/mcp",
            post(move || {
                let challenge = challenge.clone();
                async move {
                    let mut headers = HeaderMap::new();
                    headers.insert("www-authenticate", challenge.parse().unwrap());
                    (StatusCode::UNAUTHORIZED, headers).into_response()
                }
            }),
        )
        .route(
            "/.well-known/oauth-authorization-server",
            get(move || {
                let doc = doc.clone();
                async move { Json(doc) }
            }),
        )
}

#[tokio::test]
async fn a_401_pointing_at_cloud_metadata_is_refused() {
    let base = serve(pointing_server(
        Some("https://169.254.169.254/latest/meta-data/iam"),
        json!({}),
    ))
    .await;
    let err = discover(RemoteGuard::TEST_LOOPBACK, &format!("{base}/mcp")).await;
    assert!(err.contains("point to"), "{err}");
    assert!(err.contains("cloud metadata"), "{err}");
}

#[tokio::test]
async fn a_401_pointing_at_another_private_host_is_refused() {
    // The server is 127.0.0.1: a private address on another host is the
    // server's word, not the person's choice
    let base = serve(pointing_server(
        Some("https://10.0.0.5/.well-known/oauth-protected-resource"),
        json!({}),
    ))
    .await;
    let err = discover(RemoteGuard::TEST_LOOPBACK, &format!("{base}/mcp")).await;
    assert!(err.contains("point to"), "{err}");
    assert!(err.contains("private network"), "{err}");
}

#[tokio::test]
async fn sign_in_endpoints_inside_the_network_are_refused() {
    let endpoints = [
        ("authorization_endpoint", "https://10.0.0.5/authorize"),
        ("token_endpoint", "http://localhost:8080/token"),
        ("registration_endpoint", "https://[fe80::1]/register"),
        ("token_endpoint", "http://auth.example.com/token"),
    ];
    for (field, bad) in endpoints {
        let mut doc = json!({
            "authorization_endpoint": "https://93.184.216.34/authorize",
            "token_endpoint": "https://93.184.216.34/token",
            "registration_endpoint": "https://93.184.216.34/register",
            "code_challenge_methods_supported": ["S256"],
        });
        doc[field] = json!(bad);
        // No resource metadata: the server's own origin is the issuer
        let base = serve(pointing_server(None, doc)).await;
        let err = discover(RemoteGuard::TEST_LOOPBACK, &format!("{base}/mcp")).await;
        assert!(err.contains("can't be used"), "{field} {bad}: {err}");
        assert!(err.contains(bad), "{field} {bad}: {err}");
    }
}

#[tokio::test]
async fn discovery_follows_no_redirect() {
    let hits = Arc::new(Mutex::new(0));
    let counted = hits.clone();
    let trap = serve(Router::new().route(
        "/prm",
        get(move || {
            *counted.lock().unwrap() += 1;
            async { Json(json!({"authorization_servers": []})) }
        }),
    ))
    .await;
    // Its resource metadata redirects elsewhere, as an https server
    // redirecting to http or to an internal address would
    let base = serve(
        Router::new()
            .route(
                "/mcp",
                post(|| async {
                    let mut headers = HeaderMap::new();
                    headers.insert("www-authenticate", "Bearer".parse().unwrap());
                    (StatusCode::UNAUTHORIZED, headers).into_response()
                }),
            )
            .route(
                "/.well-known/oauth-protected-resource/mcp",
                get(move || {
                    let to = format!("{trap}/prm");
                    async move { axum::response::Redirect::temporary(&to) }
                }),
            ),
    )
    .await;
    let err = discover(RemoteGuard::TEST_LOOPBACK, &format!("{base}/mcp")).await;
    assert!(err.contains("publishes no sign-in details"), "{err}");
    assert_eq!(*hits.lock().unwrap(), 0, "the redirect was followed");
}

#[tokio::test]
async fn the_token_refreshes_on_the_host_for_the_server_as_resource() {
    let seen: Seen = Arc::default();
    let (listener, base) = listen().await;
    let router = auth_server(base.clone(), seen.clone(), true);
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let secrets = Secrets::in_memory();
    assert!(matches!(
        access_token("tickets", &secrets).await,
        Err(TokenError::NeedsSignIn(_))
    ));
    let registration = Registration {
        authorize_url: format!("{base}/authorize"),
        token_url: format!("{base}/token"),
        client_id: "nandi-client-1".into(),
        client_secret: None,
        scopes: vec!["tickets:read".into()],
        resource: format!("{base}/mcp"),
    };
    secrets
        .set(
            &client_entry("tickets"),
            &serde_json::to_string(&registration).unwrap(),
        )
        .unwrap();
    // An expired token with a refresh token
    secrets
        .set(
            &oauth_entry("tickets"),
            &json!({"access_token": "old", "refresh_token": "r1", "expires_at": 1}).to_string(),
        )
        .unwrap();
    assert!(signed_in("tickets", &secrets));
    assert_eq!(
        access_token_with(RemoteGuard::TEST_LOOPBACK, "tickets", &secrets)
            .await
            .unwrap(),
        "fresh-access"
    );
    let form = seen.lock().unwrap()[0].clone();
    assert_eq!(form["grant_type"], "refresh_token");
    assert_eq!(form["resource"], format!("{base}/mcp"), "RFC 8707 resource");
    forget("tickets", &secrets).unwrap();
    assert!(!signed_in("tickets", &secrets));
}

#[tokio::test]
async fn a_refresh_never_goes_to_cloud_metadata() {
    // A stored token address is checked again before the refresh token is
    // sent: no request reaches it
    let secrets = Secrets::in_memory();
    let registration = Registration {
        authorize_url: "https://mcp.example.com/authorize".into(),
        token_url: "https://169.254.169.254/token".into(),
        client_id: "nandi-client-1".into(),
        client_secret: None,
        scopes: vec![],
        resource: "https://93.184.216.34/mcp".into(),
    };
    secrets
        .set(
            &client_entry("tickets"),
            &serde_json::to_string(&registration).unwrap(),
        )
        .unwrap();
    secrets
        .set(
            &oauth_entry("tickets"),
            &json!({"access_token": "old", "refresh_token": "r1", "expires_at": 1}).to_string(),
        )
        .unwrap();
    match access_token("tickets", &secrets).await {
        Err(TokenError::NeedsSignIn(reason)) => {
            assert!(reason.contains("cloud metadata"), "{reason}")
        }
        other => panic!("{:?}", other.map(|_| "a token")),
    }
}

#[tokio::test]
async fn a_valid_token_is_used_without_reaching_the_token_address() {
    // Nothing is resolved or checked until a refresh is due: a token
    // address that would be refused doesn't stop a valid token
    let secrets = Secrets::in_memory();
    let registration = Registration {
        authorize_url: "https://mcp.example.com/authorize".into(),
        token_url: "https://169.254.169.254/token".into(),
        client_id: "nandi-client-1".into(),
        client_secret: None,
        scopes: vec![],
        resource: "https://93.184.216.34/mcp".into(),
    };
    secrets
        .set(
            &client_entry("tickets"),
            &serde_json::to_string(&registration).unwrap(),
        )
        .unwrap();
    secrets
        .set(
            &oauth_entry("tickets"),
            &json!({"access_token": "still-good", "refresh_token": "r1"}).to_string(),
        )
        .unwrap();
    assert_eq!(
        access_token("tickets", &secrets).await.unwrap(),
        "still-good"
    );
}

#[test]
fn the_oauth_token_never_reaches_a_container() {
    // An HTTP server signs in with OAuth: its declaration has no command
    // or image, so it never runs in a container; the token is a keyring
    // reference read by Nandi's own MCP client on the host
    let http = ConnectorPackage::parse(
        "tickets",
        "---\nname: Tickets\ndescription: d\nversion: 0.1.0\nurl: https://mcp.tickets.example/mcp\nauth: oauth\nhosts: [mcp.tickets.example]\ntools: []\nreads: []\nwrites: []\nsource: local\n---\n",
    )
    .unwrap()
    .declaration(None);
    assert!(!http.config.contains_key("command") && !http.config.contains_key("image"));
    assert_eq!(
        http.secret_refs["oauth"].as_str(),
        "nandi.connector.tickets.oauth"
    );
    // A stdio server never gets an OAuth reference, so none of its
    // container's variables can carry one
    let stdio = ConnectorPackage::parse(
        "local-tool",
        "---\nname: Tool\ndescription: d\nversion: 0.1.0\nrun: npx -y tool@1.0.0\nauth: oauth\nhosts: []\ntools: []\nreads: []\nwrites: []\nsource: local\n---\n",
    )
    .unwrap()
    .declaration(None);
    assert!(
        stdio.secret_refs.is_empty(),
        "{:?}",
        stdio.secret_refs.keys()
    );
}
