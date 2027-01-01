//! An agent's browser reaching the agent's OWN open ports through the egress
//! proxy (`services::agent_ports`: a published `127.0.0.1:<host port>`).
//!
//! The browser sends loopback through the proxy (`<-loopback>`), so the proxy
//! is where an agent's own dashboard (Dash, Streamlit, Gradio, a dev
//! server) is reached, and only for that agent:
//!
//! | Browser sends                    | Here                                                          |
//! | -------------------------------- | ------------------------------------------------------------- |
//! | `GET/POST/...` of the own port   | fetched with the same method, body (20 MB at most) and headers, minus hop-by-hop headers and `Cookie` ([`forward`]) |
//! | `CONNECT 127.0.0.1:<own port>`   | a byte tunnel, for WebSockets (`ws://` goes through CONNECT) ([`connect`]) |
//! | anything else on loopback        | refused as before                                             |
//!
//! The reply is streamed, capped at 20 MB (an event stream has no cap),
//! loses `Set-Cookie` and gains `nosniff`, no referrer and no framing. What
//! the page then loads from elsewhere goes through the agent's allowed
//! sites and cards as any page's does.

use std::time::Duration;

use axum::body::Body;
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use hyper_util::rt::TokioIo;
use tokio::net::TcpStream;

use super::{tunnel, ProxyContext};
use crate::services::domain::net_guard;

/// Largest request body and (non-streaming) reply
pub const MAX_BYTES: usize = 20 * 1024 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// Headers that belong to one hop, never passed on
const HOP_BY_HOP: &[&str] = &[
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

fn is_loopback_host(host: Option<&str>) -> bool {
    host.is_some_and(net_guard::is_loopback_name)
}

fn hop_by_hop(name: &HeaderName) -> bool {
    HOP_BY_HOP.contains(&name.as_str())
}

/// The request's headers for the agent's server: no hop-by-hop headers, no
/// `Host` or `Content-Length` (rebuilt), no `Cookie` (cookies for
/// 127.0.0.1 would come from other local services, as cookies ignore ports)
pub fn request_headers(headers: &HeaderMap) -> HeaderMap {
    headers
        .iter()
        .filter(|(name, _)| {
            !hop_by_hop(name)
                && !matches!(
                    name.as_str(),
                    "host" | "content-length" | "cookie" | "expect"
                )
        })
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}

/// The agent server's reply headers: no hop-by-hop headers, no
/// `Set-Cookie`, no length (streamed), plus the safe defaults. The page's
/// own policy, if it sends one, stays.
pub fn response_headers(headers: &HeaderMap) -> HeaderMap {
    let mut out: HeaderMap = headers
        .iter()
        .filter(|(name, _)| {
            !hop_by_hop(name) && !matches!(name.as_str(), "set-cookie" | "content-length")
        })
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    for (name, value) in [
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::X_FRAME_OPTIONS, "DENY"),
    ] {
        out.insert(name, HeaderValue::from_static(value));
    }
    out
}

/// Sends `method url` to the agent's server and streams the reply back
pub async fn forward(method: Method, url: &str, headers: &HeaderMap, body: Vec<u8>) -> Response {
    let unavailable = || {
        Response::builder()
            .status(StatusCode::BAD_GATEWAY)
            .body(Body::from("The agent's port didn't answer"))
            .unwrap_or_default()
    };
    let Ok(client) = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(CONNECT_TIMEOUT)
        .build()
    else {
        return unavailable();
    };
    let Ok(reply) = client
        .request(method, url)
        .headers(request_headers(headers))
        .body(body)
        .send()
        .await
    else {
        return unavailable();
    };
    let streaming = reply
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|t| t.starts_with("text/event-stream"));
    let status = reply.status();
    let headers = response_headers(reply.headers());
    let mut sent = 0usize;
    let stream = reply.bytes_stream().take_while(move |chunk| {
        let more = match chunk {
            Ok(bytes) => {
                sent += bytes.len();
                streaming || sent <= MAX_BYTES
            }
            Err(_) => false,
        };
        std::future::ready(more)
    });
    let mut response = Response::new(Body::from_stream(stream));
    *response.status_mut() = status;
    *response.headers_mut() = headers;
    response
}

/// `request` as an agent's own-port request: the identity's agent, and the
/// plain URL on 127.0.0.1 (never `localhost`, which a hosts file could move)
fn own_url(context: &ProxyContext, request: &Request<Body>) -> Option<(String, String)> {
    let identity = tunnel::proxy_token(request.headers())
        .and_then(|token| context.tokens.agent_for(&token))?;
    let agent = crate::services::pilots::browser::agent_of_identity(&identity)
        .unwrap_or(&identity)
        .to_string();
    let uri = request.uri();
    let port = uri.port_u16()?;
    if !is_loopback_host(uri.host()) {
        return None;
    }
    crate::services::agent_ports::own_port(&agent, &format!("http://127.0.0.1:{port}/")).then(
        || {
            let path = uri.path_and_query().map_or("/", |p| p.as_str());
            (agent, format!("http://127.0.0.1:{port}{path}"))
        },
    )
}

/// A plain http request of the agent's own port: forwarded, any method.
/// `Err`: not one (the request is handed back).
#[allow(clippy::result_large_err)]
pub async fn plain(
    context: &ProxyContext,
    request: Request<Body>,
) -> Result<Response, Request<Body>> {
    if request.method() == Method::CONNECT || request.uri().scheme().is_none() {
        return Err(request);
    }
    let Some((_, url)) = own_url(context, &request) else {
        return Err(request);
    };
    let (parts, body) = request.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, MAX_BYTES).await else {
        return Ok(StatusCode::PAYLOAD_TOO_LARGE.into_response());
    };
    Ok(forward(parts.method, &url, &parts.headers, bytes.to_vec()).await)
}

/// `CONNECT 127.0.0.1:<own port>` (a WebSocket): a byte tunnel to the
/// agent's port. `Err`: not one, so the normal tunnel (which refuses
/// loopback) decides.
#[allow(clippy::result_large_err)]
pub async fn connect(
    context: &ProxyContext,
    mut request: Request<Body>,
) -> Result<Response, Request<Body>> {
    if request.method() != Method::CONNECT {
        return Err(request);
    }
    let Some(authority) = request.uri().authority().cloned() else {
        return Err(request);
    };
    let Some(port) = authority.port_u16() else {
        return Err(request);
    };
    // `own_url` reads host and port from the URI: CONNECT carries only them
    let Some(_) = own_url(context, &request).filter(|_| is_loopback_host(Some(authority.host())))
    else {
        return Err(request);
    };
    let upstream = match tokio::time::timeout(
        CONNECT_TIMEOUT,
        TcpStream::connect(("127.0.0.1", port)),
    )
    .await
    {
        Ok(Ok(stream)) => stream,
        _ => return Ok(StatusCode::BAD_GATEWAY.into_response()),
    };
    let upgrade = hyper::upgrade::on(&mut request);
    tokio::spawn(async move {
        let mut upstream = upstream;
        if let Ok(upgraded) = upgrade.await {
            let mut client = TokioIo::new(upgraded);
            let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
        }
    });
    Ok(StatusCode::OK.into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::{get, post};

    async fn serve_app() -> u16 {
        let app = axum::Router::new()
            .route("/echo", post(|body: String| async move { body }))
            .route(
                "/cookie",
                get(|| async {
                    (
                        [(header::SET_COOKIE, "s=1"), (header::CONNECTION, "close")],
                        "hi",
                    )
                }),
            )
            .route(
                "/cookie-in",
                get(|headers: HeaderMap| async move {
                    headers.contains_key(header::COOKIE).to_string()
                }),
            );
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        port
    }

    async fn text(response: Response) -> String {
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[tokio::test]
    async fn a_post_reaches_the_agent_s_server_with_its_body() {
        let port = serve_app().await;
        let response = forward(
            Method::POST,
            &format!("http://127.0.0.1:{port}/echo"),
            &HeaderMap::new(),
            b"{\"callback\":1}".to_vec(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(text(response).await, "{\"callback\":1}");
    }

    #[tokio::test]
    async fn the_reply_loses_cookies_and_gains_safe_headers() {
        let port = serve_app().await;
        let response = forward(
            Method::GET,
            &format!("http://127.0.0.1:{port}/cookie"),
            &HeaderMap::new(),
            Vec::new(),
        )
        .await;
        let headers = response.headers();
        assert!(!headers.contains_key(header::SET_COOKIE));
        assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(headers[header::REFERRER_POLICY], "no-referrer");
        assert_eq!(headers[header::X_FRAME_OPTIONS], "DENY");
    }

    #[tokio::test]
    async fn the_request_carries_no_cookie() {
        let port = serve_app().await;
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, HeaderValue::from_static("other=service"));
        headers.insert(
            header::PROXY_AUTHORIZATION,
            HeaderValue::from_static("Bearer x"),
        );
        let response = forward(
            Method::GET,
            &format!("http://127.0.0.1:{port}/cookie-in"),
            &headers,
            Vec::new(),
        )
        .await;
        assert_eq!(text(response).await, "false");
        let kept = request_headers(&headers);
        assert!(kept.is_empty());
    }

    #[tokio::test]
    async fn a_dead_port_is_a_calm_502() {
        let response = forward(
            Method::GET,
            "http://127.0.0.1:1/",
            &HeaderMap::new(),
            Vec::new(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    }

    #[test]
    fn hop_by_hop_headers_are_not_passed_on() {
        let mut headers = HeaderMap::new();
        for name in ["connection", "upgrade", "te", "keep-alive", "x-keep"] {
            headers.insert(HeaderName::from_static(name), HeaderValue::from_static("1"));
        }
        let kept = request_headers(&headers);
        assert_eq!(kept.len(), 1);
        assert!(kept.contains_key("x-keep"));
    }
}
