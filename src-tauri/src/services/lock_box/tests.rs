//! The Lock box's rules, each at release time: the agent, the site, the
//! lock level, and the record. Shared helpers for the proxy's tests too.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use reqwest::Url;

use super::entries::{add_entry, delete_entry, update_entry, EntryChange, NewEntry};
use super::unlock::{SystemUnlock, UnlockOutcome};
use super::*;
use crate::db::ApprovalRow;
use crate::model::{ApprovalDecision, ApprovalStatus};
use crate::services::domain::lock_box::{EntryKind, KeyAuth, KeyHeader};
use crate::services::domain::lock_box_vault::SealedKind;
use crate::services::domain::{Agent, AgentId, EntityKind};
use crate::services::events::RunContext;
use crate::services::pilots::fill_login::SignInUse;
use crate::services::repos::Repository;

/// The agent the helpers set up, and the one `events::tests::started` runs
pub(crate) const AGENT: &str = "writer";
pub(crate) const VALUE: &str = "ghp_lockbox_test_value_5f3a9c1e7b";
/// The box's password in tests
pub(crate) const BOX_PASSWORD: &str = "a long test password for the box";

/// A core with the agent `writer` (allowed to reach api.github.com)
pub(crate) fn state_with_agent() -> AppState {
    let state = AppState::for_tests(Vec::new());
    let layout = state.store().layout().clone();
    std::fs::create_dir_all(&layout.root).unwrap();
    git2::Repository::init(&layout.root).unwrap();
    state.store().load().unwrap();
    for (id, name) in [(AGENT, "Writer"), ("reviewer", "Reviewer")] {
        let agent = Agent::from_agent_md(
            AgentId::parse(id).unwrap(),
            &format!(
                "---\nname: {name}\nnetwork:\n  allow:\n    - host: api.github.com\n---\nWrite.\n"
            ),
        )
        .unwrap();
        state.store().repos().agents.save(&agent).unwrap();
        state.store().commit(EntityKind::Agent, id).unwrap();
    }
    state
}

pub(crate) fn rules(hosts: &[&str], lock: LockLevel) -> KeyRules {
    KeyRules {
        kind: EntryKind::Token,
        hosts: hosts.iter().map(|h| h.to_string()).collect(),
        agents: vec![AGENT.to_string()],
        lock,
        unlock_minutes: 15,
        header: Some(KeyHeader {
            name: "authorization".into(),
            prefix: "Bearer ".into(),
        }),
        auth: KeyAuth::Header,
    }
}

/// Sets the box up if it isn't, and unlocks it for 240 minutes (with no
/// second step), so a test that moves the clock past a key's 15 minutes
/// keeps it open
pub(crate) async fn open_the_box(state: &AppState) {
    if !vault::status(state).await.unwrap().set_up {
        let phrase = vault::start_setup(state, BOX_PASSWORD.into())
            .await
            .unwrap();
        let words = phrase
            .ask
            .iter()
            .map(|place| phrase.words[*place as usize - 1].clone())
            .collect();
        vault::finish_setup(state, words).await.unwrap();
    }
    vault::set_unlock_minutes(state, 240).await.unwrap();
    // The box's own second step isn't what these tests are about: the OS
    // prompt a test set up stays for its keys
    let unlocker = state.lock_box().unlocker();
    state
        .lock_box()
        .set_unlocker(Arc::new(super::unlock::NoUnlock));
    vault::unlock(state, BOX_PASSWORD.into()).await.unwrap();
    state.lock_box().set_unlocker(unlocker);
}

/// Adds a key with [`VALUE`], opening the box first if it is locked
pub(crate) async fn add_key(state: &AppState, name: &str, rules: KeyRules) {
    if state.lock_box().box_key().is_none() {
        open_the_box(state).await;
    }
    add_entry(state, new_key(name, VALUE, rules)).await.unwrap();
}

/// An API key or token to add, named `name`
pub(crate) fn new_key(name: &str, value: &str, rules: KeyRules) -> NewEntry {
    NewEntry {
        kind: rules.kind,
        name: Some(name.into()),
        title: None,
        username: None,
        value: value.into(),
        url: None,
        notes: None,
        rules,
    }
}

/// The username and password of the logins [`basic_login`] makes
pub(crate) const BASIC_USER: &str = "ada";
pub(crate) const BASIC_PASSWORD: &str = "pw-basic-7d41e9c3";

/// A login named `name` for agents' HTTP basic requests, bound to `site`
pub(crate) fn basic_login(name: &str, site: &str, lock: LockLevel) -> NewEntry {
    NewEntry {
        kind: EntryKind::Login,
        name: Some(name.into()),
        title: Some("Internal API".into()),
        username: Some(BASIC_USER.into()),
        value: BASIC_PASSWORD.into(),
        url: Some(format!("https://{site}")),
        notes: None,
        rules: KeyRules {
            kind: EntryKind::Login,
            hosts: Vec::new(),
            agents: vec![AGENT.to_string()],
            lock,
            unlock_minutes: 15,
            header: None,
            auth: KeyAuth::Basic,
        },
    }
}

/// Adds [`basic_login`], opening the box first if it is locked
pub(crate) async fn add_basic_login(state: &AppState, name: &str, site: &str, lock: LockLevel) {
    if state.lock_box().box_key().is_none() {
        open_the_box(state).await;
    }
    add_entry(state, basic_login(name, site, lock))
        .await
        .unwrap();
}

/// The base64 of `user:pass` for [`BASIC_USER`] and [`BASIC_PASSWORD`]
pub(crate) fn basic_base64() -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(format!("{BASIC_USER}:{BASIC_PASSWORD}"))
}

/// The ID of the entry named `name`
pub(crate) async fn id_of(state: &AppState, name: &str) -> String {
    row(state, name).await.unwrap().unwrap().id
}

/// What the keychain holds for the entry named `name` (sealed)
pub(crate) async fn keychain_of(state: &AppState, name: &str) -> Option<String> {
    let found = row(state, name).await.unwrap()?;
    state
        .secrets()
        .get(&keychain_entry(&found.keychain_id))
        .unwrap()
}

/// A change of the entry `id` to `name` and `rules`; its secrets stay as they are
pub(crate) fn change(id: &str, name: &str, rules: KeyRules) -> EntryChange {
    EntryChange {
        id: id.into(),
        name: Some(name.into()),
        title: None,
        username: None,
        value: None,
        url: None,
        notes: None,
        rules,
    }
}

/// New rules for the key named `name`, its value and name as they were
pub(crate) async fn change_rules(
    state: &AppState,
    name: &str,
    rules: KeyRules,
) -> Result<(), String> {
    let id = id_of(state, name).await;
    update_entry(state, change(&id, name, rules)).await
}

pub(crate) async fn start_run(state: &AppState) -> RunContext {
    crate::services::events::tests::started(state.bus(), &uuid::Uuid::new_v4().to_string()).await
}

/// The key approval the run is waiting on
pub(crate) async fn pending_key_approval(state: &AppState, run_id: &str) -> ApprovalRow {
    for _ in 0..500 {
        let id = run_id.to_string();
        let rows = state
            .db()
            .call(move |conn| db::pending_approvals_for_run(conn, &id))
            .await
            .unwrap();
        if let Some(row) = rows.into_iter().find(approvals::is_lock_box_approval) {
            return row;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("no key approval was asked");
}

/// This month's decisions file
pub(crate) fn decisions(state: &AppState) -> String {
    let month = chrono::Utc::now().format("%Y-%m").to_string();
    state
        .store()
        .repos()
        .decisions
        .read(&month)
        .unwrap()
        .unwrap_or_default()
}

fn url(text: &str) -> Url {
    Url::parse(text).unwrap()
}

/// The OS prompt, answered by the test
struct FakeUnlock {
    name: Option<&'static str>,
    outcome: Mutex<UnlockOutcome>,
    asked: AtomicUsize,
    messages: Mutex<Vec<String>>,
}

impl FakeUnlock {
    fn new(name: Option<&'static str>, outcome: UnlockOutcome) -> Arc<Self> {
        Arc::new(Self {
            name,
            outcome: Mutex::new(outcome),
            asked: AtomicUsize::new(0),
            messages: Mutex::default(),
        })
    }

    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl SystemUnlock for FakeUnlock {
    async fn available(&self) -> Option<&'static str> {
        self.name
    }

    async fn verify(&self, message: &str) -> UnlockOutcome {
        self.asked.fetch_add(1, Ordering::SeqCst);
        self.messages.lock().unwrap().push(message.to_string());
        *self.outcome.lock().unwrap()
    }
}

#[tokio::test]
async fn a_key_s_value_goes_into_the_keychain_and_never_comes_back_out() {
    let state = state_with_agent();
    add_key(
        &state,
        "github",
        rules(&["api.github.com"], LockLevel::Open),
    )
    .await;
    // Sealed with the box key: the keychain doesn't hold it in plain form
    let sealed = keychain_of(&state, "github").await.unwrap();
    assert!(sealed.starts_with("v1."), "{sealed}");
    assert!(!sealed.contains(VALUE));
    let shown = serde_json::to_string(&overview(&state).await.unwrap()).unwrap();
    assert!(shown.contains("\"github\""), "{shown}");
    assert!(shown.contains("\"stored\":true"), "{shown}");
    assert!(!shown.contains(VALUE), "the page never gets the value");
    // A key of the same name isn't replaced
    let again = add_entry(
        &state,
        new_key(
            "GitHub",
            "other",
            rules(&["api.github.com"], LockLevel::Open),
        ),
    )
    .await;
    assert!(again.unwrap_err().contains("already an entry named"));
    assert_eq!(keychain_of(&state, "github").await, Some(sealed));
    // Debug output of what came in hides it too
    let debug = format!("{:?}", new_key("x", VALUE, rules(&[], LockLevel::Ask)));
    assert!(!debug.contains(VALUE), "{debug}");
    state.shutdown();
}

#[tokio::test]
async fn a_key_needs_a_value_known_agents_and_valid_rules() {
    let state = state_with_agent();
    open_the_box(&state).await;
    let new = |value: &str, rules: KeyRules| new_key("k", value, rules);
    let bad = [
        new("", rules(&["api.github.com"], LockLevel::Ask)),
        new("a\nb", rules(&["api.github.com"], LockLevel::Ask)),
        new("v", rules(&["*.com"], LockLevel::Ask)),
        new(
            "v",
            KeyRules {
                agents: vec!["nobody-here".into()],
                ..rules(&["api.github.com"], LockLevel::Ask)
            },
        ),
    ];
    for key in bad {
        assert!(add_entry(&state, key).await.is_err());
    }
    assert!(overview(&state).await.unwrap().entries.is_empty());
    state.shutdown();
}

#[tokio::test]
async fn deleting_a_key_removes_its_keychain_entry() {
    let state = state_with_agent();
    add_key(
        &state,
        "github",
        rules(&["api.github.com"], LockLevel::Open),
    )
    .await;
    let keychain = row(&state, "github").await.unwrap().unwrap().keychain_id;
    delete_entry(&state, id_of(&state, "github").await)
        .await
        .unwrap();
    assert_eq!(
        state.secrets().get(&keychain_entry(&keychain)).unwrap(),
        None
    );
    assert!(overview(&state).await.unwrap().entries.is_empty());
    let gone = release(&state, AGENT, "github", &url("https://api.github.com/")).await;
    assert!(gone.unwrap_err().contains("no key of that name"));
    state.shutdown();
}

#[tokio::test]
async fn an_open_key_is_released_only_on_its_sites() {
    let state = state_with_agent();
    let run = start_run(&state).await;
    add_key(
        &state,
        "github",
        rules(&["api.github.com"], LockLevel::Open),
    )
    .await;

    let released = release(&state, AGENT, "github", &url("https://api.github.com/user"))
        .await
        .unwrap();
    assert_eq!(released.header, "authorization");
    assert_eq!(released.header_value, format!("Bearer {VALUE}"));
    assert!(!format!("{released:?}").contains(VALUE));
    // Any port is the same site
    assert!(release(
        &state,
        AGENT,
        "github",
        &url("https://api.github.com:8443/")
    )
    .await
    .is_ok());

    for wrong in [
        "https://api.github.com.evil.com/",
        "https://api-github.com/",
        "https://evil.com/api.github.com",
        "https://xn--pi-github-6ve.com/",
        "https://аpi.github.com/",
        "http://api.github.com/",
        "http://api.github.com:8443/",
        "https://user:pw@api.github.com/",
        "https://140.82.112.6/",
        "https://uploads.github.com/",
    ] {
        let Ok(target) = Url::parse(wrong) else {
            continue;
        };
        let refused = release(&state, AGENT, "github", &target).await;
        let message = refused.unwrap_err();
        assert!(message.contains("wasn't released"), "{wrong}: {message}");
        assert!(!message.contains(VALUE));
    }

    let record = decisions(&state);
    assert!(
        record.contains("key 'github' for agent 'writer' to api.github.com"),
        "{record}"
    );
    assert!(record.contains("- **Decision:** released"), "{record}");
    assert!(record.contains(&format!("`{}`", run.run_id)), "{record}");
    assert!(record.contains("lock: open"), "{record}");
    assert!(record.contains("Lock box rule (open)"), "{record}");
    assert!(
        record.contains("to api.github.com.evil.com") && record.contains("site not bound"),
        "a refusal is on the record too: {record}"
    );
    assert!(!record.contains(VALUE), "the record never holds the value");

    let shown = overview(&state).await.unwrap();
    assert_eq!(shown.entries[0].last_used_by.as_deref(), Some(AGENT));
    assert_eq!(
        shown.entries[0].last_used_host.as_deref(),
        Some("api.github.com")
    );
    state.shutdown();
}

#[tokio::test]
async fn a_wildcard_rule_covers_the_name_and_everything_under_it() {
    let state = state_with_agent();
    add_key(
        &state,
        "corp",
        rules(&["*.corp.example.com"], LockLevel::Open),
    )
    .await;
    for ok in [
        "https://api.corp.example.com/",
        "https://corp.example.com/",
        "https://a.b.corp.example.com:8443/",
    ] {
        assert!(
            release(&state, AGENT, "corp", &url(ok)).await.is_ok(),
            "{ok}"
        );
    }
    for wrong in [
        "http://corp.example.com/",
        "https://evilcorp.example.com/",
        "https://api.corp.example.com.evil.com/",
    ] {
        assert!(
            release(&state, AGENT, "corp", &url(wrong)).await.is_err(),
            "{wrong}"
        );
    }
    state.shutdown();
}

#[tokio::test]
async fn a_key_with_no_site_or_no_header_is_never_released() {
    let state = state_with_agent();
    add_key(&state, "nowhere", rules(&[], LockLevel::Open)).await;
    let refused = release(&state, AGENT, "nowhere", &url("https://api.github.com/")).await;
    assert!(refused.unwrap_err().contains("isn't one of them"));

    add_key(
        &state,
        "headless",
        KeyRules {
            header: None,
            ..rules(&["api.github.com"], LockLevel::Open)
        },
    )
    .await;
    let refused = release(&state, AGENT, "headless", &url("https://api.github.com/")).await;
    assert!(refused.unwrap_err().contains("no header"));
    state.shutdown();
}

#[tokio::test]
async fn an_agent_not_allowed_gets_nothing() {
    let state = state_with_agent();
    add_key(
        &state,
        "github",
        rules(&["api.github.com"], LockLevel::Open),
    )
    .await;
    for agent in ["reviewer", "browser:writer", "connector:github", "Writer"] {
        let refused = release(&state, agent, "github", &url("https://api.github.com/")).await;
        assert!(
            refused.unwrap_err().contains("isn't allowed"),
            "{agent} got the key"
        );
    }
    // Revoked: the next release is refused
    let mut revoked = rules(&["api.github.com"], LockLevel::Open);
    revoked.agents.clear();
    change_rules(&state, "github", revoked).await.unwrap();
    assert!(
        release(&state, AGENT, "github", &url("https://api.github.com/"))
            .await
            .is_err()
    );
    assert!(decisions(&state).contains("agent not allowed"));
    state.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ask_each_time_waits_for_the_card_and_a_no_releases_nothing() {
    let state = state_with_agent();
    let run = start_run(&state).await;
    add_key(&state, "github", rules(&["api.github.com"], LockLevel::Ask)).await;
    let asking = || {
        let state = state.clone();
        tokio::spawn(async move {
            release(
                &state,
                AGENT,
                "github",
                &url("https://api.github.com/repos"),
            )
            .await
        })
    };

    // Approved
    let waiting = asking();
    let card = pending_key_approval(&state, &run.run_id).await;
    assert_eq!(card.tool, KEY_TOOL);
    assert_eq!(card.args["key"], "github");
    assert_eq!(card.args["agent"], AGENT);
    assert_eq!(card.args["host"], "api.github.com");
    assert!(
        !card.args.to_string().contains(VALUE),
        "the card never has the value"
    );
    assert!(!waiting.is_finished(), "it waits for the person");
    crate::services::chat::approve_action(
        &state,
        None,
        card.id.clone(),
        ApprovalDecision::Approved,
    )
    .await
    .unwrap();
    let released = waiting.await.unwrap().unwrap();
    assert_eq!(released.header_value, format!("Bearer {VALUE}"));
    let id = card.id.clone();
    let closed = state
        .db()
        .call(move |conn| db::get_approval(conn, &id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(closed.status, ApprovalStatus::Approved);

    // Asked again for the next use, and declined
    let waiting = asking();
    let card = pending_key_approval(&state, &run.run_id).await;
    crate::services::chat::approve_action(
        &state,
        None,
        card.id.clone(),
        ApprovalDecision::Rejected,
    )
    .await
    .unwrap();
    let refused = waiting.await.unwrap().unwrap_err();
    assert!(refused.contains("didn't allow"), "{refused}");
    assert!(!refused.contains(VALUE));

    // Declined in this run: refused without another card
    let refused = asking().await.unwrap().unwrap_err();
    assert!(refused.contains("earlier in this task"), "{refused}");
    let id = run.run_id.clone();
    let open = state
        .db()
        .call(move |conn| db::pending_approvals_for_run(conn, &id))
        .await
        .unwrap();
    assert!(open.is_empty(), "no new card");

    let record = decisions(&state);
    assert!(record.contains("declined on its card"), "{record}");
    assert!(record.contains("approved on its card"), "{record}");
    assert!(record.contains("lock: ask each time"), "{record}");
    assert!(
        !record.contains("- **Item:** approval"),
        "one entry per release, not a second one for its card: {record}"
    );
    assert!(!record.contains(VALUE));
    state.shutdown();
}

#[tokio::test]
async fn ask_each_time_without_a_run_releases_nothing() {
    let state = state_with_agent();
    add_key(&state, "github", rules(&["api.github.com"], LockLevel::Ask)).await;
    let refused = release(&state, AGENT, "github", &url("https://api.github.com/")).await;
    assert!(refused.unwrap_err().contains("no run to ask in"));
    state.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_card_nobody_answers_releases_nothing() {
    let state = state_with_agent();
    let run = start_run(&state).await;
    let summary = {
        let id = run.run_id.clone();
        state
            .db()
            .call(move |conn| db::get_run(conn, &id))
            .await
            .unwrap()
            .unwrap()
    };
    let answer = approvals::ask(
        &state,
        &summary,
        approvals::CALL_PREFIX,
        KEY_TOOL,
        serde_json::json!({ "key": "github" }),
        Duration::from_millis(50),
    )
    .await;
    assert_eq!(answer, approvals::Answer::Declined(None));
    let id = run.run_id.clone();
    let open = state
        .db()
        .call(move |conn| db::pending_approvals_for_run(conn, &id))
        .await
        .unwrap();
    assert!(open.is_empty(), "the card closed as expired");
    state.shutdown();
}

#[tokio::test]
async fn locked_waits_for_the_os_unlock_and_locks_again_after_its_time() {
    let state = state_with_agent();
    start_run(&state).await;
    let unlock = FakeUnlock::new(Some("Windows Hello"), UnlockOutcome::Verified);
    state.lock_box().set_unlocker(unlock.clone());
    add_key(
        &state,
        "bank",
        rules(&["api.github.com"], LockLevel::Locked),
    )
    .await;
    let to = url("https://api.github.com/");

    assert!(release(&state, AGENT, "bank", &to).await.is_ok());
    assert_eq!(unlock.asked(), 1, "the OS prompt asked");
    let message = unlock.messages.lock().unwrap()[0].clone();
    assert!(
        message.contains("'bank'") && message.contains("api.github.com"),
        "{message}"
    );
    assert!(message.contains("Writer"), "{message}");
    assert!(!message.contains(VALUE));
    // Unlocked for its time: no prompt
    assert!(release(&state, AGENT, "bank", &to).await.is_ok());
    assert_eq!(unlock.asked(), 1);
    assert!(overview(&state).await.unwrap().entries[0]
        .unlocked_until
        .is_some());

    // Past its 15 minutes it is locked again
    state.lock_box().advance(15 * 60_000 + 1);
    assert!(overview(&state).await.unwrap().entries[0]
        .unlocked_until
        .is_none());
    *unlock.outcome.lock().unwrap() = UnlockOutcome::Declined;
    let refused = release(&state, AGENT, "bank", &to).await;
    assert!(refused.unwrap_err().contains("didn't unlock"));
    assert_eq!(unlock.asked(), 2);

    let record = decisions(&state);
    assert!(
        record.contains("lock: locked; unlocked for 15 minutes"),
        "{record}"
    );
    assert!(record.contains("with Windows Hello"), "{record}");
    assert!(record.contains("Windows Hello not unlocked"), "{record}");
    assert!(!record.contains(VALUE));
    state.shutdown();
}

#[tokio::test]
async fn changing_a_key_s_rules_locks_it_again() {
    let state = state_with_agent();
    let unlock = FakeUnlock::new(Some("Windows Hello"), UnlockOutcome::Verified);
    state.lock_box().set_unlocker(unlock.clone());
    add_key(
        &state,
        "bank",
        rules(&["api.github.com"], LockLevel::Locked),
    )
    .await;
    unlock_now(&state, "bank".into()).await.unwrap();
    assert!(overview(&state).await.unwrap().entries[0]
        .unlocked_until
        .is_some());
    change_rules(
        &state,
        "bank",
        rules(&["api.github.com"], LockLevel::Locked),
    )
    .await
    .unwrap();
    assert!(overview(&state).await.unwrap().entries[0]
        .unlocked_until
        .is_none());
    // And Lock now does too
    unlock_now(&state, "bank".into()).await.unwrap();
    lock_now(&state, "bank".into()).await.unwrap();
    assert!(overview(&state).await.unwrap().entries[0]
        .unlocked_until
        .is_none());
    state.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn locked_without_an_os_unlock_asks_each_time_and_says_so() {
    let state = state_with_agent();
    let run = start_run(&state).await;
    let unlock = FakeUnlock::new(None, UnlockOutcome::Unavailable);
    state.lock_box().set_unlocker(unlock.clone());
    add_key(
        &state,
        "bank",
        rules(&["api.github.com"], LockLevel::Locked),
    )
    .await;
    assert_eq!(overview(&state).await.unwrap().system_unlock, None);
    assert!(unlock_now(&state, "bank".into())
        .await
        .unwrap_err()
        .contains("asks each time instead"));

    let asking = tokio::spawn({
        let state = state.clone();
        async move { release(&state, AGENT, "bank", &url("https://api.github.com/")).await }
    });
    let card = pending_key_approval(&state, &run.run_id).await;
    assert_eq!(card.args["noSystemUnlock"], true);
    assert_eq!(unlock.asked(), 0, "no weaker unlock was invented");
    crate::services::chat::approve_action(&state, None, card.id, ApprovalDecision::Approved)
        .await
        .unwrap();
    assert!(asking.await.unwrap().is_ok());
    assert!(decisions(&state).contains("no system unlock on this computer"));
    state.shutdown();
}

#[tokio::test]
async fn a_key_s_approval_is_never_given_from_a_phone() {
    let reason = crate::services::own_devices::desktop_only::reason(
        KEY_TOOL,
        &serde_json::json!({ "key": "github" }),
    );
    assert!(reason.is_some());
}

#[tokio::test]
async fn the_prompt_names_usable_keys_and_never_a_value() {
    let state = state_with_agent();
    add_key(&state, "github", rules(&["api.github.com"], LockLevel::Ask)).await;
    add_key(&state, "nowhere", rules(&[], LockLevel::Ask)).await;
    let text = prompt(&state, AGENT).await;
    assert!(text.contains("`github`: api.github.com"), "{text}");
    assert!(
        !text.contains("nowhere"),
        "a key bound nowhere isn't offered"
    );
    assert!(!text.contains(VALUE));
    assert_eq!(prompt(&state, "reviewer").await, "");
    state.shutdown();
}

#[tokio::test]
async fn a_declined_os_unlock_isnt_raised_again_in_the_run() {
    let state = state_with_agent();
    let run = start_run(&state).await;
    let unlock = FakeUnlock::new(Some("Windows Hello"), UnlockOutcome::Declined);
    state.lock_box().set_unlocker(unlock.clone());
    add_key(
        &state,
        "bank",
        rules(&["api.github.com"], LockLevel::Locked),
    )
    .await;
    let to = url("https://api.github.com/");

    let first = release(&state, AGENT, "bank", &to).await.unwrap_err();
    assert!(first.contains("didn't unlock"), "{first}");
    for _ in 0..3 {
        let again = release(&state, AGENT, "bank", &to).await.unwrap_err();
        assert!(again.contains("earlier in this task"), "{again}");
    }
    assert_eq!(unlock.asked(), 1, "the prompt was raised once");

    // A new run may ask again
    state
        .bus()
        .turn_done(&run, crate::model::RunStatus::Completed, None)
        .await
        .unwrap();
    start_run(&state).await;
    *unlock.outcome.lock().unwrap() = UnlockOutcome::Verified;
    assert!(release(&state, AGENT, "bank", &to).await.is_ok());
    assert_eq!(unlock.asked(), 2);
    state.shutdown();
}

#[tokio::test]
async fn a_repeated_refusal_is_recorded_once_and_counted_at_run_end() {
    let state = state_with_agent();
    let run = start_run(&state).await;
    add_key(
        &state,
        "github",
        rules(&["api.github.com"], LockLevel::Open),
    )
    .await;
    let evil = url("https://evil.example.com/");
    for _ in 0..5 {
        assert!(release(&state, AGENT, "github", &evil).await.is_err());
    }
    // Another refusal is its own entry
    assert!(release(
        &state,
        "reviewer",
        "github",
        &url("https://api.github.com/")
    )
    .await
    .is_err());
    let subject = "key 'github' for agent 'writer' to evil.example.com";
    assert_eq!(decisions(&state).matches(subject).count(), 1);
    assert_eq!(decisions(&state).matches("agent 'reviewer'").count(), 1);

    state
        .bus()
        .turn_done(&run, crate::model::RunStatus::Completed, None)
        .await
        .unwrap();
    let record = decisions(&state);
    assert_eq!(record.matches(subject).count(), 2, "{record}");
    assert!(
        record.contains("site not bound; the same refusal 4 more times in this run"),
        "{record}"
    );
    assert!(
        !record.contains("1 more time"),
        "no summary for a single refusal"
    );
    state.shutdown();
}

#[tokio::test]
async fn a_key_that_asks_first_is_never_unlocked_for_an_ask_from_a_phone() {
    let state = state_with_agent();
    let run = start_run(&state).await;
    let id = run.run_id.clone();
    state
        .db()
        .call(move |conn| {
            conn.execute(
                "UPDATE runs SET source_type = 'user', source_id = 'device.1' WHERE id = ?1",
                [&id],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    add_key(&state, "github", rules(&["api.github.com"], LockLevel::Ask)).await;
    let refused = release(&state, AGENT, "github", &url("https://api.github.com/"))
        .await
        .unwrap_err();
    assert!(refused.contains("phone"), "{refused}");

    // A key left open still works on its site
    add_key(&state, "open", rules(&["api.github.com"], LockLevel::Open)).await;
    assert!(
        release(&state, AGENT, "open", &url("https://api.github.com/"))
            .await
            .is_ok()
    );
}

/// An entry row as migration 020 leaves one
fn migrated_row(
    id: &str,
    name: Option<&str>,
    sealed_as: SealedKind,
    rules: KeyRules,
) -> store::EntryRow {
    store::EntryRow {
        id: id.into(),
        keychain_id: id.into(),
        name: name.map(str::to_string),
        sealed_as,
        title: None,
        username: None,
        url: None,
        notes: None,
        rules,
        created_at: 1,
        updated_at: 1,
        last_used_at: None,
        last_used_by: None,
        last_used_host: None,
    }
}

#[tokio::test]
async fn a_migrated_key_and_password_still_open_with_the_box_key() {
    let state = state_with_agent();
    open_the_box(&state).await;
    let box_key = state.lock_box().box_key().unwrap();
    // Migration 020 keeps every keychain entry and every seal: a key's id is
    // its old name, a password keeps its `login.<hex>` id
    let login_id = "login.0123456789abcdef0123456789abcdef";
    let key = vault::seal(&box_key, "github", SealedKind::Key, VALUE).unwrap();
    let password = vault::seal(&box_key, login_id, SealedKind::Password, "pw-migrated").unwrap();
    let username = vault::seal(&box_key, login_id, SealedKind::Username, "ada").unwrap();
    state
        .secrets()
        .set(&keychain_entry("github"), &key)
        .unwrap();
    state
        .secrets()
        .set(&keychain_entry(login_id), &password)
        .unwrap();
    let key_row = migrated_row(
        "github",
        Some("github"),
        SealedKind::Key,
        rules(&["api.github.com"], LockLevel::Open),
    );
    let login_row = store::EntryRow {
        username: Some(username),
        title: Some("GitHub".into()),
        url: Some("https://github.com".into()),
        ..migrated_row(
            login_id,
            None,
            SealedKind::Password,
            KeyRules {
                kind: EntryKind::Login,
                hosts: vec!["github.com".into()],
                agents: Vec::new(),
                lock: LockLevel::Ask,
                unlock_minutes: 15,
                header: None,
                auth: KeyAuth::Header,
            },
        )
    };
    state
        .db()
        .call(move |conn| {
            store::insert(conn, &key_row)?;
            store::insert(conn, &login_row)
        })
        .await
        .unwrap();

    let released = release(&state, AGENT, "github", &url("https://api.github.com/"))
        .await
        .unwrap();
    assert_eq!(released.header, "authorization");
    assert_eq!(released.header_value, format!("Bearer {VALUE}"));
    assert_eq!(released.secrets, [VALUE]);
    // The password fills a login on its own site, as before
    sign_in::allow(&state, AGENT.into(), "github.com".into())
        .await
        .unwrap();
    let page = url("https://github.com/login");
    let login = sign_in::login(&state, AGENT, "github.com", &page, SignInUse::Form)
        .await
        .unwrap();
    assert_eq!(
        sign_in::plain(&login),
        ("ada".to_string(), "pw-migrated".to_string())
    );
    let shown: Vec<_> = entries::list(&state)
        .await
        .unwrap()
        .into_iter()
        .filter(|entry| entry.kind == EntryKind::Login)
        .collect();
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].rules.hosts, ["github.com"]);
    assert_eq!(shown[0].username.as_deref(), Some("ada"));
    let sealed = state
        .secrets()
        .get(&keychain_entry(login_id))
        .unwrap()
        .unwrap();
    let opened = crypto::open(&box_key, login_id, SealedKind::Password, &sealed).unwrap();
    assert_eq!(opened.as_str(), "pw-migrated");
    state.shutdown();
}

fn plain_login(url: Option<&str>) -> NewEntry {
    NewEntry {
        kind: EntryKind::Login,
        name: None,
        title: Some("Bank".into()),
        username: Some("ada".into()),
        value: "pw-bank".into(),
        url: url.map(str::to_string),
        notes: None,
        rules: KeyRules::plain(EntryKind::Login),
    }
}

#[tokio::test]
async fn an_entry_name_never_clashes_with_another_entry_s_keychain_entry() {
    let state = state_with_agent();
    open_the_box(&state).await;
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("passwords.csv");
    std::fs::write(
        &csv,
        "url,username,password\nhttps://github.com/,ada,pw-login-1\n",
    )
    .unwrap();
    entries::import(&state, csv.display().to_string(), false)
        .await
        .unwrap();
    let login = entries::list(&state).await.unwrap().remove(0);
    assert!(login.id.starts_with("login."), "{}", login.id);
    // A key named exactly like that login's ID: a name is a handle only
    add_entry(
        &state,
        new_key(
            &login.id,
            VALUE,
            rules(&["api.github.com"], LockLevel::Open),
        ),
    )
    .await
    .unwrap();
    let released = release(&state, AGENT, &login.id, &url("https://api.github.com/"))
        .await
        .unwrap();
    assert_eq!(released.secrets, [VALUE]);
    // The login's own value is as it was
    let revealed = entries::reveal_entry(&state, login.id.clone(), None)
        .await
        .unwrap();
    assert_eq!(revealed.value, "pw-login-1");
    state.shutdown();
}

#[tokio::test]
async fn renaming_an_entry_keeps_its_value() {
    let state = state_with_agent();
    add_key(
        &state,
        "github",
        rules(&["api.github.com"], LockLevel::Open),
    )
    .await;
    add_key(&state, "other", rules(&["api.github.com"], LockLevel::Open)).await;
    let id = id_of(&state, "github").await;
    let sealed = keychain_of(&state, "github").await.unwrap();

    let renamed = change(&id, "gh", rules(&["api.github.com"], LockLevel::Open));
    update_entry(&state, renamed).await.unwrap();
    assert_eq!(id_of(&state, "gh").await, id);
    assert_eq!(keychain_of(&state, "gh").await, Some(sealed));
    let released = release(&state, AGENT, "gh", &url("https://api.github.com/"))
        .await
        .unwrap();
    assert_eq!(released.secrets, [VALUE]);
    let old = release(&state, AGENT, "github", &url("https://api.github.com/")).await;
    assert!(old.unwrap_err().contains("no key of that name"));

    // A name another entry has is refused, and nothing changes
    let clash = change(&id, "other", rules(&["api.github.com"], LockLevel::Open));
    let refused = update_entry(&state, clash).await.unwrap_err();
    assert!(refused.contains("already an entry named"), "{refused}");
    assert_eq!(id_of(&state, "gh").await, id);
    state.shutdown();
}

#[tokio::test]
async fn a_login_with_no_site_is_never_filled() {
    let state = state_with_agent();
    open_the_box(&state).await;
    add_entry(&state, plain_login(None)).await.unwrap();
    let kept = entries::list(&state).await.unwrap();
    assert!(kept[0].rules.hosts.is_empty() && kept[0].url.is_none());
    sign_in::allow(&state, AGENT.into(), "bank.example".into())
        .await
        .unwrap();
    let page = url("https://bank.example/login");
    let refused = sign_in::login(&state, AGENT, "bank.example", &page, SignInUse::Form)
        .await
        .unwrap_err();
    assert!(refused.contains("no password for it is saved"), "{refused}");
    assert!(!refused.contains("pw-bank"));

    // The same login with an address is bound to that site, and fills only there
    add_entry(&state, plain_login(Some("bank.example/login")))
        .await
        .unwrap();
    let login = sign_in::login(&state, AGENT, "bank.example", &page, SignInUse::Form)
        .await
        .unwrap();
    assert_eq!(
        sign_in::plain(&login),
        ("ada".to_string(), "pw-bank".to_string())
    );
    let elsewhere = url("https://evil.example/login");
    assert!(
        sign_in::login(&state, AGENT, "bank.example", &elsewhere, SignInUse::Form)
            .await
            .is_err()
    );
    state.shutdown();
}

#[tokio::test]
async fn only_the_person_can_reveal_a_value_and_only_with_the_box_unlocked() {
    let state = state_with_agent();
    add_key(
        &state,
        "github",
        rules(&["api.github.com"], LockLevel::Open),
    )
    .await;
    let id = id_of(&state, "github").await;

    let by_agent = entries::reveal_entry(&state, id.clone(), Some(AGENT))
        .await
        .unwrap_err();
    assert!(by_agent.contains("Only the person"), "{by_agent}");
    assert!(!by_agent.contains(VALUE));
    assert!(decisions(&state).contains("asked to see an entry's value"));

    let revealed = entries::reveal_entry(&state, id.clone(), None)
        .await
        .unwrap();
    assert_eq!(revealed.value, VALUE);
    assert!(!format!("{revealed:?}").contains(VALUE));
    let record = decisions(&state);
    assert!(record.contains("- **Decision:** revealed"), "{record}");
    assert!(!record.contains(VALUE), "the record never holds the value");

    vault::lock(&state);
    let locked = entries::reveal_entry(&state, id, None).await.unwrap_err();
    assert_eq!(locked, vault::LOCKED);
    state.shutdown();
}

#[tokio::test]
async fn an_ssh_key_and_a_note_keep_their_text_and_are_never_released() {
    let state = state_with_agent();
    open_the_box(&state).await;
    let private_key =
        "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXk\n-----END OPENSSH PRIVATE KEY-----";
    let ssh = NewEntry {
        kind: EntryKind::SshKey,
        name: Some("deploy".into()),
        title: None,
        username: None,
        value: private_key.into(),
        url: None,
        notes: Some("for the prod box".into()),
        rules: KeyRules::plain(EntryKind::SshKey),
    };
    let ssh_id = add_entry(&state, ssh).await.unwrap();
    let note = NewEntry {
        kind: EntryKind::Note,
        name: None,
        title: Some("Wifi".into()),
        username: None,
        value: "office\nhunter2-note".into(),
        url: None,
        notes: None,
        rules: KeyRules::plain(EntryKind::Note),
    };
    let note_id = add_entry(&state, note).await.unwrap();

    let shown = serde_json::to_string(&overview(&state).await.unwrap()).unwrap();
    assert!(shown.contains("\"hasNotes\":true"), "{shown}");
    for secret in ["BEGIN OPENSSH", "hunter2-note", "for the prod box"] {
        assert!(!shown.contains(secret), "the page got {secret}");
    }
    let revealed = entries::reveal_entry(&state, ssh_id, None).await.unwrap();
    assert_eq!(revealed.value, format!("{private_key}\n"));
    assert_eq!(revealed.notes.as_deref(), Some("for the prod box"));
    let revealed = entries::reveal_entry(&state, note_id, None).await.unwrap();
    assert_eq!(revealed.value, "office\nhunter2-note");

    let refused = release(&state, AGENT, "deploy", &url("https://api.github.com/")).await;
    assert!(refused.unwrap_err().contains("no key of that name"));

    // What each kind needs
    let mut untitled = plain_login(None);
    untitled.kind = EntryKind::Note;
    untitled.title = None;
    assert!(add_entry(&state, untitled).await.is_err());
    let mut nameless = plain_login(None);
    nameless.username = None;
    assert!(add_entry(&state, nameless).await.is_err());
    state.shutdown();
}

/// Two rows that share a keychain entry, as migration 020 leaves a key named
/// like a login's ID: the key's ID is `key.<name>`, the login's its own
async fn clash_rows(state: &AppState) -> (String, String) {
    let hex = "login.0123456789abcdef0123456789abcdef";
    let key_id = format!("key.{hex}");
    let box_key = state.lock_box().box_key().unwrap();
    let password = vault::seal(&box_key, hex, SealedKind::Password, "pw-shared").unwrap();
    state
        .secrets()
        .set(&keychain_entry(hex), &password)
        .unwrap();
    let key_row = store::EntryRow {
        keychain_id: hex.into(),
        ..migrated_row(
            &key_id,
            Some(hex),
            SealedKind::Key,
            rules(&["api.github.com"], LockLevel::Open),
        )
    };
    let login_row = migrated_row(
        hex,
        None,
        SealedKind::Password,
        KeyRules::plain(EntryKind::Login),
    );
    state
        .db()
        .call(move |conn| {
            store::insert(conn, &key_row)?;
            store::insert(conn, &login_row)
        })
        .await
        .unwrap();
    (key_id, hex.to_string())
}

#[tokio::test]
async fn an_entry_sharing_a_keychain_entry_never_wipes_or_overwrites_the_other() {
    let state = state_with_agent();
    open_the_box(&state).await;
    let (key_id, login_id) = clash_rows(&state).await;

    // A value can't be written to a slot two entries use
    let mut change = change(
        &key_id,
        "login.0123456789abcdef0123456789abcdef",
        rules(&["api.github.com"], LockLevel::Open),
    );
    change.value = Some("new-key-value".into());
    let refused = update_entry(&state, change).await.unwrap_err();
    assert!(refused.contains("shares"), "{refused}");
    let revealed = entries::reveal_entry(&state, login_id.clone(), None)
        .await
        .unwrap();
    assert_eq!(revealed.value, "pw-shared");

    // Deleting one leaves the value the other uses
    delete_entry(&state, key_id).await.unwrap();
    let revealed = entries::reveal_entry(&state, login_id.clone(), None)
        .await
        .unwrap();
    assert_eq!(revealed.value, "pw-shared");

    // Alone in the slot, the login's value can change, and delete wipes it
    let mut change = change_for_login(&login_id);
    change.value = Some("pw-new".into());
    update_entry(&state, change).await.unwrap();
    let revealed = entries::reveal_entry(&state, login_id.clone(), None)
        .await
        .unwrap();
    assert_eq!(revealed.value, "pw-new");
    delete_entry(&state, login_id.clone()).await.unwrap();
    assert_eq!(
        state.secrets().get(&keychain_entry(&login_id)).unwrap(),
        None
    );
    state.shutdown();
}

fn change_for_login(id: &str) -> EntryChange {
    EntryChange {
        id: id.into(),
        name: None,
        title: None,
        username: None,
        value: None,
        url: None,
        notes: None,
        rules: KeyRules::plain(EntryKind::Login),
    }
}

#[tokio::test]
async fn a_login_row_with_a_name_is_never_released_to_an_agent() {
    let state = state_with_agent();
    open_the_box(&state).await;
    let box_key = state.lock_box().box_key().unwrap();
    let sealed = vault::seal(&box_key, "login.named", SealedKind::Password, VALUE).unwrap();
    state
        .secrets()
        .set(&keychain_entry("login.named"), &sealed)
        .unwrap();
    let named_login = migrated_row(
        "login.named",
        Some("bankname"),
        SealedKind::Password,
        KeyRules {
            kind: EntryKind::Login,
            ..rules(&["api.github.com"], LockLevel::Open)
        },
    );
    state
        .db()
        .call(move |conn| store::insert(conn, &named_login))
        .await
        .unwrap();
    for asked in ["bankname", "login.named"] {
        let refused = release(&state, AGENT, asked, &url("https://api.github.com/")).await;
        let message = refused.unwrap_err();
        assert!(message.contains("no key of that name"), "{message}");
        assert!(!message.contains(VALUE));
    }
    state.shutdown();
}

#[tokio::test]
async fn a_blank_secret_keeps_it_and_notes_change_only_when_sent() {
    let state = state_with_agent();
    open_the_box(&state).await;
    let mut new = plain_login(Some("bank.example"));
    new.notes = Some("first notes".into());
    let id = add_entry(&state, new).await.unwrap();
    sign_in::allow(&state, AGENT.into(), "bank.example".into())
        .await
        .unwrap();

    // Blank username and password: both kept. Notes left out: kept.
    let mut blank = change_for_login(&id);
    blank.title = Some("Bank".into());
    blank.url = Some("bank.example".into());
    blank.username = Some("  ".into());
    blank.value = Some("  ".into());
    update_entry(&state, blank).await.unwrap();
    let page = url("https://bank.example/login");
    let login = sign_in::login(&state, AGENT, "bank.example", &page, SignInUse::Form)
        .await
        .unwrap();
    assert_eq!(
        sign_in::plain(&login),
        ("ada".to_string(), "pw-bank".to_string())
    );
    let revealed = entries::reveal_entry(&state, id.clone(), None)
        .await
        .unwrap();
    assert_eq!(revealed.notes.as_deref(), Some("first notes"));

    // New notes replace them; a blank string removes them
    let mut notes = change_for_login(&id);
    notes.url = Some("bank.example".into());
    notes.notes = Some("second".into());
    update_entry(&state, notes.clone()).await.unwrap();
    let revealed = entries::reveal_entry(&state, id.clone(), None)
        .await
        .unwrap();
    assert_eq!(revealed.notes.as_deref(), Some("second"));
    notes.notes = Some(String::new());
    update_entry(&state, notes).await.unwrap();
    let revealed = entries::reveal_entry(&state, id, None).await.unwrap();
    assert_eq!(revealed.notes, None);
    state.shutdown();
}

#[tokio::test]
async fn an_update_never_changes_an_entry_s_kind_and_needs_the_box_to_widen_its_reach() {
    let state = state_with_agent();
    add_key(
        &state,
        "github",
        rules(&["api.github.com"], LockLevel::Open),
    )
    .await;
    // Asking for another kind in the rules changes nothing
    let mut other_kind = rules(&["api.github.com"], LockLevel::Open);
    other_kind.kind = EntryKind::Login;
    change_rules(&state, "github", other_kind).await.unwrap();
    let kind = overview(&state).await.unwrap().entries[0].kind;
    assert_eq!(kind, EntryKind::Token);

    // With the box locked: a rename is fine, a wider reach is refused
    vault::lock(&state);
    let id = id_of(&state, "github").await;
    let same = rules(&["api.github.com"], LockLevel::Open);
    update_entry(&state, change(&id, "gh", same)).await.unwrap();
    for wider in [
        rules(&["api.github.com", "uploads.github.com"], LockLevel::Open),
        rules(&["api.github.com"], LockLevel::Ask),
        KeyRules {
            agents: vec![AGENT.into(), "reviewer".into()],
            ..rules(&["api.github.com"], LockLevel::Open)
        },
    ] {
        let refused = update_entry(&state, change(&id, "gh", wider)).await;
        assert_eq!(refused.unwrap_err(), vault::LOCKED);
    }
    state.shutdown();
}

#[tokio::test]
async fn a_registry_entry_must_allow_nandi_registries_at_its_site_without_asking() {
    use crate::services::domain::lock_box::REGISTRIES_AGENT;
    let state = state_with_agent();
    let for_registries = |lock| KeyRules {
        agents: vec![REGISTRIES_AGENT.to_string()],
        ..rules(&["artifactory.example.com"], lock)
    };
    // `nandi:registries` isn't an agent, and is still a known value
    add_key(&state, "artifactory", for_registries(LockLevel::Open)).await;
    add_key(&state, "asks", for_registries(LockLevel::Ask)).await;
    add_key(
        &state,
        "agent-only",
        rules(&["artifactory.example.com"], LockLevel::Open),
    )
    .await;
    let url = Url::parse("https://artifactory.example.com/api/npm/npm").unwrap();

    check_registry_entry(&state, "artifactory", &url)
        .await
        .unwrap();
    let elsewhere = Url::parse("https://npm.example.org/").unwrap();
    let refused = check_registry_entry(&state, "artifactory", &elsewhere)
        .await
        .unwrap_err();
    assert!(refused.contains("npm.example.org"), "{refused}");
    let refused = check_registry_entry(&state, "agent-only", &url)
        .await
        .unwrap_err();
    assert!(refused.contains("Package registries"), "{refused}");
    let refused = check_registry_entry(&state, "asks", &url)
        .await
        .unwrap_err();
    assert!(refused.contains("asks each time"), "{refused}");
    assert!(check_registry_entry(&state, "missing", &url).await.is_err());

    // The release the proxy makes: the same rules
    let released = release(&state, REGISTRIES_AGENT, "artifactory", &url)
        .await
        .unwrap();
    assert_eq!(released.secrets, [VALUE.to_string()]);
    assert!(release(&state, REGISTRIES_AGENT, "agent-only", &url)
        .await
        .is_err());
    assert!(release(&state, REGISTRIES_AGENT, "artifactory", &elsewhere)
        .await
        .is_err());
    // For a registry: recorded with the agent it fetched for; an entry that
    // asks each time is refused at once, never waits on a card
    release_for_registry(&state, AGENT, "artifactory", &url)
        .await
        .unwrap();
    let record = decisions(&state);
    assert!(
        record.contains(&format!("package registry for '{AGENT}'")),
        "{record}"
    );
    let asked = tokio::time::timeout(
        Duration::from_secs(5),
        release_for_registry(&state, AGENT, "asks", &url),
    )
    .await
    .expect("refused at once");
    assert!(asked.unwrap_err().contains("asks each time"));
    // An Artifactory user and token: a login set up for HTTP basic
    let mut login = basic_login(
        "artifactory-basic",
        "artifactory.example.com",
        LockLevel::Open,
    );
    login.rules.agents = vec![REGISTRIES_AGENT.to_string()];
    add_entry(&state, login).await.unwrap();
    check_registry_entry(&state, "artifactory-basic", &url)
        .await
        .unwrap();
    let released = release(&state, REGISTRIES_AGENT, "artifactory-basic", &url)
        .await
        .unwrap();
    assert_eq!(released.header_value, format!("Basic {}", basic_base64()));
    assert!(released.secrets.contains(&BASIC_PASSWORD.to_string()));
    state.shutdown();
}

// --- HTTP basic (a named Login an agent uses by name) ------------------------

#[tokio::test]
async fn basic_auth_goes_only_to_the_bound_host() {
    let state = state_with_agent();
    add_basic_login(&state, "internal", "api.github.com", LockLevel::Open).await;
    let released = release(
        &state,
        AGENT,
        "internal",
        &url("https://api.github.com/user"),
    )
    .await
    .unwrap();
    assert_eq!(released.header, "authorization");
    assert_eq!(released.header_value, format!("Basic {}", basic_base64()));
    // The password, its base64 and `user:pass`: each one is hidden in a reply
    // (and the encodings a site may echo them in, so they come with variants)
    for secret in [
        BASIC_PASSWORD.to_string(),
        basic_base64(),
        format!("{BASIC_USER}:{BASIC_PASSWORD}"),
    ] {
        assert!(released.secrets.contains(&secret), "{secret} not hidden");
    }
    // The entry shows its name and site, never its password
    let shown = overview(&state).await.unwrap().entries.remove(0);
    assert_eq!(shown.name.as_deref(), Some("internal"));
    assert_eq!(shown.rules.hosts, ["api.github.com"]);
    assert!(!format!("{shown:?}").contains(BASIC_PASSWORD));
    state.shutdown();
}

#[tokio::test]
async fn basic_auth_is_refused_for_another_host() {
    let state = state_with_agent();
    add_basic_login(&state, "internal", "api.github.com", LockLevel::Open).await;
    for elsewhere in [
        "https://evil.example/",
        "https://api.github.com.evil.example/",
        "https://x.api.github.com/",
        "http://api.github.com/",
        "http://api.github.com:8443/",
        "https://user:pw@api.github.com/",
        "https://140.82.112.6/",
    ] {
        let refused = release(&state, AGENT, "internal", &url(elsewhere))
            .await
            .unwrap_err();
        assert!(!refused.contains(BASIC_PASSWORD), "{elsewhere}: {refused}");
        assert!(!refused.contains(&basic_base64()), "{elsewhere}: {refused}");
    }
    // Another agent is refused even on the bound host
    let other = release(
        &state,
        "reviewer",
        "internal",
        &url("https://api.github.com/"),
    )
    .await
    .unwrap_err();
    assert!(other.contains("isn't allowed"), "{other}");
    state.shutdown();
}

#[tokio::test]
async fn basic_needs_a_login_with_a_username() {
    let state = state_with_agent();
    open_the_box(&state).await;
    let add = |change: fn(&mut NewEntry)| {
        let mut new = basic_login("internal", "api.github.com", LockLevel::Open);
        change(&mut new);
        add_entry(&state, new)
    };
    let refused = add(|n| n.username = None).await.unwrap_err();
    assert_eq!(refused, "Type the username");
    let refused = add(|n| n.username = Some("  ".into())).await.unwrap_err();
    assert_eq!(refused, "Type the username");
    let refused = add(|n| n.username = Some("a:b".into())).await.unwrap_err();
    assert!(refused.contains("colon"), "{refused}");
    let refused = add(|n| n.url = None).await.unwrap_err();
    assert!(refused.contains("site"), "{refused}");
    let refused = add(|n| n.name = None).await.unwrap_err();
    assert!(refused.contains("name"), "{refused}");
    // Only a login: a key goes in its header
    let mut key = rules(&["api.github.com"], LockLevel::Open);
    key.auth = KeyAuth::Basic;
    let refused = add_entry(&state, new_key("a-key", VALUE, key))
        .await
        .unwrap_err();
    assert!(refused.contains("only for a login"), "{refused}");
    assert!(entries::list(&state).await.unwrap().is_empty());

    // A login kept without a username (an old row) is never released as basic
    let box_key = state.lock_box().box_key().unwrap();
    let sealed = vault::seal(&box_key, "login.nouser", SealedKind::Password, VALUE).unwrap();
    state
        .secrets()
        .set(&keychain_entry("login.nouser"), &sealed)
        .unwrap();
    let no_username = migrated_row(
        "login.nouser",
        Some("nouser"),
        SealedKind::Password,
        KeyRules {
            kind: EntryKind::Login,
            header: None,
            auth: KeyAuth::Basic,
            ..rules(&["api.github.com"], LockLevel::Open)
        },
    );
    state
        .db()
        .call(move |conn| store::insert(conn, &no_username))
        .await
        .unwrap();
    let refused = release(&state, AGENT, "nouser", &url("https://api.github.com/"))
        .await
        .unwrap_err();
    assert!(
        refused.contains("needs a login with a username"),
        "{refused}"
    );
    assert!(!refused.contains(VALUE));
    state.shutdown();
}

#[tokio::test]
async fn a_plain_login_without_basic_is_still_never_released() {
    let state = state_with_agent();
    open_the_box(&state).await;
    // A name asked for on a plain login is not kept: it has no handle
    let mut plain = plain_login(Some("api.github.com"));
    plain.name = Some("bank".into());
    let id = add_entry(&state, plain).await.unwrap();
    for asked in ["bank", id.as_str()] {
        let refused = release(&state, AGENT, asked, &url("https://api.github.com/"))
            .await
            .unwrap_err();
        assert!(refused.contains("no key of that name"), "{refused}");
        assert!(!refused.contains("pw-bank"));
    }
    // Turning basic off makes a basic login unreleasable again
    add_basic_login(&state, "internal", "api.github.com", LockLevel::Open).await;
    let basic_id = id_of(&state, "internal").await;
    let mut off = change_for_login(&basic_id);
    off.name = Some("internal".into());
    update_entry(&state, off).await.unwrap();
    let refused = release(&state, AGENT, "internal", &url("https://api.github.com/"))
        .await
        .unwrap_err();
    assert!(refused.contains("no key of that name"), "{refused}");
    state.shutdown();
}

#[tokio::test]
async fn widening_a_login_to_basic_needs_the_box_unlocked() {
    let state = state_with_agent();
    open_the_box(&state).await;
    let id = add_entry(&state, plain_login(Some("api.github.com")))
        .await
        .unwrap();
    vault::lock(&state);
    let mut basic = change_for_login(&id);
    basic.name = Some("internal".into());
    basic.url = Some("https://api.github.com".into());
    basic.rules = KeyRules {
        agents: vec![AGENT.into()],
        auth: KeyAuth::Basic,
        ..KeyRules::plain(EntryKind::Login)
    };
    let refused = update_entry(&state, basic).await;
    assert_eq!(refused.unwrap_err(), vault::LOCKED);
    state.shutdown();
}

#[tokio::test]
async fn basic_needs_a_password_of_eight_characters_or_more() {
    let state = state_with_agent();
    open_the_box(&state).await;
    let mut short = basic_login("internal", "api.github.com", LockLevel::Open);
    short.value = "1234567".into();
    let refused = add_entry(&state, short).await.unwrap_err();
    assert!(refused.contains("at least 8"), "{refused}");
    assert!(entries::list(&state).await.unwrap().is_empty());

    add_basic_login(&state, "internal", "api.github.com", LockLevel::Open).await;
    let id = id_of(&state, "internal").await;
    let mut change = change_for_login(&id);
    change.name = Some("internal".into());
    change.url = Some("https://api.github.com".into());
    change.value = Some("short".into());
    change.rules = KeyRules {
        agents: vec![AGENT.into()],
        lock: LockLevel::Open,
        auth: KeyAuth::Basic,
        ..KeyRules::plain(EntryKind::Login)
    };
    let refused = update_entry(&state, change).await.unwrap_err();
    assert!(refused.contains("at least 8"), "{refused}");
    // The saved password is untouched
    let released = release(&state, AGENT, "internal", &url("https://api.github.com/"))
        .await
        .unwrap();
    assert_eq!(released.secrets[0], BASIC_PASSWORD);

    // A short password set before basic was turned on is never released
    let box_key = state.lock_box().box_key().unwrap();
    let sealed = vault::seal(&box_key, "login.short", SealedKind::Password, "short").unwrap();
    state
        .secrets()
        .set(&keychain_entry("login.short"), &sealed)
        .unwrap();
    let mut row = migrated_row(
        "login.short",
        Some("shortpw"),
        SealedKind::Password,
        KeyRules {
            kind: EntryKind::Login,
            header: None,
            auth: KeyAuth::Basic,
            ..rules(&["api.github.com"], LockLevel::Open)
        },
    );
    row.username = Some(vault::seal(&box_key, "login.short", SealedKind::Username, "ada").unwrap());
    state
        .db()
        .call(move |conn| store::insert(conn, &row))
        .await
        .unwrap();
    let refused = release(&state, AGENT, "shortpw", &url("https://api.github.com/"))
        .await
        .unwrap_err();
    assert!(refused.contains("at least 8"), "{refused}");
    assert!(!refused.contains("short\""));
    state.shutdown();
}

#[tokio::test]
async fn a_basic_login_with_no_name_goes_by_its_site() {
    let state = state_with_agent();
    open_the_box(&state).await;
    let mut empty = basic_login("x", "wiki.corp.example", LockLevel::Open);
    empty.name = None;
    add_entry(&state, empty).await.unwrap();
    let mut blank = basic_login("x", "docs.corp.example", LockLevel::Open);
    blank.name = Some("  ".into());
    add_entry(&state, blank).await.unwrap();
    let names: Vec<Option<String>> = entries::list(&state)
        .await
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .collect();
    assert!(
        names.contains(&Some("wiki.corp.example".to_string())),
        "{names:?}"
    );
    assert!(
        names.contains(&Some("docs.corp.example".to_string())),
        "{names:?}"
    );
    // A typed name still wins
    add_basic_login(&state, "internal", "api.github.com", LockLevel::Open).await;
    assert!(
        release(&state, AGENT, "internal", &url("https://api.github.com/"))
            .await
            .is_ok()
    );
    // The site is the name agents pick it by
    let released = release(
        &state,
        AGENT,
        "wiki.corp.example",
        &url("https://wiki.corp.example/"),
    )
    .await
    .unwrap();
    assert_eq!(released.secrets[0], BASIC_PASSWORD);
    state.shutdown();
}

#[tokio::test]
async fn a_basic_login_needs_a_typed_name_for_a_pattern_a_long_site_or_a_taken_name() {
    let state = state_with_agent();
    open_the_box(&state).await;
    let mut pattern = basic_login("x", "*.corp.example", LockLevel::Open);
    pattern.name = None;
    let refused = add_entry(&state, pattern).await.unwrap_err();
    assert!(refused.contains("type a name"), "{refused}");
    let long_site = format!("{}.corp.example", "a".repeat(60));
    let mut long = basic_login("x", &long_site, LockLevel::Open);
    long.name = None;
    let refused = add_entry(&state, long).await.unwrap_err();
    assert!(refused.contains("too long"), "{refused}");
    let mut first = basic_login("x", "wiki.corp.example", LockLevel::Open);
    first.name = None;
    add_entry(&state, first).await.unwrap();
    let mut second = basic_login("x", "wiki.corp.example", LockLevel::Open);
    second.name = None;
    second.username = Some("grace".into());
    let refused = add_entry(&state, second).await.unwrap_err();
    assert!(
        refused.contains("already an entry named 'wiki.corp.example'"),
        "{refused}"
    );
    assert!(refused.contains("Type a different name"), "{refused}");
    assert_eq!(entries::list(&state).await.unwrap().len(), 1);
    state.shutdown();
}

#[tokio::test]
async fn a_plain_login_is_the_one_a_browser_answers_a_sites_http_sign_in_with() {
    let state = state_with_agent();
    open_the_box(&state).await;
    let mut plain = basic_login("x", "wiki.corp.example", LockLevel::Open);
    plain.name = None;
    plain.value = "short".into();
    plain.rules.auth = KeyAuth::Header;
    // No name and no basic switch: saved as a login, short password and all
    add_entry(&state, plain).await.unwrap();
    let page = url("https://wiki.corp.example/");
    sign_in::allow(&state, AGENT.into(), "wiki.corp.example".into())
        .await
        .unwrap();
    let login = sign_in::login(
        &state,
        AGENT,
        "wiki.corp.example",
        &page,
        SignInUse::HttpBasic,
    )
    .await
    .unwrap();
    assert_eq!(sign_in::plain(&login).1, "short");
    state.shutdown();
}

#[tokio::test]
async fn switching_basic_back_to_header_needs_the_unlocked_box() {
    let state = state_with_agent();
    add_basic_login(&state, "internal", "api.github.com", LockLevel::Open).await;
    let id = id_of(&state, "internal").await;
    vault::lock(&state);
    let mut off = change_for_login(&id);
    off.name = Some("internal".into());
    let refused = update_entry(&state, off).await;
    assert_eq!(refused.unwrap_err(), vault::LOCKED);
    // Nothing changed: it is still a basic login
    let kept = entries::list(&state).await.unwrap().remove(0);
    assert_eq!(kept.rules.auth, KeyAuth::Basic);
    state.shutdown();
}

#[test]
fn a_registry_entry_form_names_the_header_or_basic_never_a_value() {
    let bearer = KeyHeader {
        name: "authorization".to_string(),
        prefix: "Bearer ".to_string(),
    };
    assert_eq!(
        entry_form(false, Some(&bearer)).as_deref(),
        Some("Authorization: Bearer")
    );
    assert_eq!(
        entry_form(true, Some(&bearer)).as_deref(),
        Some("HTTP basic")
    );
    let bare = KeyHeader {
        name: "x-api-key".to_string(),
        prefix: String::new(),
    };
    assert_eq!(entry_form(false, Some(&bare)).as_deref(), Some("X-api-key"));
    assert_eq!(entry_form(false, None), None);
}
