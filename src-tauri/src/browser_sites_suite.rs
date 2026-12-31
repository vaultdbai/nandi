//! A browser pilot asking to open a site outside the agent's allowed sites,
//! end to end over the HTTP API (no relay, no model, no browser: the canned
//! engine answers the pilot call once the access gate lets it through):
//!
//! - the run pauses with a `site` access request naming the agent, the
//!   host (decoded and raw) and the agent's reason;
//! - Allow once lets this run open it (and only this run: the proxy's
//!   grant ends with the run, and the next run asks again);
//! - Always allow writes the host into the agent's agent.md, so later runs
//!   don't ask; with subdomains, `*.host` too;
//! - Don't allow fails the call with words the agent can pass on;
//! - addresses, local names and ports are never asked about.
//! - hosts a page needed that the proxy refused are asked about in one
//!   card, and one yes allows them all for the run (or always).
//! - a tracker on the shipped list is refused without a card and recorded
//!   in the run; the agent's own allowed sites win over the list; Always
//!   lets the agent's later runs reach it.

use serde_json::{json, Value};

use crate::offline_suite::{boot, canned, rpc, until};
use crate::services::domain::EntityKind;
use crate::services::egress::capabilities::Capabilities;
use crate::services::pilots::sites;
use crate::services::relay::BuiltInRelay;
use crate::services::AppState;

const AGENT: &str = "shopper";
const ONCE_AGENT: &str = "shopper-once";

/// The agent opens `url`, then answers
fn script(url: &str) -> Value {
    json!({
        "agent": [
            {
                "text": "Opening the shop.",
                "toolCalls": [{
                    "tool": "pilot_browser__browser_navigate",
                    "args": { "url": url, "reason": "Check the order status" },
                    "result": "Page: Your order has shipped"
                }]
            },
            { "text": "Your order has shipped." }
        ],
        "studio": [],
        "tokenDelayMs": 0
    })
}

/// An agent of the user's own with the visible browser and one allowed site
fn add_agent(state: &AppState) {
    add_agent_named(state, AGENT);
}

fn add_agent_named(state: &AppState, id: &str) {
    let path = state.store().layout().agent_md_path(id);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        "---\nname: Shopper\npilots: [browser]\nnetwork:\n  allow:\n    - host: example.com\n---\nShop.\n",
    )
    .unwrap();
    state.store().commit(EntityKind::Agent, id).unwrap();
}

async fn start(url: &str) -> (AppState, axum::Router) {
    let (state, router) = boot(BuiltInRelay::new(None, None));
    add_agent(&state);
    canned(&state, script(url)).await;
    (state, router)
}

/// Like [`start`] for an agent of its own: run grants are process-global, so
/// a test that checks them needs an agent no parallel test runs
async fn start_as(url: &str, agent: &str) -> (AppState, axum::Router) {
    let (state, router) = boot(BuiltInRelay::new(None, None));
    add_agent_named(&state, agent);
    canned(&state, script(url)).await;
    (state, router)
}

/// Sends a message and waits for the run to settle (done or paused)
async fn run(router: &axum::Router) -> (String, Value) {
    run_as(router, AGENT).await
}

async fn run_as(router: &axum::Router, agent: &str) -> (String, Value) {
    let sent = rpc(
        router,
        "send_message",
        json!({ "agentId": agent, "text": "Where's my order?", "attachments": [], "clientMessageId": null }),
    )
    .await;
    let run_id = sent["runId"].as_str().expect("a run ID").to_string();
    let detail = until(
        router,
        "get_run_detail",
        json!({ "runId": run_id }),
        |body| body["run"]["status"] != "running" && body["run"]["status"] != "queued",
    )
    .await;
    (run_id, detail)
}

async fn pending_site(router: &axum::Router) -> Value {
    let pending = until(router, "list_pending_approvals", json!({}), |body| {
        body.as_array()
            .is_some_and(|list| list.iter().any(|a| a["tool"] == "connector_access"))
    })
    .await;
    pending
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["tool"] == "connector_access")
        .cloned()
        .unwrap()
}

async fn answer(router: &axum::Router, request: &Value, choice: &str, subdomains: bool) {
    let args = json!({ "approvalId": request["id"], "choice": choice, "subdomains": subdomains });
    rpc(router, "answer_access_request", args).await;
}

async fn finished(router: &axum::Router, run_id: &str) -> Value {
    until(
        router,
        "get_run_detail",
        json!({ "runId": run_id }),
        |body| body["run"]["status"] == "completed" || body["run"]["status"] == "failed",
    )
    .await
}

fn allowed_hosts(state: &AppState) -> Vec<String> {
    allowed_hosts_of(state, AGENT)
}

fn allowed_hosts_of(state: &AppState, agent: &str) -> Vec<String> {
    state
        .store()
        .agent(agent)
        .unwrap()
        .capabilities()
        .network()
        .allow
        .iter()
        .map(|rule| rule.host.clone())
        .collect()
}

fn run_grant_allows(agent: &str, host: &str) -> bool {
    sites::with_run_sites(agent, Capabilities::default()).allows_tunnel(host, 443)
}

#[tokio::test]
async fn allow_once_opens_the_site_for_this_run_only() {
    let (state, router) = start_as("https://shop.example.org/orders/7", ONCE_AGENT).await;
    let (run_id, detail) = run_as(&router, ONCE_AGENT).await;
    assert_eq!(detail["run"]["status"], "awaitingApproval", "{detail}");
    let request = pending_site(&router).await;
    let args = &request["args"];
    assert_eq!(args["family"], "site", "{args}");
    assert_eq!(args["agent"], ONCE_AGENT);
    assert_eq!(args["site"]["host"], "shop.example.org");
    assert_eq!(args["site"]["display"], "shop.example.org");
    assert_eq!(args["site"]["pilot"], "browser");
    assert_eq!(args["site"]["reason"], "Check the order status");
    assert_eq!(args["site"]["canSave"], true);

    answer(&router, &request, "allowOnce", false).await;
    let detail = finished(&router, &run_id).await;
    assert_eq!(detail["run"]["status"], "completed", "{detail}");
    assert!(
        detail.to_string().contains("Page: Your order has shipped"),
        "{detail}"
    );
    assert_eq!(
        allowed_hosts_of(&state, ONCE_AGENT),
        ["example.com"],
        "nothing saved"
    );
    // The run ended: the browser and the proxy can't reach it any more
    assert!(!run_grant_allows(ONCE_AGENT, "shop.example.org"));

    // The next run asks again
    let (_, detail) = run_as(&router, ONCE_AGENT).await;
    assert_eq!(detail["run"]["status"], "awaitingApproval", "{detail}");
    state.shutdown();
}

#[tokio::test]
async fn always_allow_saves_the_site_to_the_agent() {
    let (state, router) = start("https://shop.example.org/").await;
    let (run_id, _) = run(&router).await;
    let request = pending_site(&router).await;
    answer(&router, &request, "allowSaved", true).await;
    let detail = finished(&router, &run_id).await;
    assert_eq!(detail["run"]["status"], "completed", "{detail}");
    assert_eq!(
        allowed_hosts(&state),
        [
            "example.com",
            "shop.example.org",
            "example.org",
            "*.example.org"
        ]
    );
    let agent_md = std::fs::read_to_string(state.store().layout().agent_md_path(AGENT)).unwrap();
    assert!(agent_md.contains("shop.example.org"), "{agent_md}");
    // Later runs open it without asking
    let (_, detail) = run(&router).await;
    assert_eq!(detail["run"]["status"], "completed", "{detail}");
    state.shutdown();
}

#[tokio::test]
async fn dont_allow_fails_the_call() {
    let (state, router) = start("https://shop.example.org/").await;
    let (run_id, _) = run(&router).await;
    let request = pending_site(&router).await;
    answer(&router, &request, "deny", false).await;
    let detail = finished(&router, &run_id).await;
    assert_eq!(detail["run"]["status"], "completed", "{detail}");
    let text = detail.to_string();
    assert!(text.contains("isn't allowed"), "{text}");
    assert!(
        !text.contains("Page: Your order"),
        "the page never opened: {text}"
    );
    assert_eq!(allowed_hosts(&state), ["example.com"]);
    state.shutdown();
}

#[tokio::test]
async fn a_site_is_never_allowed_for_this_computer_only() {
    let (state, router) = start("https://shop.example.org/").await;
    run(&router).await;
    let request = pending_site(&router).await;
    let args = json!({ "approvalId": request["id"], "choice": "allowLocal", "subdomains": false });
    let (status, body) =
        crate::offline_suite::call(&router, "POST", "rpc/answer_access_request", args).await;
    assert_ne!(status, axum::http::StatusCode::OK, "{body}");
    state.shutdown();
}

/// A port on this computer is asked about, on its own card: that port, never
/// a wildcard (a site's tracker or sign-in host is never a local port)
#[tokio::test]
async fn a_port_on_this_computer_is_asked_on_its_own_card() {
    let (state, router) = start("http://127.0.0.1:8080/").await;
    let (_, detail) = run(&router).await;
    assert_eq!(detail["run"]["status"], "awaitingApproval", "{detail}");
    let request = pending_site(&router).await;
    let site = &request["args"]["site"];
    assert_eq!(site["localPort"], 8080, "{site}");
    assert_eq!(site["wildcard"], Value::Null, "{site}");
    state.shutdown();
}

#[tokio::test]
async fn allowed_sites_and_never_asked_targets_dont_prompt() {
    for url in [
        "https://example.com/orders",
        "http://169.254.169.254/latest/meta-data",
        "http://localhost/",
        "http://printer.local/",
        "https://shop.example.org:8443/",
        "file:///etc/passwd",
    ] {
        let (state, router) = start(url).await;
        let (_, detail) = run(&router).await;
        assert_eq!(detail["run"]["status"], "completed", "{url}: {detail}");
        let pending = rpc(&router, "list_pending_approvals", json!({})).await;
        assert!(pending.as_array().unwrap().is_empty(), "{url}: {pending}");
        state.shutdown();
    }
}

/// The agent opens `first`, then `second`, then answers
fn two_pages(first: &str, second: &str) -> Value {
    let step = |url: &str, page: &str| {
        json!({
            "text": "Opening the page.",
            "toolCalls": [{
                "tool": "pilot_browser__browser_navigate",
                "args": { "url": url, "reason": "Check the order status" },
                "result": format!("Page: {page}")
            }]
        })
    };
    json!({
        "agent": [step(first, "Orders"), step(second, "Images"), { "text": "Done." }],
        "studio": [],
        "tokenDelayMs": 0
    })
}

/// A page on an allowed site needed other hosts (the ones the proxy
/// refused that the page asked for, as `browser::call` notes them): they
/// become one card, one Allow once lets the whole group through for
/// the rest of the run, and Always allow saves every host in it
#[tokio::test]
async fn hosts_a_page_needed_are_asked_in_one_card_and_allowed_for_the_run() {
    // Its own agent: what the proxy refused is kept by browser identity
    const GROUPER: &str = "grouper";
    let (state, router) = boot(BuiltInRelay::new(None, None));
    add_agent_named(&state, GROUPER);
    canned(
        &state,
        two_pages("https://example.com/orders", "https://cdn.example.net/img"),
    )
    .await;
    // What the agent's last page couldn't reach, in a burst
    let hosts = |names: &[&str]| names.iter().map(|h| h.to_string()).collect::<Vec<_>>();
    sites::need("browser:grouper", &hosts(&["fonts.example.org"]));
    sites::need(
        "browser:grouper",
        &hosts(&["cdn.example.net", "fonts.example.org"]),
    );
    let (run_id, detail) = run_as(&router, GROUPER).await;
    assert_eq!(detail["run"]["status"], "awaitingApproval", "{detail}");
    let pending = rpc(&router, "list_pending_approvals", json!({})).await;
    assert_eq!(pending.as_array().unwrap().len(), 1, "one card: {pending}");
    let request = pending_site(&router).await;
    let site = &request["args"]["site"];
    // Each host once, in the order the page needed them
    assert_eq!(site["host"], "fonts.example.org", "{site}");
    assert_eq!(site["also"], json!(["cdn.example.net"]));
    assert_eq!(site["reason"], "The page on example.com needs them to load");

    answer(&router, &request, "allowOnce", false).await;
    let detail = finished(&router, &run_id).await;
    assert_eq!(detail["run"]["status"], "completed", "{detail}");
    let text = detail.to_string();
    assert!(text.contains("Page: Orders"), "{text}");
    assert!(
        text.contains("Page: Images"),
        "the second page, on a host of the group, opened unasked: {text}"
    );
    let asked = rpc(&router, "list_pending_approvals", json!({})).await;
    assert!(asked.as_array().unwrap().is_empty(), "asked once: {asked}");
    assert_eq!(
        allowed_hosts_of(&state, GROUPER),
        ["example.com"],
        "nothing saved"
    );
    assert!(
        !sites::with_run_sites(GROUPER, Capabilities::default())
            .allows_tunnel("fonts.example.org", 443),
        "the run ended"
    );

    // The next run's page needs them again: Always allow saves the group
    sites::need(
        "browser:grouper",
        &hosts(&["cdn.example.net", "fonts.example.org"]),
    );
    let (run_id, _) = run_as(&router, GROUPER).await;
    let request = pending_site(&router).await;
    answer(&router, &request, "allowSaved", false).await;
    let detail = finished(&router, &run_id).await;
    assert_eq!(detail["run"]["status"], "completed", "{detail}");
    assert_eq!(
        allowed_hosts_of(&state, GROUPER),
        ["example.com", "cdn.example.net", "fonts.example.org"]
    );
    state.shutdown();
}

/// The hosts the run's record says were blocked as trackers
fn blocked_trackers(detail: &Value) -> Vec<String> {
    detail["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["kind"] == "agent://trackers_blocked")
        .flat_map(|event| {
            event["payload"]["hosts"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .map(|host| host.as_str().unwrap().to_string())
        .collect()
}

async fn no_card(router: &axum::Router) {
    let pending = rpc(router, "list_pending_approvals", json!({})).await;
    assert!(pending.as_array().unwrap().is_empty(), "{pending}");
}

#[tokio::test]
async fn a_tracker_is_refused_without_a_card_and_recorded() {
    let (state, router) = start("https://ad.doubleclick.net/pixel").await;
    let (_, detail) = run(&router).await;
    assert_eq!(detail["run"]["status"], "completed", "{detail}");
    no_card(&router).await;
    let text = detail.to_string();
    assert!(text.contains("known tracker"), "{text}");
    assert!(!text.contains("Page: Your order"), "never opened: {text}");
    assert_eq!(blocked_trackers(&detail), ["ad.doubleclick.net"]);
    state.shutdown();
}

#[tokio::test]
async fn the_agent_s_allowed_sites_win_over_the_tracker_list() {
    const FAN: &str = "fan";
    let (state, router) = boot(BuiltInRelay::new(None, None));
    let path = state.store().layout().agent_md_path(FAN);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        "---
name: Fan
pilots: [browser]
network:
  allow:
    - host: ad.doubleclick.net
---
Read.
",
    )
    .unwrap();
    state.store().commit(EntityKind::Agent, FAN).unwrap();
    canned(&state, script("https://ad.doubleclick.net/pixel")).await;
    let (_, detail) = run_as(&router, FAN).await;
    assert_eq!(detail["run"]["status"], "completed", "{detail}");
    assert!(detail.to_string().contains("Page: Your order"), "{detail}");
    assert!(blocked_trackers(&detail).is_empty());
    state.shutdown();
}

/// A page needed a tracker and another host: the card names only the
/// other host, and the tracker is on the record
#[tokio::test]
async fn a_tracker_a_page_needed_never_reaches_the_card() {
    const READER: &str = "reader";
    let (state, router) = boot(BuiltInRelay::new(None, None));
    add_agent_named(&state, READER);
    canned(&state, script("https://example.com/news")).await;
    let hosts = ["ad.doubleclick.net", "fonts.example.org"].map(String::from);
    sites::need("browser:reader", &hosts);
    let (run_id, _) = run_as(&router, READER).await;
    let request = pending_site(&router).await;
    let site = &request["args"]["site"];
    assert_eq!(site["host"], "fonts.example.org", "{site}");
    assert_eq!(site["also"], json!([]), "{site}");
    answer(&router, &request, "allowOnce", false).await;
    let detail = finished(&router, &run_id).await;
    assert_eq!(blocked_trackers(&detail), ["ad.doubleclick.net"]);
    state.shutdown();
}

#[tokio::test]
async fn always_lets_the_agent_s_later_runs_reach_a_tracker() {
    let (state, router) = start("https://ad.doubleclick.net/pixel").await;
    let (run_id, detail) = run(&router).await;
    assert_eq!(blocked_trackers(&detail), ["ad.doubleclick.net"]);
    // Allow once on an ended run has nothing to last for
    let args =
        json!({ "agentId": AGENT, "runId": run_id, "host": "ad.doubleclick.net", "always": false });
    let (status, _) =
        crate::offline_suite::call(&router, "POST", "rpc/allow_blocked_tracker", args).await;
    assert_ne!(status, axum::http::StatusCode::OK);
    let args =
        json!({ "agentId": AGENT, "runId": run_id, "host": "ad.doubleclick.net", "always": true });
    rpc(&router, "allow_blocked_tracker", args).await;
    let trust = rpc(&router, "get_standing_trust", json!({})).await;
    assert_eq!(
        trust["trackers"][0]["host"], "ad.doubleclick.net",
        "{trust}"
    );
    assert_eq!(allowed_hosts(&state), ["example.com"], "agent.md unchanged");

    let (_, detail) = run(&router).await;
    assert_eq!(detail["run"]["status"], "completed", "{detail}");
    assert!(detail.to_string().contains("Page: Your order"), "{detail}");
    assert!(blocked_trackers(&detail).is_empty());
    no_card(&router).await;

    // Removed in Settings › Trust: refused again
    let args = json!({ "agentId": AGENT, "host": "ad.doubleclick.net" });
    rpc(&router, "remove_tracker_grant", args).await;
    let (_, detail) = run(&router).await;
    assert_eq!(blocked_trackers(&detail), ["ad.doubleclick.net"]);
    state.shutdown();
}

/// An agent of the user's own with the visible browser and no sites
fn add_bare_agent(state: &AppState, id: &str) {
    let path = state.store().layout().agent_md_path(id);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "---\nname: Shopper\npilots: [browser]\n---\nShop.\n").unwrap();
    state.store().commit(EntityKind::Agent, id).unwrap();
}

/// The agent opens each of `pages` (url, whether it fails, the hosts the
/// proxy refused the page), then answers
fn pages(pages: &[(&str, bool, &[&str])]) -> Value {
    let mut steps: Vec<Value> = pages
        .iter()
        .map(|(url, is_error, refused)| {
            let result = if *is_error {
                "Error: net::ERR_TUNNEL_CONNECTION_FAILED"
            } else {
                "Page: Orders"
            };
            json!({
                "text": "Opening the page.",
                "toolCalls": [{
                    "tool": "pilot_browser__browser_navigate",
                    "args": { "url": url, "reason": "Check the order status" },
                    "result": result,
                    "isError": is_error,
                    "refusedHosts": refused,
                }]
            })
        })
        .collect();
    steps.push(json!({ "text": "Done." }));
    json!({ "agent": steps, "studio": [], "tokenDelayMs": 0 })
}

/// Saves `network` as the agent's sites, as Settings › Internet access does
async fn save_sites(router: &axum::Router, agent: &str, network: &[&str]) {
    let saved = rpc(
        router,
        "repo_save_agent",
        json!({
            "agentId": agent,
            "input": {
                "name": "Shopper",
                "agentBody": "Shop.",
                "capabilities": { "pilots": ["browser"], "network": network }
            }
        }),
    )
    .await;
    assert_eq!(saved["id"], agent, "{saved}");
}

/// A site typed in Settings covers its www. twin, as an approval card's
/// Always allow does: the redirect to www. opens unasked
#[tokio::test]
async fn a_site_added_in_settings_covers_its_www_twin() {
    const SETTLER: &str = "settings-shopper";
    let (state, router) = boot(BuiltInRelay::new(None, None));
    add_bare_agent(&state, SETTLER);
    save_sites(&router, SETTLER, &["example.org"]).await;
    assert_eq!(
        allowed_hosts_of(&state, SETTLER),
        ["example.org", "www.example.org"]
    );
    canned(
        &state,
        pages(&[("https://www.example.org/orders", false, &[])]),
    )
    .await;
    let (_, detail) = run_as(&router, SETTLER).await;
    assert_eq!(detail["run"]["status"], "completed", "{detail}");

    // A twin the person removes stays removed; a subdomain has none
    save_sites(&router, SETTLER, &["example.org", "shop.example.net"]).await;
    assert_eq!(
        allowed_hosts_of(&state, SETTLER),
        ["example.org", "shop.example.net"]
    );
    state.shutdown();
}

/// A card nobody answered in time is not a no: the next page on that
/// site asks again instead of refusing the agent
#[tokio::test]
async fn an_expired_card_asks_again() {
    const LATE: &str = "late-shopper";
    let (state, router) = boot(BuiltInRelay::new(None, None));
    add_agent_named(&state, LATE);
    canned(
        &state,
        pages(&[
            ("https://shop.example.org/orders", false, &[]),
            ("https://shop.example.org/orders?page=2", false, &[]),
        ]),
    )
    .await;
    let (run_id, _) = run_as(&router, LATE).await;
    let first = pending_site(&router).await;
    let id = first["id"].as_str().unwrap().to_string();
    state
        .db()
        .call(move |conn| {
            conn.execute("UPDATE approvals SET expires_at = 1 WHERE id = ?1", [&id])
                .map(|_| ())
        })
        .await
        .unwrap();
    crate::services::chat::expire_overdue_approvals(&state)
        .await
        .unwrap();
    // The second page asks again
    let pending = until(&router, "list_pending_approvals", json!({}), |body| {
        body.as_array().is_some_and(|list| {
            list.iter()
                .any(|a| a["tool"] == "connector_access" && a["id"] != first["id"])
        })
    })
    .await;
    let second = pending
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["tool"] == "connector_access")
        .cloned()
        .unwrap();
    assert_eq!(second["args"]["site"]["host"], "shop.example.org");
    answer(&router, &second, "allowOnce", false).await;
    let detail = finished(&router, &run_id).await;
    assert_eq!(detail["run"]["status"], "completed", "{detail}");
    assert!(detail.to_string().contains("Page: Orders"), "{detail}");
    state.shutdown();
}

/// A rule limited to GET can't open an https page (a tunnel), so the
/// browser would refuse it: the person is asked instead
#[tokio::test]
async fn a_get_only_rule_on_an_https_page_asks() {
    const GETTER: &str = "get-shopper";
    let (state, router) = boot(BuiltInRelay::new(None, None));
    let path = state.store().layout().agent_md_path(GETTER);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        "---\nname: Shopper\npilots: [browser]\nnetwork:\n  allow:\n    - host: shop.example.org\n      methods: [GET]\n---\nShop.\n",
    )
    .unwrap();
    state.store().commit(EntityKind::Agent, GETTER).unwrap();
    canned(&state, script("https://shop.example.org/orders")).await;
    let (_, detail) = run_as(&router, GETTER).await;
    assert_eq!(detail["run"]["status"], "awaitingApproval", "{detail}");
    let request = pending_site(&router).await;
    assert_eq!(request["args"]["site"]["host"], "shop.example.org");
    state.shutdown();
}

/// A page that didn't open only because the proxy refused a host it went
/// to: the card comes in that same call, before any error reaches the
/// agent, and the call runs again once the person answers
#[tokio::test]
async fn a_refused_navigation_raises_a_card_in_the_same_call() {
    const REDIRECTED: &str = "redirected-shopper";
    let (state, router) = boot(BuiltInRelay::new(None, None));
    add_agent_named(&state, REDIRECTED);
    canned(
        &state,
        pages(&[("https://example.com/orders", true, &["login.example.net"])]),
    )
    .await;
    let (run_id, detail) = run_as(&router, REDIRECTED).await;
    assert_eq!(detail["run"]["status"], "awaitingApproval", "{detail}");
    assert!(
        !detail.to_string().contains("ERR_TUNNEL"),
        "no dead end before the card: {detail}"
    );
    let request = pending_site(&router).await;
    assert_eq!(request["args"]["site"]["host"], "login.example.net");
    assert_eq!(
        request["args"]["site"]["reason"],
        "The page on example.com needs them to load"
    );
    answer(&router, &request, "allowOnce", false).await;
    let detail = finished(&router, &run_id).await;
    assert_eq!(detail["run"]["status"], "completed", "{detail}");
    let pending = rpc(&router, "list_pending_approvals", json!({})).await;
    assert!(
        pending.as_array().unwrap().is_empty(),
        "asked once: {pending}"
    );
    state.shutdown();
}

/// The agent's own tool (not the browser) reached for a site the proxy
/// refused (`/fetch`, a command's `curl`): its result comes with a note,
/// the same card follows, and one yes allows it for the run. It isn't run
/// again, and the wildcard is offered on the registrable domain.
#[tokio::test]
async fn an_agents_own_refused_site_is_asked_after_the_call_and_not_run_again() {
    const FETCHER: &str = "fetcher";
    let (state, router) = boot(BuiltInRelay::new(None, None));
    add_agent_named(&state, FETCHER);
    canned(
        &state,
        json!({
            "agent": [
                {
                    "text": "Fetching the docs.",
                    "toolCalls": [{
                        "tool": "shell",
                        "args": { "command": "curl https://api.docs.example.org/v1" },
                        "result": "403 not in network.allow"
                    }]
                },
                { "text": "Done." }
            ],
            "studio": [],
            "tokenDelayMs": 0
        }),
    )
    .await;
    // What the proxy noted while the call ran
    sites::note_web_refused(FETCHER, "api.docs.example.org", 443);
    let (run_id, detail) = run_as(&router, FETCHER).await;
    assert_eq!(detail["run"]["status"], "awaitingApproval", "{detail}");
    let text = detail.to_string();
    assert!(
        text.contains("couldn't reach api.docs.example.org"),
        "the agent reads which site and what to do: {text}"
    );
    let request = pending_site(&router).await;
    let site = &request["args"]["site"];
    assert_eq!(site["host"], "api.docs.example.org", "{site}");
    assert_eq!(site["pilot"], "web");
    assert_eq!(site["wildcard"], "example.org", "{site}");
    answer(&router, &request, "allowOnce", true).await;
    let detail = finished(&router, &run_id).await;
    assert_eq!(detail["run"]["status"], "completed", "{detail}");
    assert!(
        !sites::with_run_sites(FETCHER, Capabilities::default())
            .allows_tunnel("api.docs.example.org", 443),
        "the run's grant ended with it"
    );
    state.shutdown();
}
