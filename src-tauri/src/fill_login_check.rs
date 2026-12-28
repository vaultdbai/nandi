//! `browser_fill_login` in the real browser (ignored: it needs Node.js,
//! `@playwright/mcp` and Chrome or Edge, and opens a window, like
//! `browser_launch_check`):
//!
//! ```text
//! cd src-tauri
//! cargo test --lib fill_login_check -- --ignored --nocapture
//! ```
//!
//! A tiny sign-in page on this computer (`https://127.0.0.1:<port>/`, a
//! self-signed certificate the test's browser accepts), the visible
//! browser pilot opening it through the egress proxy, then:
//!
//! - the tool itself, for a saved site that isn't this page: refused by the
//!   Lock box's site rule, nothing typed;
//! - the fill with an origin the page isn't on: nothing typed;
//! - the fill on the page's own origin, then a snapshot (also one asked to
//!   go to a file): the password reads as `[LOCK_BOX_PASSWORD]`, the
//!   username shows, and so in the snapshot file a click saves;
//!   `browser_find` is refused;
//! - "Show password": a screenshot (of the page or one element) is
//!   refused while the page shows it, taken once it's hidden again;
//! - then Enter: the page's server gets the username and password exactly.
//!
//! The site rule (https, port 443, the saved site's exact name) can't be
//! met by a local page, so the fill on the page is driven with the
//! function `browser_fill_login` runs after the Lock box said yes
//! (`browser::fill_page`). The rule and the yes are tested in
//! `lock_box::sign_in_tests`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::routing::{get, post};
use axum::{Form, Router};
use serde_json::json;
use zeroize::Zeroizing;

use crate::offline_suite::boot;
use crate::services::domain::EntityKind;
use crate::services::pilots::fill_login::{Filled, Login};
use crate::services::pilots::{self, browser, catalog, tools};
use crate::services::relay::BuiltInRelay;
use crate::services::AppState;

const AGENT: &str = "sign-in-check";
const USERNAME: &str = "ada@example.com";
const PASSWORD: &str = "fill-check pw \"quoted\" 5c1e";

const PAGE: &str = r#"<!doctype html>
<html><head><title>Sign in</title></head><body>
<h1>Sign in</h1>
<form method="post" action="/login">
  <label>Email <input name="username" type="email" autocomplete="username"></label>
  <label>Password <input name="password" type="password" autocomplete="current-password"></label>
  <button type="button" onclick="const p = document.getElementsByName('password')[0]; p.type = p.type === 'password' ? 'text' : 'password'">Show password</button>
  <button type="submit">Sign in</button>
</form>
</body></html>"#;

type Seen = Arc<Mutex<Option<(String, String)>>>;

/// A TLS listener on 127.0.0.1 with a self-signed certificate for `names`
/// (`web_search`'s tests use it too)
pub(crate) struct TlsListener {
    tcp: tokio::net::TcpListener,
    tls: tokio_rustls::TlsAcceptor,
    /// The certificate, DER, for a client to trust
    pub(crate) cert: Vec<u8>,
}

impl TlsListener {
    pub(crate) async fn bind(names: &[&str]) -> Self {
        let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
        let made = rcgen::generate_simple_self_signed(names).unwrap();
        let key = rustls_pki_types::PrivateKeyDer::Pkcs8(
            rustls_pki_types::PrivatePkcs8KeyDer::from(made.key_pair.serialize_der()),
        );
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![made.cert.der().clone()], key)
        .unwrap();
        Self {
            tcp: tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(),
            tls: tokio_rustls::TlsAcceptor::from(Arc::new(config)),
            cert: made.cert.der().to_vec(),
        }
    }
}

impl axum::serve::Listener for TlsListener {
    type Io = tokio_rustls::server::TlsStream<tokio::net::TcpStream>;
    type Addr = std::net::SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            let Ok((tcp, addr)) = self.tcp.accept().await else {
                continue;
            };
            if let Ok(tls) = self.tls.accept(tcp).await {
                return (tls, addr);
            }
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        self.tcp.local_addr()
    }
}

/// The sign-in page, over https, and what its form sent
async fn sign_in_server() -> (u16, Seen) {
    let seen: Seen = Arc::default();
    let kept = seen.clone();
    let app = Router::new()
        .route("/", get(|| async { axum::response::Html(PAGE) }))
        .route(
            "/login",
            post(
                move |Form(form): Form<std::collections::HashMap<String, String>>| {
                    let kept = kept.clone();
                    async move {
                        *kept.lock().unwrap() = Some((
                            form.get("username").cloned().unwrap_or_default(),
                            form.get("password").cloned().unwrap_or_default(),
                        ));
                        axum::response::Html("<h1>Signed in</h1>")
                    }
                },
            ),
        );
    let listener = TlsListener::bind(&["127.0.0.1"]).await;
    let port = axum::serve::Listener::local_addr(&listener).unwrap().port();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (port, seen)
}

async fn add_agent(state: &AppState, port: u16) {
    let skill = format!(
        "---\nname: Sign-in check\npilots:\n  - id: browser\n    allow: [interact, submit]\nnetwork:\n  allow:\n    - host: 127.0.0.1:{port}\n---\nSign in.\n"
    );
    let path = state.store().layout().agent_md_path(AGENT);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, skill).unwrap();
    state.store().commit(EntityKind::Agent, AGENT).unwrap();
    let pilot = catalog::find(browser::BROWSER).unwrap();
    for capability in &pilot.capabilities {
        pilots::grant(state.db(), AGENT, &pilot, capability)
            .await
            .unwrap();
    }
}

/// The ref of the first snapshot line naming `element` (`[ref=e8]`)
fn ref_of(snapshot: &str, element: &str) -> String {
    let line = snapshot
        .lines()
        .find(|line| line.contains(element))
        .unwrap_or_else(|| panic!("no {element} in {snapshot}"));
    let start = line.find("[ref=").expect("a ref") + "[ref=".len();
    line[start..]
        .split(']')
        .next()
        .unwrap_or_default()
        .to_string()
}

fn login() -> Login {
    Login {
        username: Zeroizing::new(USERNAME.into()),
        password: Zeroizing::new(PASSWORD.into()),
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "launches the real browser pilot (Node.js, @playwright/mcp, Chrome or Edge)"]
async fn the_browser_fills_a_sign_in_page_and_the_site_gets_the_login() {
    let watching = crate::test_log::watch();
    browser::TRUST_ANY_CERTIFICATE.store(true, std::sync::atomic::Ordering::Relaxed);
    let (state, _router) = boot(BuiltInRelay::new(None, None));
    crate::services::egress::start_server(&state);
    let (port, seen) = sign_in_server().await;
    add_agent(&state, port).await;
    let agent = state.store().agent(AGENT).unwrap();
    // Found installed and turned on by this first use, as a run's step does
    let offered = tools::for_agent(state.bus(), &agent).await;
    assert!(
        offered
            .tools
            .iter()
            .any(|t| t.name == "pilot_browser__browser_fill_login"),
        "browser_fill_login is offered"
    );
    let call = |id: &'static str, tool: &'static str, args: serde_json::Value| {
        let (state, agent) = (state.clone(), agent.clone());
        async move {
            tools::call(
                state.bus(),
                &agent,
                id,
                &format!("pilot_browser__{tool}"),
                &args,
            )
            .await
        }
    };

    let opened = call(
        "c1",
        "browser_navigate",
        json!({"url": format!("https://127.0.0.1:{port}/")}),
    )
    .await;
    println!("navigate: {}", opened.result);
    assert!(!opened.is_error, "{}", opened.result);

    // The tool: this page isn't the saved site, so nothing is typed
    let refused = call("c2", "browser_fill_login", json!({"site": "example.com"})).await;
    println!("fill_login example.com: {}", refused.result);
    assert!(refused.is_error);
    assert!(
        refused.result.contains("not example.com"),
        "{}",
        refused.result
    );

    // Another origin than the page's: nothing is typed
    let moved = browser::fill_page(&agent, browser::BROWSER, "https://example.com", &login())
        .await
        .unwrap();
    assert_eq!(moved, Filled::Moved);

    // Its own origin: the username and password, then Enter signs in
    let origin = format!("https://127.0.0.1:{port}");
    let filled = browser::fill_page(&agent, browser::BROWSER, &origin, &login())
        .await
        .unwrap();
    assert_eq!(filled, Filled::Both);
    // A snapshot lists each field's value: the password reads as its label
    let snapshot = call("c4", "browser_snapshot", json!({})).await;
    println!("snapshot after the fill: {}", snapshot.result);
    assert!(!snapshot.is_error, "{}", snapshot.result);
    assert!(
        !snapshot.result.contains("5c1e"),
        "the snapshot showed the password"
    );
    assert!(snapshot.result.contains("[LOCK_BOX_PASSWORD]"));
    assert!(
        snapshot.result.contains(USERNAME),
        "the username isn't secret"
    );
    // Asked to save it to a file, it still comes back here, masked
    let saved = call("c5", "browser_snapshot", json!({"filename": "snapshot.md"})).await;
    assert!(!saved.result.contains("5c1e"), "{}", saved.result);
    assert!(
        saved.result.contains("[LOCK_BOX_PASSWORD]"),
        "{}",
        saved.result
    );
    // A search would tell whether the password matched: refused now
    let found = call("c7", "browser_find", json!({"text": "5c1e"})).await;
    assert!(found.is_error, "{}", found.result);
    assert!(
        found.result.contains("browser_snapshot"),
        "{}",
        found.result
    );
    // An action saves a snapshot file into the agent's work folder, which
    // the agent can read: masked there too
    let clicked = call(
        "c6",
        "browser_click",
        json!({"element": "Email", "target": "e5"}),
    )
    .await;
    assert!(!clicked.is_error, "{}", clicked.result);
    let folder = crate::utils::nandi_config::work_dir()
        .unwrap()
        .join(AGENT)
        .join("browser");
    let mut snapshots = 0;
    for entry in std::fs::read_dir(&folder).unwrap().flatten() {
        if let Ok(text) = std::fs::read_to_string(entry.path()) {
            assert!(
                !text.contains("5c1e"),
                "{} held the password",
                entry.path().display()
            );
            snapshots += usize::from(text.contains("[LOCK_BOX_PASSWORD]"));
        }
    }
    println!("snapshot files with the password masked: {snapshots}");
    assert!(snapshots > 0, "no snapshot file in {}", folder.display());
    // "Show password": the page shows it as text, so no screenshot, of
    // the page or of one element; hidden again, the screenshot is taken
    let look = call("c8", "browser_snapshot", json!({})).await;
    let show = ref_of(&look.result, "button \"Show password\"");
    let toggle = json!({"element": "Show password", "target": show});
    let shown = call("c9", "browser_click", toggle.clone()).await;
    assert!(!shown.is_error, "{}", shown.result);
    let refused = call("c10", "browser_take_screenshot", json!({})).await;
    println!("screenshot while shown: {}", refused.result);
    assert!(refused.is_error, "{}", refused.result);
    assert!(
        refused.result.contains("won't take a screenshot"),
        "{}",
        refused.result
    );
    let element = json!({"element": "Email", "target": "e5"});
    let refused = call("c11", "browser_take_screenshot", element).await;
    assert!(
        refused.result.contains("won't take a screenshot"),
        "{}",
        refused.result
    );
    let hidden = call("c12", "browser_click", toggle).await;
    assert!(!hidden.is_error, "{}", hidden.result);
    let taken = call("c13", "browser_take_screenshot", json!({})).await;
    println!("screenshot while hidden: {}", taken.result);
    assert!(!taken.is_error, "{}", taken.result);
    // Enter from the email field signs in
    let back = call(
        "c14",
        "browser_click",
        json!({"element": "Email", "target": "e5"}),
    )
    .await;
    assert!(!back.is_error, "{}", back.result);
    let pressed = call("c3", "browser_press_key", json!({"key": "Enter"})).await;
    println!("press Enter: {}", pressed.is_error);
    for _ in 0..200 {
        if seen.lock().unwrap().is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        seen.lock().unwrap().clone(),
        Some((USERNAME.to_string(), PASSWORD.to_string())),
        "the page's server got the login"
    );
    if watching {
        assert!(
            !crate::test_log::contains(PASSWORD),
            "a log line held the password"
        );
    }

    browser::stop_all(browser::BROWSER).await;
    state.shutdown();
}
