//! The second step after the box's password: Windows Hello, a paired
//! phone, or none; and a failed step never falls back to a weaker one.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;

use super::second_step::{self, SecondStep};
use super::tests::{decisions, state_with_agent, BOX_PASSWORD};
use super::unlock::{SystemUnlock, UnlockOutcome};
use super::*;
use crate::model::ApprovalDecision;

/// Windows Hello, answered by the test
struct Hello {
    outcome: UnlockOutcome,
    asked: AtomicUsize,
}

impl Hello {
    fn answering(outcome: UnlockOutcome) -> Arc<Self> {
        Arc::new(Self {
            outcome,
            asked: AtomicUsize::new(0),
        })
    }

    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl SystemUnlock for Hello {
    async fn available(&self) -> Option<&'static str> {
        Some("Windows Hello")
    }

    async fn verify(&self, _message: &str) -> UnlockOutcome {
        self.asked.fetch_add(1, Ordering::SeqCst);
        self.outcome
    }
}

/// A set-up box, locked again
async fn locked_box() -> AppState {
    let state = state_with_agent();
    let phrase = vault::start_setup(&state, BOX_PASSWORD.into())
        .await
        .unwrap();
    let words = phrase
        .ask
        .iter()
        .map(|place| phrase.words[*place as usize - 1].clone())
        .collect();
    vault::finish_setup(&state, words).await.unwrap();
    vault::lock(&state);
    state
}

/// A phone paired and confirmed, as `own_devices` keeps one
async fn pair_a_phone(state: &AppState) {
    state
        .db()
        .call(|conn| {
            conn.execute(
                "INSERT INTO own_devices (device_id, name, state, created_at)
                 VALUES ('device.1', 'Ada''s phone', 'active', 1)",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
}

fn unlocked(state: &AppState) -> bool {
    state.lock_box().box_key().is_some()
}

/// The phone's waiting item, once the unlock has asked
async fn phone_item(state: &AppState) -> crate::model::PendingApproval {
    for _ in 0..500 {
        if let Some(item) = second_step::phone_item(state) {
            return item;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the phone was never asked");
}

#[tokio::test]
async fn with_windows_hello_unlocking_asks_it_after_the_password() {
    let state = locked_box().await;
    let hello = Hello::answering(UnlockOutcome::Verified);
    state.lock_box().set_unlocker(hello.clone());
    let status = vault::status(&state).await.unwrap();
    assert_eq!(status.second_step, SecondStep::SystemUnlock);
    assert_eq!(status.second_step_name.as_deref(), Some("Windows Hello"));

    // A wrong password never reaches the second step
    assert!(vault::unlock(&state, "not the password at all".into())
        .await
        .is_err());
    assert_eq!(hello.asked(), 0);

    vault::unlock(&state, BOX_PASSWORD.into()).await.unwrap();
    assert_eq!(hello.asked(), 1);
    assert!(unlocked(&state));
    assert!(decisions(&state).contains("with the box's password and Windows Hello"));
    state.shutdown();
}

#[tokio::test]
async fn a_declined_or_unavailable_windows_hello_keeps_the_box_locked() {
    let state = locked_box().await;
    // A paired phone is there too: it is never asked instead
    pair_a_phone(&state).await;
    state.lock_box().set_test_relay_up(true);
    for (outcome, says) in [
        (UnlockOutcome::Declined, "didn't confirm it's you"),
        (UnlockOutcome::Unavailable, "couldn't ask right now"),
    ] {
        state.lock_box().set_unlocker(Hello::answering(outcome));
        let refused = vault::unlock(&state, BOX_PASSWORD.into())
            .await
            .unwrap_err();
        assert!(refused.contains(says), "{refused}");
        assert!(!unlocked(&state));
        assert!(second_step::phone_item(&state).is_none(), "no fallback");
    }
    assert!(decisions(&state).contains("- **Decision:** not unlocked"));
    state.shutdown();
}

#[tokio::test]
async fn without_windows_hello_a_paired_phone_approves_the_unlock() {
    let state = locked_box().await;
    pair_a_phone(&state).await;
    state.lock_box().set_test_relay_up(true);
    let status = vault::status(&state).await.unwrap();
    assert_eq!(status.second_step, SecondStep::Phone);
    assert_eq!(status.second_step_name.as_deref(), Some("Ada's phone"));

    let unlocking = tokio::spawn({
        let state = state.clone();
        async move { vault::unlock(&state, BOX_PASSWORD.into()).await }
    });
    let item = phone_item(&state).await;
    assert_eq!(item.tool, second_step::PHONE_TOOL);
    assert!(second_step::is_phone_item(&item.id));
    assert!(!unlocked(&state), "not before the phone answers");
    // The computer's own Inbox never lists it: only the phone answers
    let desktop = crate::services::chat::list_pending_approvals(&state)
        .await
        .unwrap();
    assert!(desktop.iter().all(|a| a.id != item.id));
    // A phone may approve it
    assert_eq!(
        crate::services::own_devices::desktop_only::reason(&item.tool, &item.args),
        None
    );

    second_step::phone_answered(
        &state,
        &item.id,
        ApprovalDecision::Approved,
        "Ada's phone (device.1)".into(),
    )
    .unwrap();
    unlocking.await.unwrap().unwrap();
    assert!(unlocked(&state));
    assert!(second_step::phone_item(&state).is_none());
    assert!(decisions(&state).contains("approved on Ada's phone"));
    // Answered once: a second answer finds nothing
    assert!(
        second_step::phone_answered(&state, &item.id, ApprovalDecision::Approved, "x".into())
            .is_err()
    );
    state.shutdown();
}

#[tokio::test]
async fn a_declined_or_unanswered_phone_keeps_the_box_locked() {
    let state = locked_box().await;
    pair_a_phone(&state).await;
    state.lock_box().set_test_relay_up(true);

    let unlocking = tokio::spawn({
        let state = state.clone();
        async move { vault::unlock(&state, BOX_PASSWORD.into()).await }
    });
    let item = phone_item(&state).await;
    second_step::phone_answered(
        &state,
        &item.id,
        ApprovalDecision::Rejected,
        "Ada's phone (device.1)".into(),
    )
    .unwrap();
    let refused = unlocking.await.unwrap().unwrap_err();
    assert!(refused.contains("Declined on Ada's phone"), "{refused}");
    assert!(!unlocked(&state));

    // Nobody answers in time
    state.lock_box().set_phone_wait(Duration::from_millis(100));
    let refused = vault::unlock(&state, BOX_PASSWORD.into())
        .await
        .unwrap_err();
    assert!(refused.contains("didn't answer"), "{refused}");
    assert!(!unlocked(&state));
    assert!(second_step::phone_item(&state).is_none());
    state.shutdown();
}

#[tokio::test]
async fn a_phone_that_can_t_be_reached_keeps_the_box_locked() {
    let state = locked_box().await;
    pair_a_phone(&state).await;
    let refused = vault::unlock(&state, BOX_PASSWORD.into())
        .await
        .unwrap_err();
    assert!(refused.contains("can't be reached"), "{refused}");
    assert!(!unlocked(&state));
    assert!(second_step::phone_item(&state).is_none());
    state.shutdown();
}

#[tokio::test]
async fn with_neither_the_password_alone_unlocks() {
    let state = locked_box().await;
    let status = vault::status(&state).await.unwrap();
    assert_eq!(status.second_step, SecondStep::None);
    assert_eq!(status.second_step_name, None);
    vault::unlock(&state, BOX_PASSWORD.into()).await.unwrap();
    assert!(unlocked(&state));
    assert!(decisions(&state).contains("no second step on this computer"));
    state.shutdown();
}
