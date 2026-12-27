//! The box's own lock and its passwords: set-up, unlock and its time,
//! recovery, reset, release refused while locked, and CSV import.

use reqwest::Url;

use super::entries::add_entry;
use super::tests::{
    add_key, decisions, new_key, open_the_box, rules, state_with_agent, AGENT, BOX_PASSWORD, VALUE,
};
use super::*;
use crate::services::domain::lock_box_vault::SealedKind;

const NEW_PASSWORD: &str = "another long password, five words";

fn github() -> Url {
    Url::parse("https://api.github.com/user").unwrap()
}

/// A key as Nandi 0.3.3 kept it: its rules in state.db, its plain value in
/// the keychain
async fn key_from_before(state: &AppState, name: &str) {
    let now = db::now_ms();
    let row = store::EntryRow {
        id: name.to_string(),
        keychain_id: name.to_string(),
        name: Some(name.to_string()),
        sealed_as: SealedKind::Key,
        title: None,
        username: None,
        url: None,
        notes: None,
        rules: rules(&["api.github.com"], LockLevel::Open),
        created_at: now,
        updated_at: now,
        last_used_at: None,
        last_used_by: None,
        last_used_host: None,
    };
    state
        .db()
        .call(move |conn| store::insert(conn, &row))
        .await
        .unwrap();
    state.secrets().set(&keychain_entry(name), VALUE).unwrap();
}

/// Sets the box up and returns its recovery phrase
async fn set_up(state: &AppState) -> String {
    let phrase = vault::start_setup(state, BOX_PASSWORD.into())
        .await
        .unwrap();
    let words: Vec<String> = phrase
        .ask
        .iter()
        .map(|place| phrase.words[*place as usize - 1].clone())
        .collect();
    vault::finish_setup(state, words).await.unwrap();
    phrase.words.join(" ")
}

#[tokio::test]
async fn setting_up_seals_every_key_in_place_and_unlocks_the_box() {
    let state = state_with_agent();
    key_from_before(&state, "github").await;
    set_up(&state).await;

    let sealed = state
        .secrets()
        .get("nandi.lockbox.github")
        .unwrap()
        .unwrap();
    assert!(sealed.starts_with("v1."), "{sealed}");
    assert!(!sealed.contains(VALUE));
    let status = vault::status(&state).await.unwrap();
    assert!(status.set_up);
    assert!(status.unlocked_until.is_some());
    assert_eq!(status.unlock_minutes, 15);
    // The sealed value opens with the box key on release
    let released = release(&state, AGENT, "github", &github()).await.unwrap();
    assert_eq!(released.header_value, format!("Bearer {VALUE}"));
    assert!(decisions(&state).contains("- **Decision:** set up"));
    state.shutdown();
}

#[tokio::test]
async fn the_phrase_can_be_skipped_only_when_the_organization_allows_it() {
    let state = state_with_agent();
    let refused = vault::setup_without_phrase(&state, BOX_PASSWORD.into())
        .await
        .unwrap_err();
    assert!(refused.contains("recovery phrase is required"), "{refused}");
    // A blocked policy loosens nothing
    {
        let _blocked = crate::services::managed_policy::set_for_test(
            crate::services::managed_policy::LoadedPolicy::Blocked {
                reason: "tampered".into(),
                path: "managed-policy.yaml".into(),
            },
        );
        assert!(vault::setup_without_phrase(&state, BOX_PASSWORD.into())
            .await
            .is_err());
    }
    let _managed = crate::services::managed_policy::managed_defaults_for_test();
    let status = vault::setup_without_phrase(&state, BOX_PASSWORD.into())
        .await
        .unwrap();
    assert!(status.set_up);
    assert!(status.unlocked_until.is_some());
    assert!(decisions(&state).contains("recovery phrase skipped by org policy"));
    state.shutdown();
}

/// The words `finish_setup` asks for
fn asked_words(phrase: &vault::SetupPhrase) -> Vec<String> {
    phrase
        .ask
        .iter()
        .map(|place| phrase.words[*place as usize - 1].clone())
        .collect()
}

async fn assert_originals_readable(state: &AppState, names: &[&str]) {
    for name in names {
        let entry = keychain_entry(name);
        assert_eq!(state.secrets().get(&entry).unwrap().as_deref(), Some(VALUE));
        assert_eq!(
            state.secrets().get(&format!("{entry}:staging")).unwrap(),
            None
        );
    }
    assert!(!vault::status(state).await.unwrap().set_up);
}

#[tokio::test]
async fn a_failure_halfway_through_sealing_leaves_every_original_readable() {
    let state = state_with_agent();
    key_from_before(&state, "github").await;
    key_from_before(&state, "gitlab").await;
    let phrase = vault::start_setup(&state, BOX_PASSWORD.into())
        .await
        .unwrap();

    // The first staging write works, the second fails
    state.secrets().fail_sets_after(Some(1));
    let failed = vault::finish_setup(&state, asked_words(&phrase)).await;
    assert!(failed.unwrap_err().contains("injected"));
    state.secrets().fail_sets_after(None);
    assert_originals_readable(&state, &["github", "gitlab"]).await;

    // Starting again works
    set_up(&state).await;
    for name in ["github", "gitlab"] {
        let sealed = state.secrets().get(&keychain_entry(name)).unwrap().unwrap();
        assert!(sealed.starts_with("v1."), "{sealed}");
    }
    state.shutdown();
}

#[tokio::test]
async fn a_failed_header_write_leaves_every_original_readable() {
    let state = state_with_agent();
    key_from_before(&state, "github").await;
    key_from_before(&state, "gitlab").await;
    let phrase = vault::start_setup(&state, BOX_PASSWORD.into())
        .await
        .unwrap();
    // Another header got in first: this set-up's header is refused
    let other = crypto::VaultHeader::create(
        BOX_PASSWORD,
        crypto::KdfParams::current(),
        &mut rand_core::OsRng,
    )
    .unwrap();
    state
        .db()
        .call(move |conn| store::insert_header(conn, &other.header, 15, db::now_ms()))
        .await
        .unwrap();

    let failed = vault::finish_setup(&state, asked_words(&phrase)).await;
    assert!(failed.unwrap_err().contains("already set up"));
    for name in ["github", "gitlab"] {
        let entry = keychain_entry(name);
        assert_eq!(state.secrets().get(&entry).unwrap().as_deref(), Some(VALUE));
        assert_eq!(
            state.secrets().get(&format!("{entry}:staging")).unwrap(),
            None
        );
    }
    state.shutdown();
}

#[tokio::test]
async fn leftover_staging_entries_are_finished_or_cleared() {
    let state = state_with_agent();
    key_from_before(&state, "github").await;
    let entry = keychain_entry("github");
    let staging = format!("{entry}:staging");
    let read = |name: &str| state.secrets().get(name).unwrap();

    // A crash before the header: the staged value was never committed
    state.secrets().set(&staging, "v1.never-committed").unwrap();
    let phrase = vault::start_setup(&state, BOX_PASSWORD.into())
        .await
        .unwrap();
    assert_eq!(read(&staging), None);
    assert_eq!(read(&entry).as_deref(), Some(VALUE));

    // The copy after the header fails: set-up still succeeds, the plain
    // value stays and the sealed one waits in staging
    state.secrets().fail_sets_after(Some(1));
    vault::finish_setup(&state, asked_words(&phrase))
        .await
        .unwrap();
    state.secrets().fail_sets_after(None);
    assert_eq!(read(&entry).as_deref(), Some(VALUE));
    let sealed = read(&staging).unwrap();

    // The next unlock finishes the copy
    let key = vault::open_with_password(&state, BOX_PASSWORD.into())
        .await
        .unwrap();
    assert_eq!(read(&staging), None);
    assert_eq!(read(&entry).as_deref(), Some(sealed.as_str()));
    let opened = crypto::open(&key, "github", SealedKind::Key, &sealed).unwrap();
    assert_eq!(opened.as_str(), VALUE);

    // A staged value left after the entry changed never overwrites it
    let newer = crypto::seal(
        &key,
        "github",
        SealedKind::Key,
        "newer",
        &mut rand_core::OsRng,
    )
    .unwrap();
    state.secrets().set(&entry, &newer).unwrap();
    state.secrets().set(&staging, &sealed).unwrap();
    vault::open_with_password(&state, BOX_PASSWORD.into())
        .await
        .unwrap();
    assert_eq!(read(&staging), None);
    assert_eq!(read(&entry).as_deref(), Some(newer.as_str()));

    // Nor does one this box's key doesn't open (an older set-up's)
    state.secrets().set(&entry, VALUE).unwrap();
    state.secrets().set(&staging, "v1.another-box").unwrap();
    vault::open_with_password(&state, BOX_PASSWORD.into())
        .await
        .unwrap();
    assert_eq!(read(&staging), None);
    assert_eq!(read(&entry).as_deref(), Some(VALUE));
    state.shutdown();
}

#[tokio::test]
async fn setting_up_wants_a_strong_password_and_three_words_of_the_phrase() {
    let state = state_with_agent();
    let weak = vault::start_setup(&state, "short".into()).await;
    assert!(weak.unwrap_err().contains("12 characters"));

    let phrase = vault::start_setup(&state, BOX_PASSWORD.into())
        .await
        .unwrap();
    assert_eq!(phrase.words.len(), 24);
    assert_eq!(phrase.ask.len(), 3);
    assert!(format!("{phrase:?}").contains("[hidden]"));
    let wrong = vault::finish_setup(&state, vec!["a".into(), "b".into(), "c".into()]).await;
    assert!(wrong.unwrap_err().contains("don't match"));
    assert!(!vault::status(&state).await.unwrap().set_up);
    // Still waiting: the right words finish it, typed loosely
    let words = phrase
        .ask
        .iter()
        .map(|place| format!(" {} ", phrase.words[*place as usize - 1].to_uppercase()))
        .collect();
    vault::finish_setup(&state, words).await.unwrap();
    assert!(vault::status(&state).await.unwrap().set_up);
    let again = vault::start_setup(&state, BOX_PASSWORD.into()).await;
    assert!(again.unwrap_err().contains("already set up"));
    state.shutdown();
}

#[tokio::test]
async fn nothing_is_released_or_added_until_the_box_is_set_up_and_unlocked() {
    let state = state_with_agent();
    key_from_before(&state, "github").await;
    let refused = release(&state, AGENT, "github", &github())
        .await
        .unwrap_err();
    assert!(
        refused.contains("unlock the Lock box in Settings"),
        "{refused}"
    );
    assert!(!refused.contains(VALUE));
    assert!(decisions(&state).contains("the Lock box is locked"));
    let other = new_key("other", VALUE, rules(&["api.github.com"], LockLevel::Open));
    assert_eq!(
        add_entry(&state, other.clone()).await.unwrap_err(),
        vault::NOT_SET_UP
    );

    set_up(&state).await;
    vault::lock(&state);
    assert!(release(&state, AGENT, "github", &github()).await.is_err());
    assert_eq!(add_entry(&state, other).await.unwrap_err(), vault::LOCKED);
    let wrong = vault::unlock(&state, "not the box password".into()).await;
    assert!(wrong.unwrap_err().contains("isn't the Lock box's password"));
    assert!(vault::status(&state)
        .await
        .unwrap()
        .unlocked_until
        .is_none());

    vault::unlock(&state, BOX_PASSWORD.into()).await.unwrap();
    assert!(release(&state, AGENT, "github", &github()).await.is_ok());
    state.shutdown();
}

#[tokio::test]
async fn the_box_locks_again_after_its_unlock_time() {
    let state = state_with_agent();
    key_from_before(&state, "github").await;
    set_up(&state).await;
    assert!(release(&state, AGENT, "github", &github()).await.is_ok());

    state.lock_box().advance(15 * 60_000 + 1);
    assert!(vault::status(&state)
        .await
        .unwrap()
        .unlocked_until
        .is_none());
    let refused = release(&state, AGENT, "github", &github())
        .await
        .unwrap_err();
    assert!(refused.contains("Lock box is locked"), "{refused}");

    // A longer unlock time counts from the next unlock
    for bad in [0, 241] {
        assert!(vault::set_unlock_minutes(&state, bad).await.is_err());
    }
    vault::set_unlock_minutes(&state, 60).await.unwrap();
    let until = vault::unlock(&state, BOX_PASSWORD.into()).await.unwrap();
    let left = until as i64 - state.lock_box().now();
    assert!((59 * 60_000..=60 * 60_000).contains(&left), "{left}");
    state.lock_box().advance(59 * 60_000);
    assert!(release(&state, AGENT, "github", &github()).await.is_ok());
    state.shutdown();
}

#[tokio::test]
async fn quitting_locks_the_box() {
    let state = state_with_agent();
    set_up(&state).await;
    assert!(state.lock_box().box_key().is_some());
    state.shutdown();
    assert!(state.lock_box().box_key().is_none());
}

#[tokio::test]
async fn the_recovery_phrase_sets_a_new_password() {
    let state = state_with_agent();
    key_from_before(&state, "github").await;
    let phrase = set_up(&state).await;
    vault::lock(&state);

    let weak = vault::recover(&state, phrase.clone(), "short".into()).await;
    assert!(weak.is_err());
    let wrong = vault::recover(&state, "abandon ".repeat(24), NEW_PASSWORD.into()).await;
    assert!(wrong.is_err());
    vault::recover(&state, phrase, NEW_PASSWORD.into())
        .await
        .unwrap();
    // Open now, and the keys sealed before still open
    assert!(release(&state, AGENT, "github", &github()).await.is_ok());
    vault::lock(&state);
    assert!(vault::unlock(&state, BOX_PASSWORD.into()).await.is_err());
    vault::unlock(&state, NEW_PASSWORD.into()).await.unwrap();
    assert!(decisions(&state).contains("- **Decision:** new password"));
    state.shutdown();
}

#[tokio::test]
async fn reset_deletes_every_value_after_a_typed_confirm() {
    let state = state_with_agent();
    add_key(
        &state,
        "github",
        rules(&["api.github.com"], LockLevel::Open),
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("passwords.csv");
    std::fs::write(
        &csv,
        "url,username,password\nhttps://a.example.com,ada,pw-a\n",
    )
    .unwrap();
    entries::import(&state, csv.display().to_string(), false)
        .await
        .unwrap();
    let id = entries::list(&state)
        .await
        .unwrap()
        .into_iter()
        .find(|entry| entry.kind == EntryKind::Login)
        .unwrap()
        .id;

    assert!(vault::reset(&state, "reset please".into()).await.is_err());
    assert!(vault::status(&state).await.unwrap().set_up);
    vault::reset(&state, "RESET".into()).await.unwrap();
    let shown = overview(&state).await.unwrap();
    assert!(!shown.vault.set_up);
    assert!(shown.entries.is_empty());
    assert_eq!(state.secrets().get("nandi.lockbox.github").unwrap(), None);
    assert_eq!(state.secrets().get(&keychain_entry(&id)).unwrap(), None);
    // A new box can be set up after
    set_up(&state).await;
    state.shutdown();
}

#[tokio::test]
async fn passwords_import_from_a_csv_and_never_come_back_out() {
    let watching = crate::test_log::watch();
    let state = state_with_agent();
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("Chrome Passwords.csv");
    let path = csv.display().to_string();
    std::fs::write(
        &csv,
        "name,url,username,password,note\n\
         GitHub,https://github.com/login,ada-user-71,pw-github-5c1e,\n\
         Bank,https://online.bank.example/,ada-bank-71,pw-bank-9d2f,\n\
         Old,http://plain.example.com/,ada,pw-plain,\n",
    )
    .unwrap();

    // Locked or not set up: nothing is read
    assert!(entries::preview_import(&state, path.clone()).await.is_err());
    open_the_box(&state).await;

    let preview = entries::preview_import(&state, path.clone()).await.unwrap();
    let shown = serde_json::to_string(&preview).unwrap();
    assert!(
        shown.contains("github.com") && shown.contains("ada-user-71"),
        "{shown}"
    );
    assert!(
        !shown.contains("pw-github-5c1e"),
        "the preview never has a password"
    );
    assert_eq!(preview.rows.len(), 2);
    assert!(preview.rows.iter().all(|row| !row.saved));
    assert_eq!(preview.skipped.len(), 1);
    assert_eq!(preview.skipped[0].line, 4);

    let done = entries::import(&state, path.clone(), false).await.unwrap();
    assert_eq!(
        (done.added, done.updated, done.kept, done.skipped),
        (2, 0, 0, 1)
    );
    let mut list = entries::list(&state).await.unwrap();
    // A CSV makes Logins: no name, an ID of `login.<hex>`, sealed as passwords
    for entry in &list {
        assert_eq!(entry.kind, EntryKind::Login);
        assert!(entry.name.is_none() && entry.id.starts_with("login."));
        assert!(entry.stored && entry.url.is_some() && !entry.has_notes);
    }
    list.sort_by(|a, b| a.rules.hosts.cmp(&b.rules.hosts));
    let sites: Vec<(&str, Option<&str>)> = list
        .iter()
        .map(|p| (p.rules.hosts[0].as_str(), p.username.as_deref()))
        .collect();
    assert_eq!(
        sites,
        [
            ("github.com", Some("ada-user-71")),
            ("online.bank.example", Some("ada-bank-71"))
        ]
    );
    // Sealed in the keychain, and the username sealed in state.db
    let github = &list[0];
    let sealed = state
        .secrets()
        .get(&keychain_entry(&github.id))
        .unwrap()
        .unwrap();
    assert!(sealed.starts_with("v1.") && !sealed.contains("pw-github-5c1e"));
    let db_text = state
        .db()
        .call(|conn| {
            conn.query_row(
                "SELECT group_concat(json_extract(hosts, '$[0]') || ' ' || username || ' '
                                     || coalesce(title, ''), '\n')
                   FROM lock_box_entries WHERE kind = 'login'",
                [],
                |row| row.get::<_, String>(0),
            )
        })
        .await
        .unwrap();
    assert!(db_text.contains("github.com"), "{db_text}");
    assert!(
        !db_text.contains("ada-user-71") && !db_text.contains("pw-github"),
        "{db_text}"
    );
    let opened = crypto::open(
        &state.lock_box().box_key().unwrap(),
        &github.id,
        SealedKind::Password,
        &sealed,
    )
    .unwrap();
    assert_eq!(opened.as_str(), "pw-github-5c1e");

    // Again: saved ones are kept, or take the file's password after a yes
    let preview = entries::preview_import(&state, path.clone()).await.unwrap();
    assert!(preview.rows.iter().all(|row| row.saved));
    let done = entries::import(&state, path.clone(), false).await.unwrap();
    assert_eq!((done.added, done.kept), (0, 2));
    std::fs::write(
        &csv,
        "url,username,password\nhttps://github.com/,ada-user-71,pw-github-new\n",
    )
    .unwrap();
    let done = entries::import(&state, path.clone(), true).await.unwrap();
    assert_eq!((done.added, done.updated), (0, 1));
    let sealed = state
        .secrets()
        .get(&keychain_entry(&github.id))
        .unwrap()
        .unwrap();
    let opened = crypto::open(
        &state.lock_box().box_key().unwrap(),
        &github.id,
        SealedKind::Password,
        &sealed,
    )
    .unwrap();
    assert_eq!(opened.as_str(), "pw-github-new");

    // Locked: the list keeps its sites and hides the usernames
    vault::lock(&state);
    let locked = entries::list(&state).await.unwrap();
    assert_eq!(locked.len(), 2);
    assert!(locked.iter().all(|p| p.username.is_none()));

    // The file imported last can be deleted, and only that one
    entries::delete_imported_file(&state).await.unwrap();
    assert!(!csv.exists());
    assert!(entries::delete_imported_file(&state).await.is_err());

    entries::delete_entry(&state, github.id.clone())
        .await
        .unwrap();
    assert_eq!(
        state.secrets().get(&keychain_entry(&github.id)).unwrap(),
        None
    );
    assert!(entries::delete_entry(&state, "github".into())
        .await
        .is_err());

    let record = decisions(&state);
    assert!(record.contains("2 added"), "{record}");
    for secret in ["pw-github-5c1e", "pw-bank-9d2f", "pw-github-new"] {
        assert!(!record.contains(secret), "the record holds {secret}");
        if watching {
            assert!(
                !crate::test_log::contains(secret),
                "a log line holds {secret}"
            );
        }
    }
    state.shutdown();
}

#[tokio::test]
async fn a_csv_without_password_columns_is_refused_calmly() {
    let state = state_with_agent();
    open_the_box(&state).await;
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("notes.csv");
    std::fs::write(&csv, "title,notes\nA,secret-note\n").unwrap();
    let error = entries::preview_import(&state, csv.display().to_string())
        .await
        .unwrap_err();
    assert!(error.contains("url and password"), "{error}");
    assert!(!error.contains("secret-note"));
    let missing =
        entries::preview_import(&state, dir.path().join("none.csv").display().to_string()).await;
    assert!(missing.unwrap_err().contains("Couldn't read"));
    state.shutdown();
}
