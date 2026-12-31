//! Browser sign-in with a saved password: only on its own site, only while
//! the box is unlocked, and only after the person's yes (once, or always).

use reqwest::Url;

use super::sign_in::{self, CARD_TOOL};
use super::tests::{
    decisions, open_the_box, pending_key_approval, start_run, state_with_agent, AGENT,
};
use super::*;
use crate::model::ApprovalDecision;
use crate::services::pilots::fill_login::SignInUse;

const USERNAME: &str = "ada-signin-71";
const PASSWORD: &str = "pw-signin-5c1e9d";

fn page(url: &str) -> Url {
    Url::parse(url).unwrap()
}

/// A core with an unlocked box holding one password for github.com
async fn with_a_saved_password() -> AppState {
    let state = state_with_agent();
    open_the_box(&state).await;
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("passwords.csv");
    std::fs::write(
        &csv,
        format!("url,username,password\nhttps://github.com/login,{USERNAME},{PASSWORD}\n"),
    )
    .unwrap();
    entries::import(&state, csv.display().to_string(), false)
        .await
        .unwrap();
    state
}

async fn fill(state: &AppState, url: &str) -> Result<(String, String), String> {
    sign_in::login(state, AGENT, "github.com", &page(url), SignInUse::Form)
        .await
        .map(|login| sign_in::plain(&login))
}

fn no_value_in(text: &str) {
    assert!(
        !text.contains(PASSWORD) && !text.contains(USERNAME),
        "{text}"
    );
}

#[tokio::test]
async fn a_password_fills_only_on_its_own_site_while_the_box_is_unlocked() {
    let state = with_a_saved_password().await;
    sign_in::allow(&state, AGENT.into(), "GitHub.com".into())
        .await
        .unwrap();
    assert_eq!(
        fill(&state, "https://github.com/login").await.unwrap(),
        (USERNAME.to_string(), PASSWORD.to_string())
    );
    // Any port is the same site
    assert!(fill(&state, "https://github.com:8443/login").await.is_ok());
    for wrong in [
        "http://github.com/login",
        "https://github.com.evil.com/login",
        "https://www.github.com/login",
        "https://evilgithub.com/",
    ] {
        let refused = fill(&state, wrong).await.unwrap_err();
        assert!(
            refused.contains("fills only on its own site"),
            "{wrong}: {refused}"
        );
        no_value_in(&refused);
    }
    // Another site with no password saved, and not a site at all
    let none = sign_in::login(
        &state,
        AGENT,
        "gitlab.com",
        &page("https://gitlab.com/"),
        SignInUse::Form,
    )
    .await
    .unwrap_err();
    assert!(none.contains("no password"), "{none}");
    // A `*.` site is a site name, but the login saved is for github.com
    let pattern = sign_in::login(
        &state,
        AGENT,
        "*.github.com",
        &page("https://a.github.com/"),
        SignInUse::Form,
    )
    .await
    .unwrap_err();
    assert!(pattern.contains("no password"), "{pattern}");
    // A public suffix is never a site
    assert!(sign_in::login(
        &state,
        AGENT,
        "*.co.uk",
        &page("https://a.co.uk/"),
        SignInUse::Form
    )
    .await
    .is_err());
    // A pasted address is reduced to its site
    assert!(
        sign_in::allow(&state, AGENT.into(), "https://*.github.com/x?y=1".into())
            .await
            .is_ok()
    );

    // Locked: nothing
    vault::lock(&state);
    let locked = fill(&state, "https://github.com/login").await.unwrap_err();
    assert!(locked.contains("Lock box is locked"), "{locked}");

    let record = decisions(&state);
    assert!(
        record.contains("sign-in for agent 'writer' to github.com"),
        "{record}"
    );
    assert!(record.contains("- **Decision:** filled"), "{record}");
    assert!(
        record.contains("the page was github.com.evil.com"),
        "{record}"
    );
    no_value_in(&record);
    state.shutdown();
}

#[tokio::test]
async fn the_browser_answering_a_sites_http_sign_in_uses_the_same_login_and_says_so() {
    let state = with_a_saved_password().await;
    sign_in::allow(&state, AGENT.into(), "github.com".into())
        .await
        .unwrap();
    let login = sign_in::login(
        &state,
        AGENT,
        "github.com",
        &page("https://github.com/"),
        SignInUse::HttpBasic,
    )
    .await
    .unwrap();
    assert_eq!(
        sign_in::plain(&login),
        (USERNAME.to_string(), PASSWORD.to_string())
    );
    // The same site rules: another site, or http, gets nothing
    for wrong in ["https://evil.example/", "http://github.com/"] {
        let refused = sign_in::login(
            &state,
            AGENT,
            "github.com",
            &page(wrong),
            SignInUse::HttpBasic,
        )
        .await
        .unwrap_err();
        assert!(refused.contains("fills only on its own site"), "{refused}");
        no_value_in(&refused);
    }
    let record = decisions(&state);
    assert!(
        record.contains("the browser answers the site's HTTP sign-in"),
        "{record}"
    );
    no_value_in(&record);
    state.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_fill_asks_first_allow_once_or_always() {
    let state = with_a_saved_password().await;
    let run = start_run(&state).await;
    let asking = || {
        let state = state.clone();
        tokio::spawn(async move { fill(&state, "https://github.com/login").await })
    };

    // Allow once
    let waiting = asking();
    let card = pending_key_approval(&state, &run.run_id).await;
    assert_eq!(card.tool, CARD_TOOL);
    assert_eq!(card.args["site"], "github.com");
    assert_eq!(card.args["agent"], AGENT);
    no_value_in(&card.args.to_string());
    assert!(!waiting.is_finished(), "it waits for the person");
    crate::services::chat::approve_action(&state, None, card.id, ApprovalDecision::Approved)
        .await
        .unwrap();
    assert!(waiting.await.unwrap().is_ok());

    // Once was once: asked again, and declined
    let waiting = asking();
    let card = pending_key_approval(&state, &run.run_id).await;
    crate::services::chat::approve_action(&state, None, card.id, ApprovalDecision::Rejected)
        .await
        .unwrap();
    let refused = waiting.await.unwrap().unwrap_err();
    assert!(refused.contains("didn't allow"), "{refused}");
    // Not asked again in this run
    let refused = asking().await.unwrap().unwrap_err();
    assert!(refused.contains("earlier in this task"), "{refused}");

    // Always allow: no card from now on, and listed in Settings
    sign_in::allow(&state, AGENT.into(), "github.com".into())
        .await
        .unwrap();
    assert!(asking().await.unwrap().is_ok());
    let listed = sign_in::allowed(&state).await.unwrap();
    assert_eq!(
        listed
            .iter()
            .map(|g| (g.agent_id.as_str(), g.site.as_str()))
            .collect::<Vec<_>>(),
        [(AGENT, "github.com")]
    );
    assert_eq!(overview(&state).await.unwrap().sign_ins.len(), 1);
    // Removed: it asks again (and this run said no already)
    sign_in::remove(&state, AGENT.into(), "github.com".into())
        .await
        .unwrap();
    assert!(asking().await.unwrap().is_err());
    assert!(sign_in::remove(&state, AGENT.into(), "github.com".into())
        .await
        .is_err());
    no_value_in(&decisions(&state));
    state.shutdown();
}

#[tokio::test]
async fn without_a_run_or_from_a_phone_nothing_is_asked() {
    let state = with_a_saved_password().await;
    let refused = fill(&state, "https://github.com/login").await.unwrap_err();
    assert!(refused.contains("no run to ask in"), "{refused}");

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
    let refused = fill(&state, "https://github.com/login").await.unwrap_err();
    assert!(refused.contains("phone"), "{refused}");
    // Always allowed works for a phone's run too, like an Open key
    sign_in::allow(&state, AGENT.into(), "github.com".into())
        .await
        .unwrap();
    assert!(fill(&state, "https://github.com/login").await.is_ok());
    // Its card is never approved from a phone
    assert!(crate::services::own_devices::desktop_only::reason(
        CARD_TOOL,
        &serde_json::json!({"site": "github.com"})
    )
    .is_some());
    state.shutdown();
}

#[tokio::test]
async fn reset_forgets_every_sign_in_always_allowed() {
    let state = with_a_saved_password().await;
    sign_in::allow(&state, AGENT.into(), "github.com".into())
        .await
        .unwrap();
    assert!(
        sign_in::allow(&state, "nobody-here".into(), "github.com".into())
            .await
            .is_err()
    );
    vault::reset(&state, vault::RESET_CONFIRM.into())
        .await
        .unwrap();
    assert!(sign_in::allowed(&state).await.unwrap().is_empty());
    state.shutdown();
}
