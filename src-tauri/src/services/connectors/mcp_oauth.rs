//! OAuth sign-in for HTTP MCP servers, as the MCP authorization spec has
//! it: the server's 401 names its protected resource metadata (RFC 9728),
//! that names the authorization server, whose metadata (RFC 8414) gives
//! the endpoints; Nandi registers itself when the server offers dynamic
//! client registration (RFC 7591) and signs in with PKCE on the shared
//! browser flow (`auth/oauth.rs`), asking for the server as the resource
//! (RFC 8707).
//!
//! Where the token lives: the keyring (`nandi.connector.<id>.oauth`),
//! with the client registration beside it (`….oauth-client`). The MCP
//! client for an HTTP server runs in Nandi on the host and sends the
//! token itself, refreshing it when it expires ([`access_token`]). No
//! container ever holds it: agents reach the server's tools only through
//! Nandi's tool calls.

use serde::{Deserialize, Serialize};

use super::remote::RemoteGuard;
use crate::services::auth::oauth::{self, LoopbackRedirect, OAuthProvider, TokenError};
use crate::services::domain::connector_package::oauth_entry;
use crate::services::domain::net_guard::{self, Reach};
use crate::services::secrets::Secrets;

/// The keyring entry of the client Nandi registered with the server
pub fn client_entry(id: &str) -> String {
    format!("nandi.connector.{}.oauth-client", id.to_ascii_lowercase())
}

/// What a sign-in needs to renew itself. Not a secret except
/// `client_secret`, but kept with the token in the keyring all the same.
/// No `Debug`
#[derive(Clone, Serialize, Deserialize)]
pub struct Registration {
    pub authorize_url: String,
    pub token_url: String,
    pub client_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<String>,
    #[serde(default)]
    pub scopes: Vec<String>,
    /// The MCP server, as the resource tokens are for
    pub resource: String,
}

impl Registration {
    pub fn provider(&self, id: &str, redirect: LoopbackRedirect) -> OAuthProvider {
        let resource = ("resource".to_string(), self.resource.clone());
        OAuthProvider {
            id: format!("mcp:{id}"),
            name: id.to_string(),
            authorize_url: Some(self.authorize_url.clone()),
            token_url: self.token_url.clone(),
            device_url: None,
            client_id: Some(self.client_id.clone()),
            client_secret: self.client_secret.clone(),
            scopes: self.scopes.clone(),
            auth_params: vec![resource.clone()],
            token_params: vec![resource],
            redirect,
        }
    }
}

/// A usable access token for connector `id`: the stored one while it's
/// valid, else one renewed with the refresh token. Runs on the host only
pub async fn access_token(id: &str, secrets: &Secrets) -> Result<String, TokenError> {
    access_token_with(RemoteGuard::CHECKED, id, secrets).await
}

/// The refresh goes to the stored token address through `guard`, as
/// discovery did: pinned to its checked addresses, no redirects
async fn access_token_with(
    guard: RemoteGuard,
    id: &str,
    secrets: &Secrets,
) -> Result<String, TokenError> {
    let registration = load(id, secrets).ok_or_else(|| {
        TokenError::NeedsSignIn("Not signed in: sign in from Library › Connectors".into())
    })?;
    let entry = oauth_entry(id);
    // A valid token needs no network: the token address is checked only
    // when it's reached
    if let Some(token) = oauth::stored_access_token(&entry, secrets) {
        return Ok(token);
    }
    let provider = registration.provider(id, LoopbackRedirect::CALLBACK);
    let sites = SignInSites::new(guard, &registration.resource)
        .await
        .map_err(TokenError::Unavailable)?;
    let http = sites
        .client(&registration.token_url)
        .await
        .map_err(|e| TokenError::NeedsSignIn(format!("The sign-in can't be renewed: {e}")))?;
    oauth::fresh_access_token_with(&entry, &provider, secrets, &http).await
}

fn load(id: &str, secrets: &Secrets) -> Option<Registration> {
    let raw = secrets.get(&client_entry(id)).ok().flatten()?;
    serde_json::from_str(&raw).ok()
}

/// Whether connector `id` holds a sign-in (one that may still renew)
pub fn signed_in(id: &str, secrets: &Secrets) -> bool {
    load(id, secrets).is_some()
        && secrets
            .get(&oauth_entry(id))
            .ok()
            .flatten()
            .is_some_and(|t| !t.is_empty())
}

/// Forgets the sign-in (removing the connector, or signing out)
pub fn forget(id: &str, secrets: &Secrets) -> Result<(), String> {
    secrets.delete(&oauth_entry(id))?;
    secrets.delete(&client_entry(id))
}

// ---------------------------------------------------------------------------
// Discovery
// ---------------------------------------------------------------------------

/// `resource_metadata="…"` and `scope="…"` from a `WWW-Authenticate: Bearer` header
pub fn parse_www_authenticate(header: &str) -> (Option<String>, Option<String>) {
    let mut metadata = None;
    let mut scope = None;
    let rest = header.trim();
    let rest = rest
        .strip_prefix("Bearer")
        .or_else(|| rest.strip_prefix("bearer"))
        .unwrap_or(rest);
    for part in split_params(rest) {
        let Some((key, value)) = part.split_once('=') else {
            continue;
        };
        let value = value.trim().trim_matches('"').to_string();
        match key.trim().to_ascii_lowercase().as_str() {
            "resource_metadata" => metadata = Some(value),
            "scope" => scope = Some(value),
            _ => {}
        }
    }
    (metadata, scope)
}

/// Splits `a="x, y", b=z` on commas outside quotes
fn split_params(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    for c in text.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                current.push(c);
            }
            ',' if !quoted => parts.push(std::mem::take(&mut current)),
            c => current.push(c),
        }
    }
    parts.push(current);
    parts
}

/// The well-known addresses for `issuer`'s metadata: RFC 8414 with the
/// path after the well-known part, then OpenID Connect's
pub fn metadata_urls(issuer: &str) -> Vec<String> {
    let Ok(url) = reqwest::Url::parse(issuer) else {
        return Vec::new();
    };
    let origin = url.origin().ascii_serialization();
    let path = url.path().trim_end_matches('/');
    if path.is_empty() {
        vec![
            format!("{origin}/.well-known/oauth-authorization-server"),
            format!("{origin}/.well-known/openid-configuration"),
        ]
    } else {
        vec![
            format!("{origin}/.well-known/oauth-authorization-server{path}"),
            format!("{origin}/.well-known/openid-configuration{path}"),
            format!("{origin}{path}/.well-known/openid-configuration"),
        ]
    }
}

/// The protected resource metadata addresses to try for `server`, when the
/// 401 didn't name one
fn resource_metadata_urls(server: &reqwest::Url) -> Vec<String> {
    let origin = server.origin().ascii_serialization();
    let path = server.path().trim_end_matches('/');
    let mut urls = Vec::new();
    if !path.is_empty() {
        urls.push(format!(
            "{origin}/.well-known/oauth-protected-resource{path}"
        ));
    }
    urls.push(format!("{origin}/.well-known/oauth-protected-resource"));
    urls
}

#[derive(Deserialize)]
struct ResourceMetadata {
    #[serde(default)]
    authorization_servers: Vec<String>,
    #[serde(default)]
    scopes_supported: Vec<String>,
}

#[derive(Deserialize)]
struct ServerMetadata {
    authorization_endpoint: Option<String>,
    token_endpoint: Option<String>,
    registration_endpoint: Option<String>,
    #[serde(default)]
    code_challenge_methods_supported: Vec<String>,
}

#[derive(Deserialize)]
struct RegisteredClient {
    client_id: String,
    #[serde(default)]
    client_secret: Option<String>,
}

/// The addresses one sign-in reaches: the server the person chose, which
/// may be on their private network, and the addresses its answers name,
/// which may be private only on the server's own host (`remote.rs`)
struct SignInSites {
    guard: RemoteGuard,
    server: reqwest::Url,
}

impl SignInSites {
    async fn new(guard: RemoteGuard, server: &str) -> Result<Self, String> {
        let (server, _) = guard.check(server, Reach::PrivateNetwork).await?;
        Ok(Self { guard, server })
    }

    fn reach(&self, url: &str) -> Reach {
        net_guard::answer_reach(&self.server, url)
    }

    async fn check(&self, url: &str) -> Result<(), String> {
        self.guard.check(url, self.reach(url)).await.map(|_| ())
    }

    /// A client for `url` once it passes: pinned to its checked addresses
    /// and following no redirects
    async fn client(&self, url: &str) -> Result<reqwest::Client, String> {
        self.guard
            .builder(url, self.reach(url))
            .await?
            .user_agent(concat!("nandi/", env!("CARGO_PKG_VERSION")))
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .map_err(|e| e.to_string())
    }

    /// `url`'s JSON, or `None` when it isn't there. A redirect counts as
    /// not there
    async fn get_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Option<T> {
        let response = self
            .client(url)
            .await
            .ok()?
            .get(url)
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await
            .ok()?;
        if !response.status().is_success() {
            return None;
        }
        response.json().await.ok()
    }
}

/// Asks the MCP server without a token: its 401 says where to sign in
async fn challenge(
    sites: &SignInSites,
    server: &str,
) -> Result<(Option<String>, Option<String>), String> {
    let response = sites
        .client(server)
        .await?
        .post(server)
        .header(
            reqwest::header::ACCEPT,
            "application/json, text/event-stream",
        )
        .json(&serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"protocolVersion": "2025-06-18", "capabilities": {},
                       "clientInfo": {"name": "Nandi", "version": env!("CARGO_PKG_VERSION")}}
        }))
        .send()
        .await
        .map_err(|e| format!("Couldn't reach the server: {}", e.without_url()))?;
    if response.status() != reqwest::StatusCode::UNAUTHORIZED {
        return Err(format!(
            "The server didn't ask for a sign-in (it answered {})",
            response.status()
        ));
    }
    Ok(response
        .headers()
        .get(reqwest::header::WWW_AUTHENTICATE)
        .and_then(|h| h.to_str().ok())
        .map(parse_www_authenticate)
        .unwrap_or((None, None)))
}

/// Finds where `server` signs in and registers Nandi there, for a browser
/// coming back to `redirect_uri`
pub async fn discover_and_register(
    server: &str,
    redirect_uri: &str,
) -> Result<Registration, String> {
    discover_and_register_with(RemoteGuard::CHECKED, server, redirect_uri).await
}

/// Every address discovery reaches or hands on (the server, its resource
/// metadata, the authorization server and its endpoints) passes `guard`:
/// the server within the person's private network, what its answers name
/// on the internet unless it's the server's own host
async fn discover_and_register_with(
    guard: RemoteGuard,
    server: &str,
    redirect_uri: &str,
) -> Result<Registration, String> {
    let sites = SignInSites::new(guard, server).await?;
    let server_url = sites.server.clone();
    let (named, challenge_scope) = challenge(&sites, server).await?;
    // The 401 is the server's word: where it points must pass too
    if let Some(named) = &named {
        sites
            .check(named)
            .await
            .map_err(|e| format!("The server's sign-in details point to {named}: {e}"))?;
    }
    let mut candidates: Vec<String> = named.into_iter().collect();
    candidates.extend(resource_metadata_urls(&server_url));
    let mut resource: Option<ResourceMetadata> = None;
    for url in &candidates {
        if let Some(found) = sites.get_json::<ResourceMetadata>(url).await {
            resource = Some(found);
            break;
        }
    }
    // Servers on the 2025-03-26 spec have no resource metadata: their own
    // origin is the authorization server
    let issuer = resource
        .as_ref()
        .and_then(|r| r.authorization_servers.first().cloned())
        .unwrap_or_else(|| server_url.origin().ascii_serialization());
    sites
        .check(&issuer)
        .await
        .map_err(|e| format!("The sign-in server {issuer} can't be used: {e}"))?;
    let mut metadata = None;
    for url in metadata_urls(&issuer) {
        if let Some(found) = sites.get_json::<ServerMetadata>(&url).await {
            metadata = Some(found);
            break;
        }
    }
    let metadata = metadata.ok_or_else(|| {
        format!("{issuer} publishes no sign-in details (OAuth authorization server metadata)")
    })?;
    if !metadata.code_challenge_methods_supported.is_empty()
        && !metadata
            .code_challenge_methods_supported
            .iter()
            .any(|m| m == "S256")
    {
        return Err(
            "The server's sign-in doesn't support PKCE (S256), which Nandi requires".into(),
        );
    }
    let authorize_url = metadata
        .authorization_endpoint
        .ok_or("The server's sign-in has no authorization endpoint")?;
    let token_url = metadata
        .token_endpoint
        .ok_or("The server's sign-in has no token endpoint")?;
    let registration_endpoint = metadata.registration_endpoint.ok_or(
        "The server doesn't let apps register themselves (dynamic client registration), so Nandi can't sign in to it yet",
    )?;
    for endpoint in [&authorize_url, &token_url, &registration_endpoint] {
        sites
            .check(endpoint)
            .await
            .map_err(|e| format!("The sign-in address {endpoint} can't be used: {e}"))?;
    }
    let scopes: Vec<String> = match challenge_scope {
        Some(scope) => scope.split_whitespace().map(str::to_string).collect(),
        None => resource.map(|r| r.scopes_supported).unwrap_or_default(),
    };
    let response = sites
        .client(&registration_endpoint)
        .await?
        .post(&registration_endpoint)
        .json(&serde_json::json!({
            "client_name": "Nandi",
            "redirect_uris": [redirect_uri],
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none",
            "scope": scopes.join(" "),
        }))
        .send()
        .await
        .map_err(|e| format!("Couldn't register with the server: {}", e.without_url()))?;
    if !response.status().is_success() {
        return Err(format!(
            "The server refused Nandi's registration ({})",
            response.status()
        ));
    }
    let registered: RegisteredClient = response
        .json()
        .await
        .map_err(|_| "The server's registration answer wasn't understood".to_string())?;
    Ok(Registration {
        authorize_url,
        token_url,
        client_id: registered.client_id,
        client_secret: registered.client_secret,
        scopes,
        resource: server.to_string(),
    })
}

/// Starts connector `id`'s sign-in: discovery, registration, then the
/// browser (PKCE). Show `verificationUri`, then poll [`finish`]
pub async fn start(
    flows: &oauth::OAuthFlows,
    id: &str,
    server: &str,
    secrets: &Secrets,
) -> Result<oauth::DeviceFlowState, String> {
    let port = free_port().await?;
    let redirect = LoopbackRedirect::CALLBACK.on_port(port);
    let registration = discover_and_register(server, &redirect.uri(port)).await?;
    // The browser's code goes to the token address discovery checked:
    // pinned to its checked addresses, no redirects
    let http = SignInSites::new(RemoteGuard::CHECKED, server)
        .await?
        .client(&registration.token_url)
        .await?;
    let json = serde_json::to_string(&registration).map_err(|e| e.to_string())?;
    secrets.set(&client_entry(id), &json)?;
    flows
        .start_with(
            &oauth_entry(id),
            registration.provider(id, redirect),
            secrets.clone(),
            http,
        )
        .await
}

/// Checks once; `true` once the token is in the keyring
pub async fn finish(
    flows: &oauth::OAuthFlows,
    id: &str,
    secrets: &Secrets,
) -> Result<bool, String> {
    flows.poll(&oauth_entry(id), secrets).await
}

/// A loopback port to register the redirect on
async fn free_port() -> Result<u16, String> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("Couldn't start the sign-in redirect server: {e}"))?;
    listener
        .local_addr()
        .map(|a| a.port())
        .map_err(|e| e.to_string())
}

#[cfg(test)]
#[path = "mcp_oauth_tests.rs"]
mod tests;
