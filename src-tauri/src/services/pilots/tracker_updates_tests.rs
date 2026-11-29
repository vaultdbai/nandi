//! Signed tracker list updates: what is taken, what is refused, and what
//! stays in use when the registry can't be read.

use serde_json::json;

use super::tracker_updates::{accept, Offered, TrackerLists, FILE, MOST_BYTES, SIGNED_AS};
use crate::services::domain::trackers::{digest, TrackerList};
use crate::services::marketplace::signature;

/// A publisher key pair for the tests: (secret, public)
fn keys() -> (String, String) {
    let (secret, public) = signature::generate();
    (secret.trim().to_string(), public)
}

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|d| d.to_string()).collect()
}

/// `trackers.json` as the registry publishes it, signed with `secret`
fn signed(secret: &str, version: &str, domains: &[String]) -> Vec<u8> {
    let named = digest(domains);
    let signature = signature::sign(secret, SIGNED_AS, SIGNED_AS, version, &named).unwrap();
    serde_json::to_vec(&json!({
        "format": 1,
        "version": version,
        "date": "2026-12-01",
        "sources": [
            { "name": "Peter Lowe", "url": "https://pgl.yoyo.org/adservers/" },
            { "name": "Domain Intelligence", "url": "https://domainintelligence.uk/" }
        ],
        "domains": domains,
        "digest": named,
        "signature": signature,
    }))
    .unwrap()
}

/// A version newer than the shipped copy's
const NEWER: &str = "2099.1.1";

#[test]
fn a_good_signature_brings_the_new_list_into_use_and_keeps_it() {
    let (secret, public) = keys();
    let dir = tempfile::tempdir().unwrap();
    let lists = TrackerLists::new(&public, dir.path());
    assert!(lists.current().is_tracker("ad.doubleclick.net"), "shipped");

    let bytes = signed(&secret, NEWER, &names(&["tracker.example.org"]));
    assert_eq!(lists.fetched(Ok(bytes)), Offered::Updated(NEWER.into()));
    assert!(lists.current().is_tracker("x.tracker.example.org"));
    assert!(!lists.current().is_tracker("ad.doubleclick.net"));
    assert!(dir.path().join(FILE).exists());

    // A restart, offline: the kept list is checked again and used
    let again = TrackerLists::new(&public, dir.path());
    assert_eq!(again.current().version().to_string(), NEWER);
    assert!(again.current().is_tracker("tracker.example.org"));
}

#[test]
fn a_list_not_newer_than_the_one_in_use_changes_nothing() {
    let (secret, public) = keys();
    let dir = tempfile::tempdir().unwrap();
    let lists = TrackerLists::new(&public, dir.path());
    let old = signed(&secret, "2026.1.1", &names(&["old.example.org"]));
    assert_eq!(lists.fetched(Ok(old)), Offered::NotNewer);
    assert!(lists.current().is_tracker("ad.doubleclick.net"));
    assert!(!dir.path().join(FILE).exists());

    let newer = signed(&secret, NEWER, &names(&["new.example.org"]));
    lists.fetched(Ok(newer));
    // An older signed list later never rolls it back
    let replayed = signed(&secret, "2098.1.1", &names(&["old.example.org"]));
    assert_eq!(lists.fetched(Ok(replayed)), Offered::NotNewer);
    assert!(lists.current().is_tracker("new.example.org"));
}

#[test]
fn a_bad_or_missing_signature_keeps_the_list_in_use() {
    let (_, public) = keys();
    let (stranger, _) = keys();
    let dir = tempfile::tempdir().unwrap();
    let lists = TrackerLists::new(&public, dir.path());

    let wrong_key = signed(&stranger, NEWER, &names(&["evil.example.org"]));
    let Offered::Refused(why) = lists.fetched(Ok(wrong_key)) else {
        panic!("a stranger's signature was taken");
    };
    assert!(why.contains("signature"), "{why}");

    let mut unsigned: serde_json::Value =
        serde_json::from_slice(&signed(&stranger, NEWER, &names(&["a.example.org"]))).unwrap();
    unsigned.as_object_mut().unwrap().remove("signature");
    let refused = lists.fetched(Ok(serde_json::to_vec(&unsigned).unwrap()));
    assert_eq!(refused, Offered::Refused("it isn't signed".into()));

    assert!(lists.current().is_tracker("ad.doubleclick.net"));
    assert!(!lists.current().is_tracker("evil.example.org"));
    assert!(!dir.path().join(FILE).exists());
}

#[test]
fn a_tampered_body_is_refused() {
    let (secret, public) = keys();
    let signed_bytes = signed(&secret, NEWER, &names(&["a.example.org", "b.example.org"]));
    let file: serde_json::Value = serde_json::from_slice(&signed_bytes).unwrap();

    // A domain taken out, with the digest left as signed
    let mut dropped = file.clone();
    dropped["domains"] = json!(["a.example.org"]);
    assert!(accept(&serde_json::to_vec(&dropped).unwrap(), &public).is_err());
    // ... and with the digest recomputed to match
    dropped["digest"] = json!(digest(&names(&["a.example.org"])));
    assert!(accept(&serde_json::to_vec(&dropped).unwrap(), &public).is_err());
    // The version raised
    let mut raised = file.clone();
    raised["version"] = json!("2100.1.1");
    assert!(accept(&serde_json::to_vec(&raised).unwrap(), &public).is_err());
    // Not JSON at all
    assert!(accept(b"doubleclick.net\n", &public).is_err());
    // Untouched, it checks out
    assert!(accept(&signed_bytes, &public).is_ok());
}

#[test]
fn signed_lists_that_break_the_rules_are_refused() {
    let (secret, public) = keys();
    // Signed, but empty, or with a name that isn't a plain host
    for domains in [
        names(&[]),
        names(&["ok.example.org", "*.wild.example.org"]),
        names(&["ok.example.org", "127.0.0.1"]),
    ] {
        let bytes = signed(&secret, NEWER, &domains);
        assert!(accept(&bytes, &public).is_err(), "{domains:?}");
    }
    // Over the size cap, before anything is read
    let huge = vec![b' '; MOST_BYTES + 1];
    let why = accept(&huge, &public).unwrap_err();
    assert!(why.contains("bytes"), "{why}");
    // Too many domains, signed
    let many: Vec<String> = (0..=crate::services::domain::trackers::MOST_DOMAINS)
        .map(|i| format!("d{i}.example.org"))
        .collect();
    assert!(accept(&signed(&secret, NEWER, &many), &public).is_err());
}

#[test]
fn offline_the_list_in_use_stays() {
    let (secret, public) = keys();
    let dir = tempfile::tempdir().unwrap();
    let lists = TrackerLists::new(&public, dir.path());
    let refused = lists.fetched(Err("Couldn't reach github.com".into()));
    assert!(matches!(refused, Offered::Refused(_)));
    assert!(lists.current().is_tracker("ad.doubleclick.net"));

    lists.fetched(Ok(signed(&secret, NEWER, &names(&["new.example.org"]))));
    lists.fetched(Err("Couldn't reach github.com".into()));
    assert!(
        lists.current().is_tracker("new.example.org"),
        "the last good one"
    );
}

#[test]
fn a_kept_list_that_no_longer_checks_out_falls_back_to_the_shipped_copy() {
    let (secret, public) = keys();
    let dir = tempfile::tempdir().unwrap();
    // Tampered on disk
    let mut file: serde_json::Value =
        serde_json::from_slice(&signed(&secret, NEWER, &names(&["new.example.org"]))).unwrap();
    file["domains"] = json!(["other.example.org"]);
    std::fs::write(dir.path().join(FILE), serde_json::to_vec(&file).unwrap()).unwrap();
    let lists = TrackerLists::new(&public, dir.path());
    assert_eq!(lists.current().version(), TrackerList::shipped().version());
    assert!(lists.current().is_tracker("ad.doubleclick.net"));

    // Good, but older than the shipped copy
    std::fs::write(
        dir.path().join(FILE),
        signed(&secret, "2020.1.1", &names(&["old.example.org"])),
    )
    .unwrap();
    let lists = TrackerLists::new(&public, dir.path());
    assert!(lists.current().is_tracker("ad.doubleclick.net"));
    assert!(!lists.current().is_tracker("old.example.org"));
}

#[test]
fn a_refresh_asks_at_most_once_an_hour_unless_forced() {
    let (_, public) = keys();
    let dir = tempfile::tempdir().unwrap();
    let lists = TrackerLists::new(&public, dir.path());
    assert!(lists.due(false));
    assert!(!lists.due(false));
    assert!(lists.due(true));
}
