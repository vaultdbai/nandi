//! The browser pilots: Microsoft's Playwright MCP server (pinned, unmodified)
//! driving a real Chromium, one browser per agent.
//!
//! - `browser-headless` runs in a container from Microsoft's image on the
//!   internal `nandi-agents` network, so the only way out is the egress
//!   proxy. `browser` is a visible window on this computer (system Chrome,
//!   else Edge) so the user can watch, forced through the same proxy.
//! - **Only the agent's sites load.** Chromium's proxy is the egress proxy,
//!   authenticated as `<pilot>:<agent>` ([`identity`]): a browser on this
//!   computer through its own door (`egress::door`, so Chrome never meets a
//!   proxy sign-in it can't answer), the container's with its token as the
//!   proxy password. The proxy applies
//!   that agent's `network.allow`, narrowed by its policies, to every
//!   request the page makes, and logs them in `egress.log`. Loopback goes
//!   through it too (`<-loopback>`), and WebRTC can't go around it.
//!   Navigation to a site outside the rules is refused before it's tried,
//!   so the agent says why. Hosts the proxy refused while a page loaded
//!   are named in the call's reply, and the agent's next page-opening call
//!   asks for all of them in one card ([`super::sites`]). Trackers on the
//!   shipped list are refused without a card and recorded in the run
//!   ([`super::trackers`]). (Playwright's own `allowedOrigins` is "not a
//!   security boundary" and has no `*.domain` patterns, so it isn't used.)
//! - Everything else is Playwright MCP's own: its tools, its persistent
//!   profile (`~/.nandi/local/browser/<agent>/<pilot>/profile`, never the
//!   user's own; or, with the person's grant, My Nandi browser's shared
//!   profile, [`super::profiles`]), its secrets (the agent types a
//!   secret's name; the server types the value and hides it in every reply), and its screenshots
//!   (saved into the agent's work folder, `browser/…`).
//! - What runs without asking is decided per call ([`action`], [`needs_approval`]):
//!   reading and moving between allowed pages never ask; clicking and
//!   typing, submitting, typing a secret, files and paying ask unless the
//!   agent's agent.md allows them (`pilots: [{id: browser, allow: [...]}]`).
//!   The arbitrary-code tools are never offered.
//! - Policies can refuse controls (`browser.refuse`, [`super::refusal`]):
//!   before a call that acts on the page, Nandi asks the page what the
//!   control is and where it is, and refuses it with the policy's words.
//! - The visible browser also has `browser_hand_over` ([`super::handover`]):
//!   the agent prepares a page and a person finishes it.
//! - Both browsers have `browser_fill_login` ([`super::fill_login`]): Nandi
//!   types a password saved in the Lock box into the page, only on that
//!   site, after the Lock box's checks and the person's yes.
//! - My Nandi browser's window (Settings › Browser) is the same launch with
//!   no model driving it ([`open_person_window`]): its own identity, every
//!   connection recorded, blocked only by Nandi's policies
//!   ([`super::my_browser`]), the person's extensions kept. Agents always launch with
//!   extensions off ([`User`]).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{LazyLock, OnceLock};
use std::time::Duration;

use rmcp::model::CallToolRequestParams;
use rmcp::service::RunningService;
use rmcp::{RoleClient, ServiceExt};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Child;
use zeroize::Zeroizing;

use super::detect::Probe;
use super::fill_login::{self, Answered, Filled, Login, Shown, SignInUse};
use super::masks::{Masks, OutputFiles};
use super::mcp::PilotTool;
use super::profiles::{self, BrowserKind};
use super::{handover, refusal, sites, trackers, PilotDefinition};
use crate::llm::ToolSpec;
use crate::runtime::ProxyTokens;
use crate::sandbox::{Access, SandboxSpec};
use crate::services::domain::capability::PilotOptions;
use crate::services::domain::policy::Refusal;
use crate::services::domain::Agent;
use crate::services::egress::capabilities::Capabilities;
use crate::services::egress::door::{self, Door};
use crate::services::repo_store::RepoStore;
use crate::services::secrets::Secrets;

pub const BROWSER: &str = "browser";
pub const HEADLESS: &str = "browser-headless";
/// Playwright MCP, as npm and Microsoft's registry name it (same release)
pub const PACKAGE: &str = "@playwright/mcp@0.0.83";
/// [`PACKAGE`]'s name and pinned version, as `npm ls` reports them
const PACKAGE_NAME: &str = "@playwright/mcp";
const PACKAGE_VERSION: &str = "0.0.83";
pub const IMAGE: &str = "mcr.microsoft.com/playwright/mcp:v0.0.83";

/// Tools that run arbitrary code (in the page, or in the MCP server
/// itself): never offered
const HIDDEN_TOOLS: &[&str] = &["browser_evaluate", "browser_run_code_unsafe"];
const START_TIMEOUT: Duration = Duration::from_secs(60);
const CALL_TIMEOUT: Duration = Duration::from_secs(90);
/// How long a page may take to open before Playwright gives up (its own
/// default is 60 s). A page that hangs says so sooner.
const NAVIGATION_TIMEOUT_MS: u64 = 20_000;
const MAX_RESULT_CHARS: usize = 60_000;
/// Inside the headless container: the agent's work folder and config
const CONTAINER_WORKDIR: &str = "/agent/workdir";
const CONTAINER_CONFIG: &str = "/config/config.json";
const CONTAINER_PROFILE: &str = "/profile";

pub fn is_browser(pilot_id: &str) -> bool {
    pilot_id == BROWSER || pilot_id == HEADLESS
}

/// Playwright's screenshot tool (named per run step by the orchestrator)
pub const SCREENSHOT_TOOL: &str = "browser_take_screenshot";
/// Playwright's tools that only look (its read-only hint), for deciding
/// outside a running browser what a call does
const READ_TOOLS: &[&str] = &[
    "browser_snapshot",
    SCREENSHOT_TOOL,
    "browser_console_messages",
    "browser_network_requests",
    "browser_wait_for",
];

pub fn is_read_tool(tool: &str) -> bool {
    READ_TOOLS.contains(&tool)
}

/// The egress proxy's name for `agent`'s `pilot` browser
pub fn identity(pilot: &str, agent: &str) -> String {
    format!("{pilot}:{agent}")
}

/// The agent behind an [`identity`], if it is one (My Nandi browser's
/// window is Nandi's, `my_browser::identity`)
pub fn agent_of_identity(identity: &str) -> Option<&str> {
    let pilots = [BROWSER, HEADLESS]
        .into_iter()
        .chain(BrowserKind::ALL.map(super::my_browser::pilot_id));
    pilots.into_iter().find_map(|pilot| {
        identity
            .strip_prefix(pilot)
            .and_then(|rest| rest.strip_prefix(':'))
            .filter(|agent| !agent.is_empty())
    })
}

/// What a browser needs from the app (set once at start-up)
pub struct Host {
    pub db: crate::db::Db,
    pub proxy_tokens: ProxyTokens,
    pub secrets: Secrets,
    pub store: RepoStore,
    /// The Lock box, for `browser_fill_login`
    pub sign_in: std::sync::Arc<dyn fill_login::SignIn>,
}

static HOST: OnceLock<Host> = OnceLock::new();

pub fn init(host: Host) {
    let _ = HOST.set(host);
}

fn host() -> Result<&'static Host, String> {
    HOST.get()
        .ok_or_else(|| "The browser isn't set up yet".to_string())
}

/// A running browser server for one agent
struct Instance {
    service: RunningService<RoleClient, ()>,
    child: Child,
    /// The settings it started with (no token), to restart on change
    fingerprint: String,
    tools: Vec<PilotTool>,
    /// What its replies hide: the secrets it types and the passwords the
    /// Lock box filled in it (memory only, gone when it stops)
    masks: Masks,
    /// The text files it writes into the agent's work folder, masked the
    /// same way after each call
    output: OutputFiles,
    /// My Nandi browser's profile it uses, if the person granted one
    shared: Option<BrowserKind>,
    /// A browser on the host: its way through the egress proxy, kept open
    /// while it runs (dropping it closes it)
    _door: Option<Door>,
    /// When a call last ran in it: an untouched visible window is closed
    /// after a long idle ([`should_close`])
    last_used: std::time::Instant,
    /// The last call failed or timed out. The window is not closed for it:
    /// the next call probes the server and restarts it only if it's dead.
    unhealthy: bool,
}

/// `(agent, pilot)` → its browser
static POOL: LazyLock<tokio::sync::Mutex<HashMap<(String, String), Instance>>> =
    LazyLock::new(Default::default);

/// `(agent, pilot)` → the URL its browser last showed, for deciding before
/// a call runs whether a policy refuses it
static PAGES: LazyLock<std::sync::Mutex<HashMap<(String, String), String>>> =
    LazyLock::new(Default::default);

pub(super) fn remember_page(agent: &str, pilot: &str, url: &str) {
    if let Ok(mut pages) = PAGES.lock() {
        pages.insert((agent.to_string(), pilot.to_string()), url.to_string());
    }
}

/// `(agent, pilot)` → the address of the last page its browser was sent to
/// that answered 401 (a site asking for an HTTP sign-in), so that
/// `browser_fill_login` answers it. Replaced by every `browser_navigate`
/// and cleared once the sign-in went through.
static CHALLENGED: LazyLock<std::sync::Mutex<HashMap<(String, String), String>>> =
    LazyLock::new(Default::default);

fn set_challenged(agent: &str, pilot: &str, url: Option<&str>) {
    if let Ok(mut pages) = CHALLENGED.lock() {
        let key = (agent.to_string(), pilot.to_string());
        match url {
            Some(url) => pages.insert(key, url.to_string()),
            None => pages.remove(&key),
        };
    }
}

fn challenged_page(agent: &str, pilot: &str) -> Option<String> {
    CHALLENGED
        .lock()
        .ok()?
        .get(&(agent.to_string(), pilot.to_string()))
        .cloned()
}

/// `(agent, pilot)` browsers with pages open: set by any call but
/// `browser_close`, cleared by it (the run plan's finish check and the
/// close at run end)
static OPEN_PAGES: LazyLock<std::sync::Mutex<std::collections::HashSet<(String, String)>>> =
    LazyLock::new(Default::default);

pub(crate) fn set_pages_open(agent: &str, pilot: &str, open: bool) {
    let mut pages = OPEN_PAGES.lock().unwrap_or_else(|e| e.into_inner());
    let key = (agent.to_string(), pilot.to_string());
    if open {
        pages.insert(key);
    } else {
        pages.remove(&key);
        // Its browser closed: a shared profile it held is free, and so are
        // the sites that runs which left it open allowed once
        if pilot == BROWSER {
            profiles::release_agent(agent);
            super::sites::window_closed(agent);
        }
    }
}

/// Whether one of `agent`'s browsers still has pages open
pub fn has_open_pages(agent: &str) -> bool {
    OPEN_PAGES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|(a, _)| a == agent)
}

/// Whether `agent`'s visible browser still has pages open
pub fn window_open(agent: &str) -> bool {
    OPEN_PAGES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(&(agent.to_string(), BROWSER.to_string()))
}

/// Closes `agent`'s headless browser pages (a run of its ended). The
/// visible browser's stay: the person may still be using them (a video,
/// music, a page to read) and closes the window themselves. The profile
/// stays, and so does the browser's server, ready for the next run.
pub async fn close_pages(agent: &str) {
    let open: Vec<String> = OPEN_PAGES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|(a, pilot)| a == agent && pilot != BROWSER)
        .map(|(_, pilot)| pilot.clone())
        .collect();
    for pilot in open {
        set_pages_open(agent, &pilot, false);
        let mut pool = POOL.lock().await;
        if let Some(instance) = pool.get_mut(&(agent.to_string(), pilot.clone())) {
            match run_tool(instance, "browser_close", &json!({})).await {
                Ok(_) => log::info!("Closed the {pilot} pages of '{agent}': its run ended"),
                Err(e) => log::warn!("Couldn't close the {pilot} pages of '{agent}': {e}"),
            }
        }
    }
    // Its run ended: a shared profile it held is free for others
    profiles::release_agent(agent);
}

/// Closes `agent`'s visible browser window (the person said Close after a
/// stop, or didn't answer): its pages close, and the sites allowed once
/// with it go ([`set_pages_open`] calls `sites::window_closed`)
pub async fn close_window(agent: &str) {
    set_pages_open(agent, BROWSER, false);
    let mut pool = POOL.lock().await;
    if let Some(instance) = pool.get_mut(&(agent.to_string(), BROWSER.to_string())) {
        match run_tool(instance, "browser_close", &json!({})).await {
            Ok(_) => log::info!("Closed the browser of '{agent}' after a stop"),
            Err(e) => log::warn!("Couldn't close the browser of '{agent}': {e}"),
        }
    }
}

/// How long an untouched visible window stays open
const IDLE_LIMIT: Duration = Duration::from_secs(30 * 60);

/// The same after a call failed: the person may be looking around
const IDLE_LIMIT_AFTER_ERROR: Duration = Duration::from_secs(60 * 60);

/// How often the reaper looks for idle windows
const REAP_EVERY: Duration = Duration::from_secs(60);

/// Whether a visible window is closed for being left alone: only an open
/// window, never one a run left open for the person (a video, a page to
/// read: it closes when they close it), and only after `idle_for` passes
/// the limit (longer after an error)
pub fn should_close(
    after_error: bool,
    window_open: bool,
    left_open: bool,
    idle_for: Duration,
) -> bool {
    let limit = if after_error {
        IDLE_LIMIT_AFTER_ERROR
    } else {
        IDLE_LIMIT
    };
    window_open && !left_open && idle_for >= limit
}

/// Agents whose last visible-browser call failed
static AFTER_ERROR: LazyLock<std::sync::Mutex<std::collections::HashSet<String>>> =
    LazyLock::new(Default::default);

fn note_call(agent: &str, failed: bool) {
    let mut set = AFTER_ERROR.lock().unwrap_or_else(|e| e.into_inner());
    if failed {
        set.insert(agent.to_string());
    } else {
        set.remove(agent);
    }
}

/// Whether `agent`'s last visible-browser call failed (the stop flow keeps
/// the window open longer then)
pub fn after_error(agent: &str) -> bool {
    AFTER_ERROR
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(agent)
}

/// Starts the idle reaper once
fn start_reaper() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        tokio::spawn(async {
            loop {
                tokio::time::sleep(REAP_EVERY).await;
                reap_idle().await;
            }
        });
    });
}

/// Whether a browser's server (its container, for the headless one) is
/// stopped for being left alone: no window open for the person and idle
/// past the limit. The profile is a bind mount, so the next call restarts it.
pub fn should_stop_server(window_open: bool, idle_for: Duration) -> bool {
    !window_open && idle_for >= IDLE_LIMIT
}

/// [`should_stop_server`], and never while the agent has a run going or waiting
fn server_may_stop(window_open: bool, run_live: bool, idle_for: Duration) -> bool {
    !run_live && should_stop_server(window_open, idle_for)
}

/// Closes visible windows nobody has used for too long ([`should_close`]),
/// then stops the servers (containers) that sat idle without a window.
/// The pool is locked only for the look; each window then closes under its
/// own short lock, so one slow close never holds up the others' calls.
async fn reap_idle() {
    let mut windows = Vec::new();
    let mut servers = Vec::new();
    {
        let pool = POOL.lock().await;
        for ((agent, pilot), instance) in pool.iter() {
            let idle_for = instance.last_used.elapsed();
            if pilot == BROWSER
                && should_close(
                    after_error(agent),
                    window_open(agent),
                    super::sites::is_left_open(agent),
                    idle_for,
                )
            {
                windows.push(agent.clone());
            }
            if should_stop_server(window_open(agent), idle_for) {
                servers.push((agent.clone(), pilot.clone()));
            }
        }
    }
    for agent in windows {
        let mut pool = POOL.lock().await;
        let Some(instance) = pool.get_mut(&(agent.clone(), BROWSER.to_string())) else {
            continue;
        };
        // Used again while it waited for the lock
        if !should_close(
            after_error(&agent),
            window_open(&agent),
            super::sites::is_left_open(&agent),
            instance.last_used.elapsed(),
        ) {
            continue;
        }
        set_pages_open(&agent, BROWSER, false);
        match run_tool(instance, "browser_close", &json!({})).await {
            Ok(_) => log::info!("Closed the idle browser of '{agent}'"),
            Err(e) => log::warn!("Couldn't close the idle browser of '{agent}': {e}"),
        }
    }
    for (agent, pilot) in servers {
        stop_if_still_idle(&agent, &pilot).await;
    }
}

fn last_page(agent: &str, pilot: &str) -> Option<String> {
    PAGES
        .lock()
        .ok()?
        .get(&(agent.to_string(), pilot.to_string()))
        .cloned()
}

// ---------------------------------------------------------------------------
// What may run without asking
// ---------------------------------------------------------------------------

/// What a browser tool call does, most sensitive kind first when several apply
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Snapshots, screenshots, waiting: never asks
    Read,
    /// Opening allowed pages, tabs, going back: never asks (the proxy
    /// refuses other sites)
    Navigate,
    Interact,
    Submit,
    Secret,
    Upload,
    Pay,
    /// `browser_hand_over`: always waits for the person
    HandOver,
    /// `browser_fill_login`: the Lock box asks the person itself
    SignIn,
}

const PAY_WORDS: &[&str] = &[
    "pay",
    "buy",
    "purchase",
    "checkout",
    "check out",
    "place order",
    "order now",
    "subscribe",
    "donate",
    "payment",
];
const SUBMIT_WORDS: &[&str] = &[
    "submit", "send", "post", "publish", "save", "confirm", "delete", "remove", "sign up",
    "signup", "register", "log in", "login", "sign in", "apply", "approve", "accept", "transfer",
];
const FILE_WORDS: &[&str] = &["download", "export"];
const SECRET_WORDS: &[&str] = &[
    "password",
    "passcode",
    "passphrase",
    "secret",
    "token",
    "pin code",
];

fn says(text: &str, words: &[&str]) -> bool {
    crate::services::domain::browser_rule::says(text, words)
}

/// Playwright MCP asks for an element's human-readable description exactly
/// so a client can decide on permission: that, the tool and its arguments
/// decide the kind
pub fn action(tool: &str, args: &Value, read_only: bool, secret_names: &[String]) -> Action {
    let element = args["element"].as_str().unwrap_or_default();
    let has_secret = |text: &str| secret_names.iter().any(|name| text.contains(name.as_str()));
    let typed: Vec<&str> = match tool {
        "browser_type" => args["text"].as_str().into_iter().collect(),
        "browser_fill_form" => args["fields"]
            .as_array()
            .map(|fields| fields.iter().filter_map(|f| f["value"].as_str()).collect())
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    let field_names: Vec<&str> = match tool {
        "browser_fill_form" => args["fields"]
            .as_array()
            .map(|fields| fields.iter().filter_map(|f| f["name"].as_str()).collect())
            .unwrap_or_default(),
        _ => vec![element],
    };
    let secret = typed.iter().any(|t| has_secret(t))
        || (!typed.is_empty() && field_names.iter().any(|n| says(n, SECRET_WORDS)));
    match tool {
        handover::TOOL => Action::HandOver,
        fill_login::TOOL => Action::SignIn,
        "browser_navigate"
        | "browser_navigate_back"
        | "browser_tabs"
        | "browser_resize"
        | "browser_close" => Action::Navigate,
        "browser_file_upload" | "browser_drop" => Action::Upload,
        _ if secret => Action::Secret,
        "browser_click" if says(element, PAY_WORDS) => Action::Pay,
        "browser_click" if says(element, FILE_WORDS) => Action::Upload,
        "browser_click" if says(element, SUBMIT_WORDS) => Action::Submit,
        "browser_type" if args["submit"].as_bool() == Some(true) => Action::Submit,
        // Enter, and Ctrl+Enter (which posts on many sites)
        "browser_press_key" if args["key"].as_str().is_some_and(|k| k.ends_with("Enter")) => {
            Action::Submit
        }
        "browser_handle_dialog" if args["accept"].as_bool() == Some(true) => Action::Submit,
        _ if read_only => Action::Read,
        _ => Action::Interact,
    }
}

/// Whether `action` waits for the user, given what agent.md allows
pub fn needs_approval(action: Action, options: Option<&PilotOptions>) -> bool {
    let allows = |kind: &str| options.is_some_and(|o| o.allows(kind));
    match action {
        Action::Read | Action::Navigate => false,
        Action::Interact => !allows("interact"),
        Action::Submit => !allows("submit"),
        Action::Secret => !allows("secrets"),
        Action::Upload => !allows("upload"),
        Action::Pay => !allows("pay"),
        Action::HandOver => true,
        // Its card is the Lock box's (Allow once, Always allow), asked
        // while the call runs: not a second one before it
        Action::SignIn => false,
    }
}

/// Whether a policy refuses this call on the page `agent`'s browser last
/// showed: such a call isn't asked about, it's refused when it runs
pub fn refused_before(
    agent: &str,
    pilot: &str,
    refusals: &[Refusal],
    tool: &str,
    args: &Value,
    action: Action,
) -> bool {
    !refusals.is_empty()
        && last_page(agent, pilot)
            .is_some_and(|url| refusal::refused(refusals, &url, tool, args, action, None).is_some())
}

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

/// Where a browser runs
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// In a container on the agents' network
    Container,
    /// A window on this computer, with this browser channel
    Window(&'static str),
}

/// Who a browser is for
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum User {
    /// An agent: extensions off, so nothing the person installed in a
    /// shared profile reads the agent's pages
    Agent,
    /// The person's own window on My Nandi browser: their extensions run
    Person,
}

/// Chromium's switch that keeps extensions from loading. Playwright passes
/// it by default; agents pass it again so it never depends on that default
const NO_EXTENSIONS: &str = "--disable-extensions";

/// How a browser signs in to the egress proxy
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProxySignIn<'a> {
    /// The token is the proxy password (a container's browser, through the
    /// relay; never on a command line)
    Token(&'a str),
    /// Its own door (`egress::door`) signs it in: a browser on the host
    Door,
}

/// Tests only: browsers launched from now on accept any certificate, for a
/// local https page (`fill_login_check`). Never in a build.
#[cfg(test)]
pub(crate) static TRUST_ANY_CERTIFICATE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Playwright MCP's config file. `proxy` is the egress proxy URL as the
/// browser reaches it.
fn config(
    mode: Mode,
    user: User,
    proxy: &str,
    sign_in: ProxySignIn,
    profile: &str,
    output: &str,
    secrets: &HashMap<String, String>,
) -> Value {
    let mut launch = json!({
        "headless": mode == Mode::Container,
        "proxy": {
            "server": proxy,
            // Chromium skips the proxy for loopback unless told not to
            "bypass": "<-loopback>",
        },
        "args": [
            "--proxy-bypass-list=<-loopback>",
            // WebRTC could otherwise reach the network around the proxy
            "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
            // Nothing from the browser itself (updates, sync, field trials,
            // QUIC over UDP, DNS over HTTPS) goes around the proxy
            "--disable-background-networking",
            "--disable-quic",
            "--dns-over-https-mode=off",
        ],
    });
    if let ProxySignIn::Token(token) = sign_in {
        launch["proxy"]["username"] = Value::from("nandi");
        launch["proxy"]["password"] = Value::from(token);
    }
    if user == User::Agent {
        if let Some(args) = launch["args"].as_array_mut() {
            args.push(Value::from(NO_EXTENSIONS));
        }
    }
    // Tests only: a local https page with a self-signed certificate
    #[cfg(test)]
    if TRUST_ANY_CERTIFICATE.load(std::sync::atomic::Ordering::Relaxed) {
        if let Some(args) = launch["args"].as_array_mut() {
            args.push(Value::from("--ignore-certificate-errors"));
        }
    }
    if let Mode::Window(channel) = mode {
        launch["channel"] = Value::from(channel);
        // Playwright MCP adds --disable-blink-features=AutomationControlled,
        // and Chrome and Edge then show an "unsupported command-line flag"
        // bar in the window; --test-type (as ChromeDriver passes) hides it
        if let Some(args) = launch["args"].as_array_mut() {
            args.push(Value::from("--test-type"));
        }
        // A visible browser keeps its saved passwords and cookies in the
        // system keychain (macOS Keychain, the Linux keyring, Windows' own
        // encryption), not Playwright's plain store
        let mut ignored = super::profiles::PLAIN_STORE_ARGS.to_vec();
        // The person's own window runs the extensions they installed, with
        // no "controlled by automated test software" bar (sites such as a
        // Google sign-in refuse a browser that says so)
        if user == User::Person {
            ignored.extend([NO_EXTENSIONS, "--enable-automation"]);
        }
        launch["ignoreDefaultArgs"] = json!(ignored);
    }
    json!({
        "browser": {
            "browserName": "chromium",
            "userDataDir": profile,
            "launchOptions": launch,
        },
        "outputDir": output,
        "timeouts": { "navigation": NAVIGATION_TIMEOUT_MS },
        // The model reads the accessibility tree; screenshots are files
        "imageResponses": "omit",
        "codegen": "none",
        "secrets": secrets,
    })
}

/// The system browser Playwright drives for an agent's own visible window:
/// Chrome, else Edge
fn window_channel() -> Option<&'static str> {
    profiles::installed().first().map(|kind| kind.channel())
}

/// What the pilot needs before it can start: Docker (the image is pulled
/// when missing), or npx and Chrome/Edge
pub async fn prerequisites(pilot: &PilotDefinition) -> Result<(), String> {
    if pilot.id == HEADLESS {
        // Pulled when missing, through the host's Docker
        crate::services::images::pull::ensure_with(
            crate::services::images::pull::is_here(IMAGE),
            async {
                crate::services::images::pull::pull(IMAGE, |line| {
                    log::debug!("[pull browser-headless] {line}")
                })
                .await
                .map_err(|failure| failure.message())
            },
        )
        .await?;
        return Ok(());
    }
    let env = crate::services::harness::detection::DetectEnv::current();
    if crate::services::harness::detection::find_executable(&["npx"], &env).is_none() {
        return Err("The visible browser needs Node.js (npx) on this computer".to_string());
    }
    window_channel()
        .map(|_| ())
        .ok_or_else(|| "The visible browser needs Google Chrome or Microsoft Edge".to_string())
}

// ---------------------------------------------------------------------------
// Running
// ---------------------------------------------------------------------------

/// The agent's secrets, read from the keychain, by the names it types
fn read_secrets(
    secrets: &Secrets,
    options: Option<&PilotOptions>,
) -> Result<HashMap<String, String>, String> {
    let mut out = HashMap::new();
    for (name, entry) in options.map(|o| o.secrets.clone()).unwrap_or_default() {
        match secrets.get(entry.as_str())? {
            Some(value) if !value.is_empty() => {
                out.insert(name, value);
            }
            _ => log::warn!(
                "Browser secret '{name}' isn't in the keychain ({})",
                entry.as_str()
            ),
        }
    }
    Ok(out)
}

/// The folder under `~/.nandi/local` that holds the browsers' own files
pub(super) const BROWSER_DIR: &str = "browser";
/// Each browser's persistent profile, in its `(agent, pilot)` folder (and
/// in each shared profile's folder)
pub(super) const PROFILE_DIR: &str = "profile";

/// `agent`'s `pilot` browser folder under `local` (`~/.nandi/local`): never
/// under the repo, which is the gold copy
fn browser_base(local: &Path, agent: &str, pilot: &str) -> PathBuf {
    local.join(BROWSER_DIR).join(agent).join(pilot)
}

/// Where `agent`'s `pilot` browser keeps its sign-ins and cookies
fn profile_dir(local: &Path, agent: &str, pilot: &str) -> PathBuf {
    browser_base(local, agent, pilot).join(PROFILE_DIR)
}

/// The browser's folder, its profile (its own, or the `shared` one) and the
/// agent's work folder, created
fn dirs(
    agent: &str,
    pilot: &str,
    shared: Option<BrowserKind>,
) -> Result<(PathBuf, PathBuf, PathBuf), String> {
    use crate::utils::nandi_config;
    let local = nandi_config::local_dir()?;
    let base = browser_base(&local, agent, pilot);
    let profile = match shared {
        Some(kind) => profiles::create(&local, kind)?,
        None => profile_dir(&local, agent, pilot),
    };
    let workdir = nandi_config::work_dir()?.join(agent);
    for dir in [&base, &profile, &workdir.join("browser")] {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
    }
    Ok((base, profile, workdir))
}

/// My Nandi browser profile the person granted `agent`, if any
async fn granted_profile(db: &crate::db::Db, agent: &str) -> Option<BrowserKind> {
    let agent = agent.to_string();
    db.call(move |conn| super::store::browser_profile(conn, &agent))
        .await
        .unwrap_or_else(|e| {
            log::warn!("Couldn't read the browser profile grant: {e}");
            None
        })
}

/// The browser for `agent`, started (or restarted, when its settings
/// changed) as needed
async fn ensure<'a>(
    pool: &'a mut HashMap<(String, String), Instance>,
    agent: &Agent,
    pilot: &str,
) -> Result<&'a mut Instance, String> {
    let host = host()?;
    let agent_id = agent.id().as_str().to_string();
    let options = agent.capabilities().pilot_options(pilot);
    let secrets = read_secrets(&host.secrets, options)?;
    let shared = profiles::for_pilot(pilot, granted_profile(&host.db, &agent_id).await);
    let mode = match (pilot == HEADLESS, shared) {
        (true, _) => Mode::Container,
        (false, Some(kind)) => {
            if kind.executable().is_none() {
                return Err(format!(
                    "My Nandi browser ({}) isn't on this computer any more: choose another browser on the agent's page",
                    kind.label()
                ));
            }
            Mode::Window(kind.channel())
        }
        (false, None) => {
            Mode::Window(window_channel().ok_or("No Chrome or Edge on this computer")?)
        }
    };
    let (base, profile, workdir) = dirs(&agent_id, pilot, shared)?;
    let (relay_proxy, profile_arg, output_arg) = match mode {
        Mode::Container => {
            use crate::services::egress::relay;
            (
                Some(format!(
                    "http://{}:{}",
                    relay::RELAY_HOST,
                    relay::RELAY_PORT
                )),
                CONTAINER_PROFILE.to_string(),
                format!("{CONTAINER_WORKDIR}/browser"),
            )
        }
        Mode::Window(_) => (
            None,
            profile.display().to_string(),
            workdir.join("browser").display().to_string(),
        ),
    };
    // Without the token or the door's port, which change at every start
    let fingerprint = config(
        mode,
        User::Agent,
        relay_proxy.as_deref().unwrap_or("door"),
        ProxySignIn::Door,
        &profile_arg,
        &output_arg,
        &secrets,
    )
    .to_string();
    let key = (agent_id.clone(), pilot.to_string());
    let mut stale = pool.get_mut(&key).is_some_and(|instance| {
        instance.fingerprint != fingerprint || !matches!(instance.child.try_wait(), Ok(None))
    });
    // A failed or timed-out call doesn't close the window. The server is
    // asked once; it restarts only if it doesn't answer.
    if !stale {
        if let Some(instance) = pool.get_mut(&key).filter(|i| i.unhealthy) {
            stale = run_tool(instance, "browser_tabs", &json!({ "action": "list" }))
                .await
                .is_err();
        }
    }
    if stale {
        if let Some(old) = pool.remove(&key) {
            if old.shared.is_some() {
                profiles::release_agent(&agent_id);
            }
            shutdown(old).await;
        }
    }
    if !pool.contains_key(&key) {
        let token = host.proxy_tokens.issue(&identity(pilot, &agent_id));
        let (proxy, sign_in, door) = match &relay_proxy {
            Some(relay) => (relay.clone(), ProxySignIn::Token(&token), None),
            None => {
                let door = door::open(&token)?;
                (door.url(), ProxySignIn::Door, Some(door))
            }
        };
        let settings = config(
            mode,
            User::Agent,
            &proxy,
            sign_in,
            &profile_arg,
            &output_arg,
            &secrets,
        );
        let config_path = base.join("config.json");
        std::fs::write(
            &config_path,
            serde_json::to_vec_pretty(&settings).unwrap_or_default(),
        )
        .map_err(|e| format!("Couldn't write the browser's settings: {e}"))?;
        let started = start(
            mode,
            pilot,
            &agent_id,
            &base,
            &profile,
            &workdir,
            &config_path,
        )
        .await;
        // The settings hold the proxy token and secrets: not left on disk
        let _ = std::fs::remove_file(&config_path);
        let (service, child) = started?;
        let tools = tokio::time::timeout(START_TIMEOUT, service.list_all_tools())
            .await
            .map_err(|_| "The browser didn't list its tools in time".to_string())?
            .map_err(|e| format!("The browser didn't list its tools: {e}"))?
            .into_iter()
            .filter(|tool| !HIDDEN_TOOLS.contains(&tool.name.as_ref()))
            .map(|tool| PilotTool {
                read_only: tool
                    .annotations
                    .as_ref()
                    .and_then(|a| a.read_only_hint)
                    .unwrap_or(false),
                spec: ToolSpec {
                    name: tool.name.to_string(),
                    description: tool.description.map(|d| d.to_string()).unwrap_or_default(),
                    input_schema: Value::Object((*tool.input_schema).clone()),
                },
            })
            .collect();
        log::info!("Started the {pilot} pilot for agent '{agent_id}'");
        start_reaper();
        pool.insert(
            key.clone(),
            Instance {
                service,
                child,
                fingerprint,
                tools,
                masks: Masks::new(&secrets),
                output: OutputFiles::new(workdir.join("browser")),
                shared,
                _door: door,
                last_used: std::time::Instant::now(),
                unhealthy: false,
            },
        );
    }
    pool.get_mut(&key)
        .ok_or_else(|| "The browser stopped".to_string())
}

/// The person's window on `kind`'s shared profile under `local`, as
/// `pilot` (`my_browser::pilot`): Playwright MCP in window mode, exactly as
/// an agent's visible browser starts, with no model driving it. It goes
/// through the egress proxy as [`identity`]`(pilot, agent)` (a fresh token
/// behind its own door, `egress::door`, so nothing prompts), with
/// WebRTC forced through it and loopback too. Opening it again while it's
/// open adds a tab.
pub(super) async fn open_person_window(
    local: &Path,
    kind: BrowserKind,
    agent: &str,
    pilot: &str,
) -> Result<(), String> {
    let host = host()?;
    let key = (agent.to_string(), pilot.to_string());
    let mut pool = POOL.lock().await;
    if let Some(instance) = pool.get_mut(&key) {
        if matches!(instance.child.try_wait(), Ok(None)) {
            run_tool(instance, "browser_tabs", &json!({"action": "new"})).await?;
            return Ok(());
        }
        if let Some(old) = pool.remove(&key) {
            shutdown(old).await;
        }
    }
    let profile = profiles::create(local, kind)?;
    // The profile's own folder (`profiles/<kind>`) holds its settings while
    // it starts
    let base = profile
        .parent()
        .map(Path::to_path_buf)
        .ok_or("My Nandi browser has no folder")?;
    let mode = Mode::Window(kind.channel());
    let token = host.proxy_tokens.issue(&identity(pilot, agent));
    let door = match door::open(&token) {
        Ok(door) => door,
        Err(e) => {
            host.proxy_tokens.revoke(&identity(pilot, agent));
            return Err(e);
        }
    };
    let profile_arg = profile.display().to_string();
    let output_arg = base.display().to_string();
    let settings = config(
        mode,
        User::Person,
        &door.url(),
        ProxySignIn::Door,
        &profile_arg,
        &output_arg,
        &HashMap::new(),
    );
    let config_path = base.join("config.json");
    std::fs::write(
        &config_path,
        serde_json::to_vec_pretty(&settings).unwrap_or_default(),
    )
    .map_err(|e| format!("Couldn't write the browser's settings: {e}"))?;
    let started = start(mode, pilot, agent, &base, &profile, &base, &config_path).await;
    // The settings hold the proxy token: not left on disk
    let _ = std::fs::remove_file(&config_path);
    let (service, child) = match started {
        Ok(started) => started,
        Err(e) => {
            host.proxy_tokens.revoke(&identity(pilot, agent));
            return Err(e);
        }
    };
    let mut instance = Instance {
        service,
        child,
        fingerprint: String::new(),
        tools: Vec::new(),
        masks: Masks::default(),
        output: OutputFiles::new(base.clone()),
        shared: Some(kind),
        _door: Some(door),
        last_used: std::time::Instant::now(),
        unhealthy: false,
    };
    // Playwright opens the window on its first call
    if let Err(e) = run_tool(
        &mut instance,
        "browser_navigate",
        &json!({"url": "about:blank"}),
    )
    .await
    {
        host.proxy_tokens.revoke(&identity(pilot, agent));
        shutdown(instance).await;
        return Err(e);
    }
    pool.insert(key, instance);
    Ok(())
}

/// Whether the person's window as `pilot` still runs (its server is up)
pub(super) async fn person_window_runs(agent: &str, pilot: &str) -> bool {
    POOL.lock()
        .await
        .get_mut(&(agent.to_string(), pilot.to_string()))
        .is_some_and(|instance| matches!(instance.child.try_wait(), Ok(None)))
}

/// Spawns Playwright MCP over stdio: in a container, or on the host
async fn start(
    mode: Mode,
    pilot: &str,
    agent: &str,
    base: &Path,
    profile: &Path,
    workdir: &Path,
    config_path: &Path,
) -> Result<(RunningService<RoleClient, ()>, Child), String> {
    let mut cmd = match mode {
        Mode::Container => {
            use crate::services::egress::relay::{self, RelayImage};
            relay::ensure_ready(RelayImage::Runtime).await?;
            let name = container_name(agent);
            let _ = tokio::process::Command::new("docker")
                .args(["rm", "-f", &name])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await;
            let mut cmd = tokio::process::Command::new("docker");
            cmd.args(container_args(&name, pilot, agent, base, profile, workdir));
            #[cfg(windows)]
            {
                cmd.creation_flags(0x0800_0000);
            }
            cmd
        }
        Mode::Window(_) => {
            let args = vec![
                "-y".to_string(),
                PACKAGE.to_string(),
                "--config".to_string(),
                config_path.display().to_string(),
            ];
            let mut cmd = crate::services::connectors::host_command("npx", &args)?;
            cmd.current_dir(workdir);
            cmd
        }
    };
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd.spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound if mode == Mode::Container => {
            "Docker is not installed".to_string()
        }
        _ => format!("Couldn't start the browser: {e}"),
    })?;
    let stdin = child.stdin.take().ok_or("No stdin for the browser")?;
    let stdout = child.stdout.take().ok_or("No stdout for the browser")?;
    if let Some(stderr) = child.stderr.take() {
        let label = format!("{pilot}:{agent}");
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                log::debug!("[{label}] {line}");
            }
        });
    }
    let transport = crate::services::connectors::LineTransport::new(stdout, stdin);
    let service = tokio::time::timeout(START_TIMEOUT, ().serve(transport))
        .await
        .map_err(|_| "The browser didn't start in time".to_string())?
        .map_err(|e| format!("Couldn't talk to the browser: {e}"))?;
    Ok((service, child))
}

fn container_name(agent: &str) -> String {
    let safe: String = agent
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    format!(
        "nandi-browser-{}-{safe}",
        crate::utils::nandi_config::instance_tag()
    )
}

/// `docker run` for the headless browser: Microsoft's image as is, on the
/// agents' network, its settings read-only, its profile and the agent's
/// work folder mounted
fn container_args(
    name: &str,
    pilot: &str,
    agent: &str,
    base: &Path,
    profile: &Path,
    workdir: &Path,
) -> Vec<String> {
    let path = |path: &Path| path.display().to_string();
    SandboxSpec::new(IMAGE)
        .interactive()
        .remove_on_exit()
        .name(name)
        .label("nandi.pilot", pilot)
        .label(
            crate::services::agents::INSTANCE_LABEL,
            crate::utils::nandi_config::instance_tag(),
        )
        .label("nandi.agent", agent)
        // Microsoft's image runs as its own user and writes outside its
        // mounts (Chrome's caches)
        .image_user()
        .writable_root()
        .pids(512)
        .memory_mb(2048)
        .cpus(BROWSER_CPUS)
        .shm_size_mb(1024)
        .network(&crate::services::egress::relay::agent_network())
        .bind(&path(base), "/config", Access::ReadOnly)
        .bind(&path(profile), CONTAINER_PROFILE, Access::ReadWrite)
        .bind(&path(workdir), CONTAINER_WORKDIR, Access::ReadWrite)
        .workdir(CONTAINER_WORKDIR)
        .command(["--config", CONTAINER_CONFIG])
        .to_cli_args()
}

/// Chrome renders pages on several cores
const BROWSER_CPUS: f32 = 2.0;

async fn shutdown(instance: Instance) {
    let Instance {
        service, mut child, ..
    } = instance;
    let _ = service.cancel().await;
    let _ = child.kill().await;
}

/// Stops every agent's `pilot` browser (Library › Stop)
pub async fn stop_all(pilot: &str) {
    let agents: Vec<String> = POOL
        .lock()
        .await
        .keys()
        .filter(|(_, p)| p == pilot)
        .map(|(agent, _)| agent.clone())
        .collect();
    for agent in agents {
        stop(&agent, pilot).await;
    }
}

/// Stops every browser server that has no window open for the person
/// (Settings > Running containers > Stop idle)
pub async fn stop_without_window(busy: &std::collections::HashSet<String>) {
    let idle: Vec<(String, String)> = POOL
        .lock()
        .await
        .keys()
        .filter(|(agent, _)| !window_open(agent) && !busy.contains(agent))
        .cloned()
        .collect();
    for (agent, pilot) in idle {
        stop(&agent, &pilot).await;
    }
}

/// Stops `agent`'s `pilot` browser, if it runs, and revokes its proxy token
pub async fn stop(agent: &str, pilot: &str) {
    let key = (agent.to_string(), pilot.to_string());
    let instance = POOL.lock().await.remove(&key);
    finish_stop(agent, pilot, instance).await;
}

/// [`stop`] for an instance already taken out of the pool
async fn finish_stop(agent: &str, pilot: &str, instance: Option<Instance>) {
    let key = (agent.to_string(), pilot.to_string());
    if let Ok(mut pages) = PAGES.lock() {
        pages.remove(&key);
    }
    set_pages_open(agent, pilot, false);
    if let Some(instance) = instance {
        if let Ok(host) = host() {
            host.proxy_tokens.revoke(&identity(pilot, agent));
        }
        shutdown(instance).await;
    }
}

/// Agents with a run going, waiting on an approval or on a child or ask.
/// `None` when it can't be told: then nothing is stopped for being idle.
async fn busy_agents() -> Option<std::collections::HashSet<String>> {
    let db = &host().ok()?.db;
    let runs = db
        .call(|conn| crate::db::live_runs(conn, i64::MAX))
        .await
        .ok()?;
    Some(runs.into_iter().map(|run| run.agent_id).collect())
}

/// Stops the idle server only if it is still idle, with no run, once the
/// pool is locked: a call may have begun since the reaper looked.
async fn stop_if_still_idle(agent: &str, pilot: &str) {
    let Some(busy) = busy_agents().await else {
        return;
    };
    let key = (agent.to_string(), pilot.to_string());
    let instance = {
        let mut pool = POOL.lock().await;
        let idle = pool.get(&key).is_some_and(|instance| {
            server_may_stop(
                window_open(agent),
                busy.contains(agent),
                instance.last_used.elapsed(),
            )
        });
        if !idle {
            return;
        }
        pool.remove(&key)
    };
    log::info!("Stopped the idle {pilot} of '{agent}'");
    finish_stop(agent, pilot, instance).await;
}

/// Stops every agent's browser that uses `kind`'s shared profile
async fn stop_shared(kind: BrowserKind) {
    let agents: Vec<(String, String)> = POOL
        .lock()
        .await
        .iter()
        .filter(|(_, instance)| instance.shared == Some(kind))
        .map(|(key, _)| key.clone())
        .collect();
    for (agent, pilot) in agents {
        stop(&agent, &pilot).await;
    }
}

/// Whether `agent`'s `pilot` browser has a profile (sites may remember it)
pub fn has_profile(agent: &str, pilot: &str) -> bool {
    crate::utils::nandi_config::local_dir()
        .map(|local| profile_dir(&local, agent, pilot))
        .is_ok_and(|profile| profile.read_dir().is_ok_and(|mut d| d.next().is_some()))
}

/// "Sign out everywhere": stops `agent`'s `pilot` browser and deletes its
/// profile, so no site remembers it. `false`: there was none
pub async fn sign_out(agent: &str, pilot: &str) -> Result<bool, String> {
    stop(agent, pilot).await;
    clear_profile(&crate::utils::nandi_config::local_dir()?, agent, pilot).await
}

/// Deletes `agent`'s `pilot` profile under `local`, nothing else
async fn clear_profile(local: &Path, agent: &str, pilot: &str) -> Result<bool, String> {
    let cleared = remove_profile(&profile_dir(local, agent, pilot)).await?;
    if cleared {
        log::info!("Signed '{agent}' out everywhere: cleared its {pilot} profile");
    }
    Ok(cleared)
}

/// Deletes the profile folder `profile`. `false`: there was none
async fn remove_profile(profile: &Path) -> Result<bool, String> {
    if !profile.exists() {
        return Ok(false);
    }
    // The browser lets go of its files a moment after it stops
    let mut last = None;
    for _ in 0..10 {
        match std::fs::remove_dir_all(profile) {
            Ok(()) => return Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(true),
            Err(e) => last = Some(e),
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    Err(format!(
        "Couldn't clear the browser profile: close every window that uses it, then try again ({})",
        last.map(|e| e.to_string()).unwrap_or_default()
    ))
}

/// "Sign out everywhere" for My Nandi browser: closes the person's window,
/// stops the agents' browsers that use it and deletes `kind`'s shared
/// profile under `local`. Refused while an agent has it open. `false`:
/// there was none
pub async fn sign_out_shared(
    local: &Path,
    kind: BrowserKind,
    name: impl Fn(&str) -> String,
) -> Result<bool, String> {
    profiles::begin_wipe(kind).map_err(|holder| profiles::in_use_message(kind, &holder, name))?;
    stop_shared(kind).await;
    let cleared = remove_profile(&profiles::profile_dir(local, kind)).await;
    profiles::end_wipe(kind);
    if matches!(cleared, Ok(true)) {
        log::info!(
            "Signed out everywhere: cleared My Nandi browser ({})",
            kind.label()
        );
    }
    cleared
}

/// The `aws s3 sync --exclude` pattern that keeps the browsers' profiles
/// out of a backup of `folder`, when `local` (`~/.nandi/local`) is in it
/// or it is inside a browser's folder
pub fn profile_backup_exclude(folder: &Path, local: &Path) -> Option<String> {
    let browsers = local.join(BROWSER_DIR);
    let joined = |path: &Path| -> String {
        path.components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/")
    };
    if let Ok(inside) = browsers.strip_prefix(folder) {
        let prefix = joined(inside);
        return Some(if prefix.is_empty() {
            format!("*/*/{PROFILE_DIR}/*")
        } else {
            format!("{prefix}/*/*/{PROFILE_DIR}/*")
        });
    }
    let inside: Vec<String> = folder
        .strip_prefix(&browsers)
        .ok()?
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    match inside.as_slice() {
        [_agent] => Some(format!("*/{PROFILE_DIR}/*")),
        [_agent, _pilot] => Some(format!("{PROFILE_DIR}/*")),
        [_agent, _pilot, profile, ..] if profile == PROFILE_DIR => Some("*".to_string()),
        _ => None,
    }
}

/// The tools `agent`'s `pilot` browser offers (starting it if needed)
pub async fn tools(agent: &Agent, pilot: &str) -> Result<Vec<PilotTool>, String> {
    let mut pool = POOL.lock().await;
    let instance = ensure(&mut pool, agent, pilot).await?;
    let mut tools: Vec<PilotTool> = instance
        .tools
        .iter()
        .map(|t| PilotTool {
            spec: with_reason(t.spec.clone()),
            read_only: t.read_only,
        })
        .collect();
    // A password from the Lock box, typed by Nandi
    tools.push(PilotTool {
        spec: fill_login::spec(),
        read_only: false,
    });
    // Someone watches the visible browser, so the agent can hand over
    if pilot == BROWSER {
        tools.push(PilotTool {
            spec: handover::spec(),
            read_only: false,
        });
    }
    Ok(tools)
}

/// The page `tool` opens: `browser_navigate`, or a new tab with a URL
pub fn url_of(tool: &str, args: &Value) -> Option<String> {
    match tool {
        "browser_navigate" => args["url"].as_str().map(str::to_string),
        "browser_tabs" if args["action"].as_str() == Some("new") => {
            args["url"].as_str().map(str::to_string)
        }
        _ => None,
    }
}

/// `spec` with Nandi's optional `reason` argument, for a tool that opens a
/// page: a person asked to allow the site reads it
fn with_reason(mut spec: ToolSpec) -> ToolSpec {
    if !matches!(spec.name.as_str(), "browser_navigate" | "browser_tabs") {
        return spec;
    }
    if let Some(properties) = spec
        .input_schema
        .get_mut("properties")
        .and_then(Value::as_object_mut)
    {
        properties.insert(
            sites::REASON_ARG.to_string(),
            json!({
                "type": "string",
                "description": "Why the task needs this page, in a few words. If the site isn't one this agent may open yet, the person reads it when Nandi asks them to allow the site."
            }),
        );
    }
    spec
}

/// Whether `url` may be opened: http(s) to an allowed site (and the blank
/// page); the proxy enforces the same rules on every request the page makes
fn allowed_url(sites: &Capabilities, url: &str) -> Result<(), String> {
    if url.trim() == "about:blank" {
        return Ok(());
    }
    let parsed = reqwest::Url::parse(url.trim())
        .map_err(|_| format!("'{url}' isn't a web address (https://…)"))?;
    let host = parsed.host_str().unwrap_or_default();
    let allowed = match parsed.scheme() {
        "https" => sites.allows_tunnel(host, parsed.port().unwrap_or(443)),
        "http" => sites.allows_request(host, parsed.port(), "GET"),
        other => {
            return Err(format!(
                "{other}: pages can't be opened, only http and https"
            ))
        }
    };
    if allowed {
        Ok(())
    } else if let Some(reason) = parsed
        .port()
        .and_then(|port| sites::local_port_refusal(host, port))
    {
        // Never offered on a card: say why instead
        Err(format!("{host} can't be opened: {reason}"))
    } else {
        Err(format!(
            "{host} isn't one of this agent's allowed sites. Add it to the agent's Internet access to open it"
        ))
    }
}

/// Runs `tool` (the tool call `call_id`) in `agent`'s `pilot` browser:
/// `(content, is_error)`
pub async fn call(
    agent: &Agent,
    call_id: &str,
    pilot: &str,
    tool: &str,
    args: &Value,
) -> Result<(String, bool), String> {
    // The hand-over is the person's, never the browser's (`pilots::tools`)
    if HIDDEN_TOOLS.contains(&tool) || tool == handover::TOOL {
        return Ok((format!("'{tool}' isn't available"), true));
    }
    let host = host()?;
    let agent_id = agent.id().as_str();
    let skill = host.store.skill(agent_id)?;
    if tool == fill_login::TOOL {
        return fill(agent, call_id, pilot, args, &skill.browser_refusals).await;
    }
    let mut args = args.clone();
    // Nandi's own argument (`sites::REASON_ARG`), not Playwright's
    if let Some(map) = args.as_object_mut() {
        map.remove(sites::REASON_ARG);
        // Text comes back here to be masked, never to a file the agent
        // reads unmasked (a snapshot saved to a file holds field values)
        if tool != SCREENSHOT_TOOL {
            map.remove("filename");
        }
    }
    // The agent's own pages (`agent_pages`) open without asking; nothing
    // else on this computer does
    // and neither does a page on one of its own open ports (`agent_ports`)
    let own_page = url_of(tool, &args).is_some_and(|url| {
        crate::services::agent_pages::own_page(agent_id, &url).is_some()
            || crate::services::agent_ports::own_port(agent_id, &url)
    });
    if let Some(url) = url_of(tool, &args).filter(|_| !own_page) {
        // The agent's sites, plus any a person allowed once in this run or
        // always (a tracker)
        let allowed = trackers::with_grants(
            &host.db,
            &host.store,
            agent_id,
            sites::with_run_sites(agent_id, skill.capabilities.clone()),
        );
        if let Err(refused) = allowed_url(&allowed, &url) {
            return Ok((refused, true));
        }
    }
    // Screenshots are files in the agent's work folder (the run's Files)
    let mut saved = None;
    if tool == "browser_take_screenshot" && args["filename"].as_str().is_none() {
        let name = format!(
            "browser/screenshot-{}.{}",
            crate::db::now_ms(),
            args["type"].as_str().unwrap_or("png")
        );
        args["filename"] = Value::from(name.clone());
        saved = Some(name);
    }
    let mut pool = POOL.lock().await;
    let instance = ensure(&mut pool, agent, pilot).await?;
    if let Some(refused) = refused_after_fill(tool, &instance.masks) {
        return Ok((refused, true));
    }
    if tool == SCREENSHOT_TOOL {
        if let Some(refused) = check_screenshot(instance).await {
            return Ok((refused, true));
        }
    }
    // One browser per shared profile: someone else has it open
    if let (Some(kind), true) = (instance.shared, tool != "browser_close") {
        let dir = profiles::profile_dir(&crate::utils::nandi_config::local_dir()?, kind);
        if let Err(holder) = profiles::claim_for_agent(kind, agent_id, &dir) {
            let name = |id: &str| host.store.display_name(id);
            return Ok((profiles::in_use_message(kind, &holder, name), true));
        }
    }
    if !skill.browser_refusals.is_empty() && refusal::is_checked(tool) {
        let options = agent.capabilities().pilot_options(pilot);
        let secret_names: Vec<String> = options
            .map(|o| o.secrets.keys().cloned().collect())
            .unwrap_or_default();
        let kind = action(tool, &args, false, &secret_names);
        let predicted = refused_before(agent_id, pilot, &skill.browser_refusals, tool, &args, kind);
        let (page, element) = inspect(instance, &args).await;
        let refused = page.as_deref().and_then(|url| {
            refusal::refused(
                &skill.browser_refusals,
                url,
                tool,
                &args,
                kind,
                element.as_ref(),
            )
        });
        if let Some(message) = refused {
            let message = instance.masks.apply(message);
            drop(pool);
            crate::services::policies::record_refused(
                &host.store,
                agent_id,
                call_id,
                "browser controls",
            );
            return Ok((message, true));
        }
        // It wasn't asked about because it looked refused, and the page
        // has changed since: don't run it unasked
        if predicted && needs_approval(kind, options) {
            return Ok((
                "The page changed since this step was planned. Take a snapshot and try again."
                    .to_string(),
                true,
            ));
        }
    }
    let started = std::time::Instant::now();
    let called = run_tool(instance, tool, &args).await;
    if pilot == BROWSER {
        // Only a call that didn't come back (it failed or timed out) is an
        // error; a page's own error text is a result, not a reason to wait
        note_call(agent_id, called.is_err());
    }
    let (content, is_error) = called.map_err(|e| instance.masks.apply(e))?;
    // Playwright hides the secrets it typed; this is the second lock, and
    // the only one for the passwords the Lock box filled
    let mut content = instance.masks.apply(content);
    // What the page couldn't reach: named here, asked about in one card
    // (`sites::need`), each host once. A page that didn't open is asked
    // about in this same call (`orchestrator::tool_calls`), and always: a
    // card that expired is not a no, and the person must get a way in.
    let browser_id = identity(pilot, agent_id);
    let mut refused = sites::refused_since(&browser_id, started);
    if !refused.is_empty() {
        refused = asked_by_the_page(instance, refused).await;
    }
    if !is_error {
        refused.retain(|host| !sites::was_asked(&browser_id, host));
    }
    let allowed = trackers::with_grants(
        &host.db,
        &host.store,
        agent_id,
        sites::with_run_sites(agent_id, skill.capabilities.clone()),
    );
    // Trackers are refused without a card; the run records them
    let (needed, blocked) = trackers::split(needed_hosts(&host.store, agent_id, &allowed, refused));
    trackers::note_blocked(&browser_id, &blocked);
    sites::need(&browser_id, &needed);
    if let Some(note) = needed_note(tool, &needed, is_error, &content) {
        content.push_str(&note);
    }
    if !blocked.is_empty() {
        content.push_str(&format!(
            "
Nandi blocked trackers on this page without asking: {}. Carry on without them.",
            blocked.join(", ")
        ));
    }
    set_pages_open(agent_id, pilot, tool != "browser_close");
    if let Some(url) = refusal::page_url(&content) {
        remember_page(agent_id, pilot, &url);
    }
    if let (true, Some(url)) = (tool == "browser_navigate", url_of(tool, &args)) {
        note_challenge(instance, agent_id, pilot, &url, &mut content).await;
    }
    if let (Some(name), false) = (saved, is_error) {
        content.push_str(&format!(
            "\nSaved the screenshot as {name} in the agent's files."
        ));
    }
    Ok((content, is_error))
}

/// After `browser_navigate` to `url`: whether the page answered 401 (by the
/// browser's own request list). If so, `browser_fill_login` will answer the
/// site's HTTP sign-in, and the agent is told so. Nothing else changes.
async fn note_challenge(
    instance: &mut Instance,
    agent: &str,
    pilot: &str,
    url: &str,
    content: &mut String,
) {
    let challenged = match run_tool(instance, "browser_network_requests", &json!({})).await {
        Ok((requests, false)) => fill_login::answered_401(&requests, url),
        _ => false,
    };
    set_challenged(agent, pilot, challenged.then_some(url));
    if challenged {
        content.push_str(fill_login::CHALLENGE_HINT);
    }
}

/// `browser_fill_login`: the page's address, the Lock box's yes, then the
/// fill (a sign-in form) or the browser's answer to the site's HTTP sign-in.
/// The browser isn't held while the person is asked.
async fn fill(
    agent: &Agent,
    call_id: &str,
    pilot: &str,
    args: &Value,
    refusals: &[Refusal],
) -> Result<(String, bool), String> {
    let Some(site) = fill_login::site_of(args) else {
        return Ok((
            "Name the site: browser_fill_login {\"site\": \"github.com\"}".to_string(),
            true,
        ));
    };
    let host = host()?;
    let agent_id = agent.id().as_str();
    let page = {
        let mut pool = POOL.lock().await;
        let instance = ensure(&mut pool, agent, pilot).await?;
        current_url(instance).await
    };
    let page = page.and_then(|url| reqwest::Url::parse(&url).ok());
    // A form on the page, or the browser's HTTP sign-in popup (which the
    // page itself may not show: a page that asked for it never loaded)
    let (purpose, page) = match fill_login::plan(
        site,
        page.as_ref(),
        challenged_page(agent_id, pilot).as_deref(),
        last_page(agent_id, pilot).as_deref(),
    ) {
        Ok(plan) => plan,
        Err(why) => return Ok((why, true)),
    };
    if purpose == SignInUse::HttpBasic {
        let skill = host.store.skill(agent_id)?;
        let allowed = trackers::with_grants(
            &host.db,
            &host.store,
            agent_id,
            sites::with_run_sites(agent_id, skill.capabilities.clone()),
        );
        if let Err(refused) = allowed_url(&allowed, page.as_str()) {
            return Ok((refused, true));
        }
    }
    if let Some(message) = refusal::refused(
        refusals,
        page.as_str(),
        fill_login::TOOL,
        args,
        Action::SignIn,
        None,
    ) {
        crate::services::policies::record_refused(
            &host.store,
            agent_id,
            call_id,
            "browser controls",
        );
        return Ok((message, true));
    }
    let login = match host.sign_in.login(agent_id, site, &page, purpose).await {
        Ok(login) => login,
        Err(why) => return Ok((why, true)),
    };
    let origin = page.origin().ascii_serialization();
    if purpose == SignInUse::HttpBasic {
        let answered = answer_http_sign_in(agent, pilot, &origin, page.as_str(), &login).await?;
        if answered == Answered::Done {
            set_challenged(agent_id, pilot, None);
            remember_page(agent_id, pilot, page.as_str());
        }
        return Ok(answered.message(site));
    }
    let filled = fill_page(agent, pilot, &origin, &login).await?;
    Ok(filled.message(site))
}

/// Opens `target` again in `agent`'s `pilot` browser with the browser
/// answering the HTTP sign-in of `origin` with `login`
/// ([`fill_login::basic_script`]). Like [`fill_page`], nothing Playwright
/// answers leaves here (its reply repeats the code, values and all), and the
/// password is hidden in every reply from then on.
async fn answer_http_sign_in(
    agent: &Agent,
    pilot: &str,
    origin: &str,
    target: &str,
    login: &Login,
) -> Result<Answered, String> {
    let script = fill_login::basic_script(origin, target, login);
    let mut pool = POOL.lock().await;
    let instance = ensure(&mut pool, agent, pilot).await?;
    instance.masks.add_filled(origin, &login.password);
    let call = json!({ "code": script.as_str() });
    let failed = || "The browser didn't take the sign-in".to_string();
    let answered = match run_tool(instance, "browser_run_code_unsafe", &call).await {
        Ok((reply, _)) => {
            let reply = Zeroizing::new(reply);
            Answered::of(&reply).ok_or_else(failed)
        }
        Err(_) => Err(failed()),
    };
    instance.output.scrub(&instance.masks);
    answered
}

/// The tool a browser refuses once the Lock box filled a password in it:
/// `browser_find` searches the page unmasked, so whether a search matched
/// would tell the password piece by piece
const FIND_TOOL: &str = "browser_find";

/// Why `tool` is refused in a browser holding `masks`, if it is
fn refused_after_fill(tool: &str, masks: &Masks) -> Option<String> {
    (tool == FIND_TOOL && masks.filled()).then(|| {
        "browser_find isn't available after a Lock box sign-in in this browser. Take a browser_snapshot and read it instead."
            .to_string()
    })
}

/// What a screenshot gets while the page shows a filled password
const SHOWN_REFUSAL: &str =
    "The page shows a password, so Nandi won't take a screenshot. Read it with browser_snapshot instead.";

/// Before a screenshot (of the page, the full page or one element) in a
/// browser the Lock box filled a password in: Nandi's own check, never the
/// agent's, of whether the page shows it as text (a "show password"
/// button, a page that prints it). Refused if it does, or if the check
/// fails or can't tell. The check's reply never leaves here. A page could
/// still draw the password into a canvas or an image: out of scope.
async fn check_screenshot(instance: &mut Instance) -> Option<String> {
    if !instance.masks.filled() {
        return None;
    }
    let page = current_url(instance).await;
    let script = match screenshot_check(&instance.masks, page.as_deref()) {
        Ok(None) => return None,
        Ok(Some(script)) => script,
        Err(refused) => return Some(refused),
    };
    let call = json!({ "function": script.as_str() });
    let shown = match run_tool(instance, "browser_evaluate", &call).await {
        Ok((reply, false)) => {
            let reply = Zeroizing::new(reply);
            Shown::of(&reply).ok_or(())
        }
        _ => Err(()),
    };
    screenshot_refused(&shown)
}

/// The check a screenshot needs first in a browser holding `masks`, on the
/// page at `page`: none when no password was filled on that page's origin
/// (only a page of that origin was given it), refused when the page can't
/// be read
fn screenshot_check(
    masks: &Masks,
    page: Option<&str>,
) -> Result<Option<Zeroizing<String>>, String> {
    if !masks.filled() {
        return Ok(None);
    }
    let origin = page
        .and_then(|url| reqwest::Url::parse(url).ok())
        .map(|url| url.origin().ascii_serialization())
        .ok_or_else(|| SHOWN_REFUSAL.to_string())?;
    let passwords = masks.filled_on(&origin);
    if passwords.is_empty() {
        return Ok(None);
    }
    Ok(Some(fill_login::shown_script(&origin, &passwords)))
}

/// Whether the check's answer refuses the screenshot: anything but a clear
/// "not shown" (an error, a page that moved, an answer it can't read)
fn screenshot_refused(shown: &Result<Shown, ()>) -> Option<String> {
    (*shown != Ok(Shown::Hidden)).then(|| SHOWN_REFUSAL.to_string())
}

/// The address of the page the browser shows now
async fn current_url(instance: &mut Instance) -> Option<String> {
    let (tabs, _) = run_tool(instance, "browser_tabs", &json!({ "action": "list" }))
        .await
        .ok()?;
    refusal::page_url(&tabs)
}

/// Types `login` into the page `agent`'s `pilot` browser shows, if it is
/// still on `origin`. Nothing Playwright answers leaves here: its reply
/// repeats the function, values and all. Unless the page surely took
/// nothing, the browser hides the password in every reply from then on (a
/// snapshot shows each field's value).
pub async fn fill_page(
    agent: &Agent,
    pilot: &str,
    origin: &str,
    login: &Login,
) -> Result<Filled, String> {
    let script = fill_login::script(origin, login);
    let mut pool = POOL.lock().await;
    let instance = ensure(&mut pool, agent, pilot).await?;
    let call = json!({ "function": script.as_str() });
    let refused = || "The page didn't take the login".to_string();
    let filled = match run_tool(instance, "browser_evaluate", &call).await {
        Ok((reply, _)) => {
            let reply = Zeroizing::new(reply);
            Filled::of(&reply).ok_or_else(refused)
        }
        Err(_) => Err(refused()),
    };
    if fill_login::may_have_typed(&filled) {
        instance.masks.add_filled(origin, &login.password);
        instance.output.scrub(&instance.masks);
    }
    filled
}

/// Of `refused`, the hosts the page itself asked for, by its own list of
/// requests: Chrome's background connections (sign-in, autofill) aren't
/// the page's and never reach a card. All of them if the list can't be read.
async fn asked_by_the_page(instance: &mut Instance, refused: Vec<String>) -> Vec<String> {
    match run_tool(instance, "browser_network_requests", &json!({})).await {
        Ok((requests, false)) => refused
            .into_iter()
            .filter(|host| names_host(&requests, host))
            .collect(),
        _ => refused,
    }
}

/// Whether a request list names a URL on `host` (`https://host/…`)
fn names_host(requests: &str, host: &str) -> bool {
    ["/", ":", "?", "#"].iter().any(|after| {
        requests
            .to_ascii_lowercase()
            .contains(&format!("://{host}{after}"))
    })
}

/// Of the hosts the proxy refused while a call ran, those Nandi can ask the
/// person about: not allowed yet (a page may have been allowed them since),
/// and every applying policy leaves them whole
fn needed_hosts(
    store: &RepoStore,
    agent: &str,
    allowed: &Capabilities,
    refused: Vec<String>,
) -> Vec<String> {
    refused
        .into_iter()
        .filter(|host| !allowed.allows_tunnel(host, 443))
        .filter(|host| {
            crate::services::policies::admits_hosts(store, agent, std::slice::from_ref(host))
        })
        .collect()
}

/// What the agent reads after a call whose page needed `needed` hosts it
/// may not open yet, or a navigation that timed out with nothing refused
fn needed_note(tool: &str, needed: &[String], is_error: bool, content: &str) -> Option<String> {
    if !needed.is_empty() {
        let list = needed.join(", ");
        let what = if is_error {
            "The page couldn't open"
        } else {
            "Parts of the page didn't load"
        };
        return Some(format!(
            "\n### Sites this page needs\n{what}: it also needs {list}. Nandi refused those requests: they were not made, and the agent hasn't visited them. \
             Open the page again (the same browser_navigate call) and Nandi asks the person to allow them all in one card. \
             If they don't, carry on without them and say what was missing."
        ));
    }
    let timed_out = is_error
        && matches!(tool, "browser_navigate" | "browser_tabs")
        && content.contains("Timeout");
    timed_out.then(|| {
        format!(
            "\nNandi blocked nothing on this page: the site didn't finish opening within {} seconds. Try once more, or another page.",
            NAVIGATION_TIMEOUT_MS / 1000
        )
    })
}

/// One call to the browser's MCP server: `(content, is_error)`
async fn run_tool(
    instance: &mut Instance,
    tool: &str,
    args: &Value,
) -> Result<(String, bool), String> {
    let mut params = CallToolRequestParams::new(tool.to_string());
    params.arguments = args.as_object().cloned();
    let result = tokio::time::timeout(CALL_TIMEOUT, instance.service.call_tool(params)).await;
    instance.last_used = std::time::Instant::now();
    instance.unhealthy = !matches!(result, Ok(Ok(_)));
    // It may have written a snapshot or a console log into the work folder
    instance.output.scrub(&instance.masks);
    let result = result
        .map_err(|_| format!("'{tool}' timed out"))?
        .map_err(|e| format!("'{tool}' failed: {e}"))?;
    Ok(outcome(
        &serde_json::to_value(&result).unwrap_or_default(),
        Some(instance.output.dir()),
    ))
}

/// Where the page is and, for a call with a target, what the page calls
/// that control: a snapshot of just the target, else the tab list
async fn inspect(
    instance: &mut Instance,
    args: &Value,
) -> (Option<String>, Option<refusal::Element>) {
    let target = ["target", "startTarget"]
        .iter()
        .find_map(|key| args[*key].as_str())
        .filter(|t| !t.trim().is_empty());
    if let Some(target) = target {
        let look = json!({ "target": target, "depth": 1 });
        if let Ok((reply, false)) = run_tool(instance, "browser_snapshot", &look).await {
            if let Some(url) = refusal::page_url(&reply) {
                return (Some(url), refusal::element(&reply, target));
            }
        }
    }
    let tabs = run_tool(instance, "browser_tabs", &json!({ "action": "list" })).await;
    (
        tabs.ok().and_then(|(reply, _)| refusal::page_url(&reply)),
        None,
    )
}

/// Brings `agent`'s `pilot` browser window to the front, on its current tab
pub async fn bring_to_front(agent: &str, pilot: &str) -> Result<(), String> {
    let mut pool = POOL.lock().await;
    let instance = pool
        .get_mut(&(agent.to_string(), pilot.to_string()))
        .ok_or("its browser isn't open")?;
    let (tabs, _) = run_tool(instance, "browser_tabs", &json!({ "action": "list" })).await?;
    let index = refusal::current_tab(&tabs).unwrap_or(0);
    run_tool(
        instance,
        "browser_tabs",
        &json!({ "action": "select", "index": index }),
    )
    .await
    .map(|_| ())
}

/// The text blocks (images are files, not replies), with a page snapshot
/// Playwright wrote to `output` put back in its place, cut to size
fn outcome(result: &Value, output: Option<&Path>) -> (String, bool) {
    let is_error = result["isError"].as_bool().unwrap_or(false);
    let mut content = result["content"]
        .as_array()
        .map(|blocks| {
            blocks
                .iter()
                .filter_map(|b| b["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();
    if let Some(dir) = output {
        content = inline_snapshots(&content, dir);
    }
    if content.chars().count() > MAX_RESULT_CHARS {
        content = content.chars().take(MAX_RESULT_CHARS).collect();
        content.push_str("\n[… cut: take a snapshot of part of the page]");
    }
    (content, is_error)
}

/// Playwright MCP (0.0.83) writes the page snapshot of every action
/// (`browser_navigate`, `browser_click`, ...) to a file in its output folder
/// and replies with only a link, `- [Snapshot](page-….yml)`. The agent
/// can't open that file, so it never saw the page it opened (example.com's
/// heading went missing). The link becomes the snapshot itself, as an
/// explicit `browser_snapshot` replies. Only a file directly in `output`
/// is read; a link that names anything else stays as it is.
fn inline_snapshots(content: &str, output: &Path) -> String {
    const LINK: &str = "- [Snapshot](";
    content
        .lines()
        .map(|line| {
            let snapshot = line
                .strip_prefix(LINK)
                .and_then(|rest| rest.strip_suffix(')'))
                .and_then(|link| Path::new(link).file_name())
                .filter(|name| name.to_string_lossy().ends_with(".yml"))
                .and_then(|name| std::fs::read_to_string(output.join(name)).ok());
            match snapshot {
                Some(yaml) => format!("```yaml\n{}\n```", yaml.trim_end()),
                None => line.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The headless browser's Install: downloads [`IMAGE`] with the host's
/// Docker, each output line on `pilot://install_output`
pub async fn install_image(bus: &crate::services::events::EventBus) -> Result<(), String> {
    use crate::services::events;
    crate::services::images::pull::pull(IMAGE, |line| {
        events::emit(
            bus,
            &super::install::PilotInstallOutput {
                pilot_id: HEADLESS.to_string(),
                stream: "stdout",
                line: crate::audit::redact_text(line),
            },
        )
    })
    .await
    .map_err(|failure| failure.message())
}

/// Where each browser's install puts it ([`super::detect`])
pub fn probe(pilot_id: &str) -> Option<Probe> {
    match pilot_id {
        BROWSER => Some(Probe::NpmGlobal {
            package: PACKAGE_NAME,
            version: PACKAGE_VERSION,
        }),
        HEADLESS => Some(Probe::DockerImage(IMAGE)),
        _ => None,
    }
}

/// What the catalog lists: both browsers, any OS, one capability
pub fn definitions() -> Vec<PilotDefinition> {
    let definition = |id: &str, name: &str, install: String, description: &str| PilotDefinition {
        id: id.to_string(),
        name: name.to_string(),
        platform: "any".to_string(),
        install_command: install,
        // One browser per agent, started on its first use
        start_command: String::new(),
        mcp_port: 0,
        description: description.to_string(),
        capabilities: vec![super::catalog::BROWSER.to_string()],
    };
    vec![
        definition(
            BROWSER,
            "Browser",
            format!("npm install -g {PACKAGE}"),
            "A browser window agents drive while you watch (Playwright MCP, with your Chrome or Edge). Only the sites in an agent's Internet access open.",
        ),
        definition(
            HEADLESS,
            "Browser (headless)",
            format!("Downloads {IMAGE} with Docker"),
            "A browser agents drive in a sandbox, without a window (Playwright MCP). Only the sites in an agent's Internet access open.",
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::domain::capability::PilotOptions;

    #[test]
    fn an_untouched_window_closes_only_after_the_idle_limit() {
        let minutes = |m: u64| Duration::from_secs(m * 60);
        assert!(!should_close(false, true, false, minutes(29)));
        assert!(should_close(false, true, false, minutes(30)));
        // After an error the person may be looking around: longer
        assert!(!should_close(true, true, false, minutes(30)));
        assert!(!should_close(true, true, false, minutes(59)));
        assert!(should_close(true, true, false, minutes(60)));
        // No window, nothing to close
        assert!(!should_close(false, false, false, minutes(500)));
        // Left open for the person: never reaped, however long
        assert!(!should_close(false, true, true, minutes(500)));
        assert!(!should_close(true, true, true, minutes(500)));
    }

    #[test]
    fn an_idle_server_stops_only_without_a_window_open() {
        let minutes = |m: u64| Duration::from_secs(m * 60);
        assert!(!should_stop_server(false, minutes(29)));
        assert!(should_stop_server(false, minutes(30)));
        assert!(!should_stop_server(true, minutes(500)));
    }

    #[test]
    fn an_idle_server_is_kept_while_its_agent_has_a_run() {
        let minutes = |m: u64| Duration::from_secs(m * 60);
        assert!(server_may_stop(false, false, minutes(30)));
        assert!(!server_may_stop(false, true, minutes(500)));
        assert!(!server_may_stop(true, false, minutes(500)));
    }

    #[test]
    fn a_failed_call_is_remembered_until_one_works() {
        note_call("err-agent", true);
        assert!(after_error("err-agent"));
        note_call("err-agent", false);
        assert!(!after_error("err-agent"));
    }

    fn options(allow: &[&str]) -> PilotOptions {
        PilotOptions {
            allow: allow.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }
    }

    /// Seen live: "What is example.com's main heading?" got "There is no
    /// main heading", because the navigate reply held only a link to the
    /// snapshot file (Playwright MCP 0.0.83), not refs e2 to e6
    #[test]
    fn an_action_s_snapshot_file_is_read_back_into_its_reply() {
        let dir = tempfile::tempdir().unwrap();
        let page = "- generic [ref=e2]:\n  - heading \"Example Domain\" [level=1] [ref=e3]\n  - paragraph [ref=e4]: This domain is for use in documentation examples.\n  - paragraph [ref=e5]:\n    - link \"Learn more\" [ref=e6] [cursor=pointer]:\n      - /url: https://iana.org/domains/example\n";
        std::fs::write(dir.path().join("page-2026-12-03T10-00-00-000Z.yml"), page).unwrap();
        let reply = json!({
            "content": [{
                "type": "text",
                "text": "### Ran Playwright code\n### Page\n- Page URL: https://example.com/\n- Page Title: Example Domain\n### Snapshot\n- [Snapshot](browser/page-2026-12-03T10-00-00-000Z.yml)"
            }]
        });
        let (content, is_error) = outcome(&reply, Some(dir.path()));
        assert!(!is_error);
        assert!(!content.contains("[Snapshot]("), "{content}");
        assert!(
            content.contains("### Snapshot\n```yaml\n- generic [ref=e2]:"),
            "{content}"
        );
        assert!(content.contains("heading \"Example Domain\" [level=1] [ref=e3]"));
        assert!(content.contains("[ref=e6]"));
        assert_eq!(
            refusal::page_url(&content).as_deref(),
            Some("https://example.com/")
        );

        // A link to a file that isn't there, or outside the folder's own
        // files, stays a link
        for link in [
            "- [Snapshot](page-gone.yml)",
            "- [Snapshot](../secrets.txt)",
        ] {
            let reply = json!({ "content": [{ "type": "text", "text": link }] });
            assert_eq!(outcome(&reply, Some(dir.path())).0, link);
        }
        // An explicit snapshot (already inline) is left as it is
        let text = "### Snapshot\n```yaml\n- heading \"A\" [ref=e1]\n```";
        let inline = json!({ "content": [{ "type": "text", "text": text }] });
        assert_eq!(outcome(&inline, Some(dir.path())).0, text);
    }

    #[test]
    fn identities_name_the_agent() {
        assert_eq!(identity(HEADLESS, "writer"), "browser-headless:writer");
        assert_eq!(agent_of_identity("browser-headless:writer"), Some("writer"));
        assert_eq!(agent_of_identity("browser:writer"), Some("writer"));
        for not in ["writer", "connector:x", "browser:", "browserx:writer"] {
            assert_eq!(agent_of_identity(not), None, "{not}");
        }
    }

    #[test]
    fn reading_and_moving_never_ask_and_the_rest_asks_unless_allowed() {
        let none: [String; 0] = [];
        let act = |tool: &str, args: Value, read_only: bool| action(tool, &args, read_only, &none);
        assert_eq!(act("browser_snapshot", json!({}), true), Action::Read);
        assert_eq!(
            act("browser_navigate", json!({"url": "https://a"}), false),
            Action::Navigate
        );
        assert_eq!(
            act("browser_click", json!({"element": "Next page link"}), false),
            Action::Interact
        );
        assert_eq!(
            act("browser_click", json!({"element": "Submit button"}), false),
            Action::Submit
        );
        assert_eq!(
            act("browser_click", json!({"element": "Place order"}), false),
            Action::Pay
        );
        assert_eq!(
            act(
                "browser_click",
                json!({"element": "Download report"}),
                false
            ),
            Action::Upload
        );
        // Whole words only
        assert_eq!(
            act(
                "browser_click",
                json!({"element": "Posted comments tab"}),
                false
            ),
            Action::Interact
        );
        assert_eq!(
            act(
                "browser_type",
                json!({"element": "Search", "text": "x", "submit": true}),
                false
            ),
            Action::Submit
        );
        assert_eq!(
            act("browser_press_key", json!({"key": "Enter"}), false),
            Action::Submit
        );
        assert_eq!(
            act("browser_file_upload", json!({"paths": []}), false),
            Action::Upload
        );
        assert_eq!(
            act(
                "browser_type",
                json!({"element": "Password field", "text": "x"}),
                false
            ),
            Action::Secret
        );
        let secret = ["SITE_PASSWORD".to_string()];
        assert_eq!(
            action(
                "browser_fill_form",
                &json!({"fields": [{"name": "Account", "value": "SITE_PASSWORD"}]}),
                false,
                &secret
            ),
            Action::Secret
        );

        assert!(!needs_approval(Action::Read, None));
        assert!(!needs_approval(Action::Navigate, None));
        for kind in [
            Action::Interact,
            Action::Submit,
            Action::Secret,
            Action::Upload,
            Action::Pay,
        ] {
            assert!(needs_approval(kind, None), "{kind:?}");
        }
        // Auto mode: agent.md allows them
        let auto = options(&["interact", "submit", "secrets"]);
        assert!(!needs_approval(Action::Interact, Some(&auto)));
        assert!(!needs_approval(Action::Submit, Some(&auto)));
        assert!(!needs_approval(Action::Secret, Some(&auto)));
        assert!(
            needs_approval(Action::Pay, Some(&auto)),
            "paying is its own allow"
        );
        assert!(needs_approval(Action::Upload, Some(&auto)));
    }

    fn sites(hosts: &[&str]) -> Capabilities {
        serde_yaml::from_str(&format!(
            "network:\n  allow:\n{}",
            hosts
                .iter()
                .map(|h| format!("    - host: \"{h}\"\n"))
                .collect::<String>()
        ))
        .unwrap()
    }

    #[test]
    fn only_allowed_sites_open() {
        let allowed = sites(&["example.com", "*.rust-lang.org"]);
        assert!(allowed_url(&allowed, "https://example.com/x").is_ok());
        assert!(allowed_url(&allowed, "https://doc.rust-lang.org/").is_ok());
        assert!(allowed_url(&allowed, "about:blank").is_ok());
        let refused = allowed_url(&allowed, "https://evil.example/").unwrap_err();
        assert!(
            refused.contains("isn't one of this agent's allowed sites"),
            "{refused}"
        );
        assert!(allowed_url(&allowed, "http://localhost:8080/").is_err());
        assert!(allowed_url(&allowed, "file:///etc/passwd").is_err());
        assert!(allowed_url(&allowed, "not a url").is_err());
        assert!(allowed_url(&sites(&[]), "https://example.com").is_err());
    }

    #[test]
    fn the_config_routes_everything_through_the_proxy() {
        let secrets = HashMap::from([("SITE_PASSWORD".to_string(), "hunter2".to_string())]);
        let settings = config(
            Mode::Container,
            User::Agent,
            "http://nandi-egress:11435",
            ProxySignIn::Token("tok"),
            "/profile",
            "/agent/workdir/browser",
            &secrets,
        );
        let launch = &settings["browser"]["launchOptions"];
        assert_eq!(launch["headless"], true);
        assert_eq!(launch["proxy"]["server"], "http://nandi-egress:11435");
        assert_eq!(launch["proxy"]["password"], "tok");
        assert_eq!(launch["proxy"]["bypass"], "<-loopback>");
        let args: Vec<&str> = launch["args"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(args.contains(&"--force-webrtc-ip-handling-policy=disable_non_proxied_udp"));
        for flag in [
            "--disable-background-networking",
            "--disable-quic",
            "--dns-over-https-mode=off",
        ] {
            assert!(args.contains(&flag), "{flag}");
        }
        assert!(!args.contains(&"--test-type"), "no window, no warning bar");
        assert_eq!(settings["browser"]["userDataDir"], "/profile");
        assert_eq!(settings["secrets"]["SITE_PASSWORD"], "hunter2");
        assert_eq!(settings["imageResponses"], "omit");
        assert_eq!(
            settings["timeouts"]["navigation"], NAVIGATION_TIMEOUT_MS,
            "a page that hangs says so well before Playwright's 60 s"
        );

        let window = config(
            Mode::Window("msedge"),
            User::Agent,
            "http://127.0.0.1:1",
            ProxySignIn::Door,
            "p",
            "o",
            &HashMap::new(),
        );
        assert_eq!(window["browser"]["launchOptions"]["headless"], false);
        assert_eq!(window["browser"]["launchOptions"]["channel"], "msedge");
        assert!(window["browser"]["launchOptions"]["args"]
            .as_array()
            .unwrap()
            .contains(&Value::from("--test-type")));
        assert_eq!(
            window["browser"]["launchOptions"]["ignoreDefaultArgs"],
            json!(["--password-store=basic", "--use-mock-keychain"]),
            "saved passwords stay in the system keychain"
        );
    }

    fn launch_args(settings: &Value) -> Vec<String> {
        settings["browser"]["launchOptions"]["args"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|a| a.as_str().map(str::to_string))
            .collect()
    }

    /// Every way a browser starts, the person's window included: none
    /// without the egress proxy, and loopback and WebRTC through it. A
    /// browser on this computer signs in by its door, never a proxy
    /// password: Chrome's own connections would meet a 407 nobody answers,
    /// and a page on the same host (Google) would hang behind them
    #[test]
    fn every_launch_goes_through_the_proxy() {
        let launches = [
            (Mode::Container, User::Agent),
            (Mode::Window("chrome"), User::Agent),
            (Mode::Window("msedge"), User::Agent),
            (Mode::Window("chrome"), User::Person),
            (Mode::Window("msedge"), User::Person),
        ];
        for (mode, user) in launches {
            let sign_in = match mode {
                Mode::Container => ProxySignIn::Token("tok"),
                Mode::Window(_) => ProxySignIn::Door,
            };
            let settings = config(
                mode,
                user,
                "http://127.0.0.1:11435",
                sign_in,
                "/p",
                "/o",
                &HashMap::new(),
            );
            let launch = &settings["browser"]["launchOptions"];
            assert_eq!(
                launch["proxy"]["server"], "http://127.0.0.1:11435",
                "{mode:?} {user:?}"
            );
            match mode {
                Mode::Container => {
                    assert_eq!(launch["proxy"]["username"], "nandi");
                    assert_eq!(launch["proxy"]["password"], "tok", "the token signs in");
                }
                Mode::Window(_) => {
                    assert!(launch["proxy"].get("username").is_none(), "{user:?}");
                    assert!(
                        launch["proxy"].get("password").is_none(),
                        "no proxy sign-in to answer: {user:?}"
                    );
                }
            }
            assert_eq!(launch["proxy"]["bypass"], "<-loopback>");
            let args = launch_args(&settings);
            assert!(args.contains(&"--proxy-bypass-list=<-loopback>".to_string()));
            assert!(args.contains(
                &"--force-webrtc-ip-handling-policy=disable_non_proxied_udp".to_string()
            ));
        }
    }

    #[test]
    fn agents_run_with_extensions_off_and_the_person_keeps_theirs() {
        let shared = |user| {
            config(
                Mode::Window("chrome"),
                user,
                "http://127.0.0.1:1",
                ProxySignIn::Door,
                "/h/.nandi/local/browser/profiles/chrome/profile",
                "o",
                &HashMap::new(),
            )
        };
        let agent = shared(User::Agent);
        assert!(launch_args(&agent).contains(&NO_EXTENSIONS.to_string()));
        assert_eq!(
            agent["browser"]["launchOptions"]["ignoreDefaultArgs"],
            json!(profiles::PLAIN_STORE_ARGS),
            "Playwright's own --disable-extensions stays"
        );
        let person = shared(User::Person);
        assert!(!launch_args(&person).contains(&NO_EXTENSIONS.to_string()));
        assert_eq!(
            person["browser"]["launchOptions"]["ignoreDefaultArgs"],
            json!([
                "--password-store=basic",
                "--use-mock-keychain",
                NO_EXTENSIONS,
                "--enable-automation"
            ]),
            "passwords stay in the keychain; the person's extensions run"
        );
        assert_eq!(
            person["browser"]["userDataDir"],
            "/h/.nandi/local/browser/profiles/chrome/profile"
        );
        assert_eq!(person["secrets"], json!({}), "no agent's secrets");
        let container = config(
            Mode::Container,
            User::Agent,
            "http://e:1",
            ProxySignIn::Token("t"),
            "/profile",
            "o",
            &HashMap::new(),
        );
        assert!(launch_args(&container).contains(&NO_EXTENSIONS.to_string()));
    }

    #[test]
    fn the_container_is_microsoft_s_image_on_the_agents_network() {
        let args = container_args(
            "n",
            HEADLESS,
            "writer",
            Path::new("/b"),
            Path::new("/b/profile"),
            Path::new("/w"),
        );
        let joined = args.join(" ");
        assert!(joined.contains(&format!(
            "--network={}",
            crate::services::egress::relay::agent_network()
        )));
        assert!(joined.contains("--cap-drop=ALL --security-opt=no-new-privileges"));
        assert!(joined.contains("--pids-limit=512 --memory=2048m"));
        assert!(joined.contains("--shm-size=1024m"));
        assert!(joined.contains("--mount type=bind,source=/b,target=/config,readonly"));
        assert!(joined.ends_with(&format!("{IMAGE} --config {CONTAINER_CONFIG}")));
        assert!(!joined.contains("tok"), "no token on the command line");
    }

    #[test]
    fn the_probes_look_for_the_pinned_install() {
        assert_eq!(PACKAGE, format!("{PACKAGE_NAME}@{PACKAGE_VERSION}"));
        assert!(IMAGE.ends_with(&format!(":v{PACKAGE_VERSION}")));
        assert_eq!(
            probe(BROWSER),
            Some(Probe::NpmGlobal {
                package: "@playwright/mcp",
                version: "0.0.83"
            })
        );
        assert_eq!(probe(HEADLESS), Some(Probe::DockerImage(IMAGE)));
        assert_eq!(probe("opendesk"), None);
    }

    #[test]
    fn the_catalog_lists_both_browsers() {
        let ids: Vec<String> = definitions().into_iter().map(|d| d.id).collect();
        assert_eq!(ids, [BROWSER, HEADLESS]);
        assert!(definitions()[1].install_command.contains(IMAGE));
        // Never a shell `docker pull`: Install uses `install_image`
        assert!(!definitions()[1].install_command.contains("docker pull"));
        assert!(definitions()[0].install_command.contains(PACKAGE));
    }

    #[test]
    fn profiles_live_under_local_never_the_repo() {
        let home = Path::new("/home/u/.nandi");
        let profile = profile_dir(&home.join("local"), "cos", BROWSER);
        assert_eq!(
            profile,
            Path::new("/home/u/.nandi/local/browser/cos/browser/profile")
        );
        assert!(!profile.starts_with(home.join("repo")));
    }

    #[tokio::test]
    async fn signing_out_clears_only_that_profile() {
        let local = tempfile::tempdir().unwrap();
        let mine = profile_dir(local.path(), "cos", BROWSER);
        let other = profile_dir(local.path(), "shopper", BROWSER);
        for dir in [&mine, &other] {
            std::fs::create_dir_all(dir.join("Default")).unwrap();
            std::fs::write(dir.join("Default/Cookies"), "c").unwrap();
        }
        assert!(clear_profile(local.path(), "cos", BROWSER).await.unwrap());
        assert!(!mine.exists());
        assert!(browser_base(local.path(), "cos", BROWSER).exists());
        assert!(other.join("Default/Cookies").exists(), "others stay");
        assert!(
            !clear_profile(local.path(), "cos", BROWSER).await.unwrap(),
            "nothing left to clear"
        );
    }

    #[test]
    fn a_screenshot_is_refused_while_the_page_shows_a_filled_password() {
        let page = Some("https://github.com/login");
        // Not filled: no check at all
        let mut masks = Masks::new(&HashMap::new());
        assert!(matches!(screenshot_check(&masks, page), Ok(None)));
        assert!(matches!(screenshot_check(&masks, None), Ok(None)));
        // Filled: the check runs on that origin, with the password in it
        masks.add_filled("https://github.com", "hunter2");
        let script = screenshot_check(&masks, page).unwrap().unwrap();
        assert!(script.contains(r#"secrets = ["hunter2"]"#), "{}", *script);
        // Another origin was never given it; a page it can't read is refused
        assert!(matches!(
            screenshot_check(&masks, Some("https://example.com/")),
            Ok(None)
        ));
        assert_eq!(
            screenshot_check(&masks, None).err().as_deref(),
            Some(SHOWN_REFUSAL)
        );
        assert_eq!(
            screenshot_check(&masks, Some("nonsense")).err().as_deref(),
            Some(SHOWN_REFUSAL)
        );
        // Visible: refused; not visible: allowed; an error, a moved page or
        // an answer it can't read: refused
        assert_eq!(
            screenshot_refused(&Ok(Shown::Visible)).as_deref(),
            Some(SHOWN_REFUSAL)
        );
        assert_eq!(screenshot_refused(&Ok(Shown::Hidden)), None);
        assert_eq!(screenshot_refused(&Err(())).as_deref(), Some(SHOWN_REFUSAL));
        assert_eq!(
            screenshot_refused(&Ok(Shown::Moved)).as_deref(),
            Some(SHOWN_REFUSAL)
        );
    }

    #[test]
    fn find_is_refused_after_a_fill_for_the_rest_of_the_browser_s_life() {
        let mut masks = Masks::new(&HashMap::new());
        assert_eq!(refused_after_fill("browser_find", &masks), None);
        masks.add_filled("https://github.com", "hunter2");
        let refused = refused_after_fill("browser_find", &masks).unwrap();
        assert!(refused.contains("browser_snapshot"), "{refused}");
        assert_eq!(refused_after_fill("browser_snapshot", &masks), None);
        assert_eq!(refused_after_fill("browser_click", &masks), None);
        // A restarted browser starts without the fill
        let fresh = Masks::new(&HashMap::new());
        assert_eq!(refused_after_fill("browser_find", &fresh), None);
    }

    #[test]
    fn secret_values_and_filled_passwords_never_reach_a_reply() {
        let secrets = HashMap::from([
            ("SITE_PASSWORD".to_string(), "hunter2-xyz".to_string()),
            ("EMPTY".to_string(), String::new()),
        ]);
        let mut masks = Masks::new(&secrets);
        masks.add_filled("https://github.com", r#"pa"ss\word"#);
        // A snapshot quotes a value with a quote or backslash in it
        let reply = "- textbox \"Password\" [value=hunter2-xyz]\n\
                     - textbox \"Lock box\": \"pa\\\"ss\\\\word\""
            .to_string();
        let masked = masks.apply(reply.clone());
        assert!(
            !masked.contains("hunter2-xyz") && !masked.contains(r#"ss\"#),
            "{masked}"
        );
        assert!(masked.contains("[value=[SITE_PASSWORD]]"));
        assert!(masked.contains(r#": "[LOCK_BOX_PASSWORD]""#), "{masked}");
        // Another agent's browser, or this one restarted, starts from its
        // secrets alone: the filled password went with the old one
        let fresh = Masks::new(&secrets).apply(reply);
        assert!(
            fresh.contains(r#"ss\\word"#) && !fresh.contains("hunter2-xyz"),
            "{fresh}"
        );
    }

    /// The reply names the hosts the proxy refused while the page loaded
    /// and how the person is asked; a navigation that only timed out says
    /// Nandi blocked nothing. Either way it comes back well before 60 s.
    #[test]
    fn a_page_s_refused_hosts_are_named_in_the_reply() {
        let needed = vec![
            "www.gstatic.com".to_string(),
            "encrypted-tbn0.gstatic.com".to_string(),
        ];
        let loaded = needed_note("browser_navigate", &needed, false, "### Page").unwrap();
        assert!(loaded.contains("Parts of the page didn't load"), "{loaded}");
        assert!(loaded.contains("www.gstatic.com, encrypted-tbn0.gstatic.com"));
        assert!(loaded.contains("in one card"), "{loaded}");
        let failed = needed_note("browser_navigate", &needed, true, "net::ERR_TUNNEL").unwrap();
        assert!(failed.contains("The page couldn't open"), "{failed}");

        let timeout = "### Error\nTimeoutError: browserBackend.callTool: Timeout 20000ms exceeded.";
        let quiet = needed_note("browser_navigate", &[], true, timeout).unwrap();
        assert!(quiet.contains("Nandi blocked nothing"), "{quiet}");
        assert!(quiet.contains("20 seconds"), "{quiet}");
        assert!(needed_note("browser_navigate", &[], false, "### Page").is_none());
        assert!(needed_note("browser_click", &[], true, timeout).is_none());
        const { assert!(NAVIGATION_TIMEOUT_MS < 60_000) };
    }

    /// Only hosts the page asked for count, not Chrome's own connections
    #[test]
    fn the_page_s_own_requests_name_its_hosts() {
        let requests = "1. [GET] https://www.google.com/ => [200] OK
                        2. [GET] https://www.gstatic.com/og/a.js => [FAILED] net::ERR_TUNNEL_CONNECTION_FAILED
                        3. [GET] https://Encrypted-Tbn0.gstatic.com?q=1 => [FAILED]";
        assert!(names_host(requests, "www.gstatic.com"));
        assert!(names_host(requests, "encrypted-tbn0.gstatic.com"));
        assert!(
            !names_host(requests, "gstatic.com"),
            "a parent isn't the host"
        );
        assert!(!names_host(requests, "accounts.google.com"), "Chrome's own");
    }

    /// Only hosts Nandi can ask about are named: not one allowed already,
    /// nor one past a policy's network ceiling
    #[tokio::test]
    async fn only_hosts_a_person_can_allow_are_needed() {
        use crate::services::domain::EntityKind;
        let state = crate::services::AppState::for_tests(vec![]);
        let path = state.store().layout().agent_md_path("shopper");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "---\nname: Shopper\npilots: [browser]\nnetwork:\n  allow:\n    - host: www.google.com\n---\nShop.\n",
        )
        .unwrap();
        state.store().commit(EntityKind::Agent, "shopper").unwrap();
        let policies = state.store().layout().policies_dir();
        std::fs::create_dir_all(&policies).unwrap();
        std::fs::write(
            policies.join("google-only.md"),
            "---\napplies_to: [agent:shopper]\nnetwork: { allow: [{ host: '*.google.com' }, { host: '*.gstatic.com' }] }\n---\nWhy.\n",
        )
        .unwrap();
        let allowed = state.store().skill("shopper").unwrap().capabilities;
        let needed = needed_hosts(
            state.store(),
            "shopper",
            &allowed,
            vec![
                "www.google.com".to_string(),
                "www.gstatic.com".to_string(),
                "tracker.example".to_string(),
            ],
        );
        assert_eq!(needed, ["www.gstatic.com"]);
    }

    #[test]
    fn backups_leave_out_every_browser_profile() {
        let local = Path::new("/h/.nandi/local");
        let exclude = |folder: &str| profile_backup_exclude(Path::new(folder), local);
        assert_eq!(
            exclude("/h/.nandi").as_deref(),
            Some("local/browser/*/*/profile/*")
        );
        assert_eq!(
            exclude("/h/.nandi/local").as_deref(),
            Some("browser/*/*/profile/*")
        );
        assert_eq!(
            exclude("/h/.nandi/local/browser").as_deref(),
            Some("*/*/profile/*")
        );
        assert_eq!(
            exclude("/h/.nandi/local/browser/cos").as_deref(),
            Some("*/profile/*")
        );
        assert_eq!(
            exclude("/h/.nandi/local/browser/cos/browser").as_deref(),
            Some("profile/*")
        );
        assert_eq!(
            exclude("/h/.nandi/local/browser/cos/browser/profile/Default").as_deref(),
            Some("*")
        );
        assert_eq!(
            exclude("/h/.nandi/local/browser/profiles").as_deref(),
            Some("*/profile/*"),
            "My Nandi browser's profiles stay out too"
        );
        assert_eq!(
            exclude("/h/.nandi/local/browser/profiles/chrome").as_deref(),
            Some("profile/*")
        );
        assert_eq!(exclude("/h/Documents"), None);
        assert_eq!(exclude("/h/.nandi/repo"), None);
    }
    #[test]
    fn a_challenged_page_is_kept_until_the_sign_in_went_through() {
        assert_eq!(challenged_page("basic-agent", HEADLESS), None);
        set_challenged("basic-agent", HEADLESS, Some("https://wiki.corp.example/"));
        assert_eq!(
            challenged_page("basic-agent", HEADLESS).as_deref(),
            Some("https://wiki.corp.example/")
        );
        assert_eq!(challenged_page("basic-agent", BROWSER), None);
        set_challenged("basic-agent", HEADLESS, None);
        assert_eq!(challenged_page("basic-agent", HEADLESS), None);
    }

    #[test]
    fn the_agent_can_never_run_the_script_that_answers_a_sign_in() {
        assert!(HIDDEN_TOOLS.contains(&"browser_run_code_unsafe"));
    }
}
