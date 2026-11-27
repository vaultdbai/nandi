//! The second step after the box's password: proof the person is at this
//! computer, or holds their phone.
//!
//! | This computer has                        | The second step                                   |
//! | ---------------------------------------- | ------------------------------------------------- |
//! | Windows Hello (`unlock::SystemUnlock`)   | Its prompt: face, fingerprint or the computer PIN |
//! | Else a paired phone (`own_devices`)      | "Unlock the Lock box" in the phone's Inbox, approved with its PIN |
//! | Neither                                  | The password alone; Settings suggests pairing a phone |
//!
//! A declined, cancelled or timed-out step keeps the box locked. Nothing
//! falls back to a weaker step: a Windows Hello that can't ask now is a
//! refusal, not the phone or the password alone.
//!
//! The phone's item lives in memory only, beside the Inbox's approvals the
//! phone reads (`own_devices::inbox::AppInbox`). Only a phone answers it:
//! the computer's Inbox never lists it, so the person at the computer
//! can't approve their own unlock.

use std::time::Duration;

use serde::Serialize;
use specta::Type;
use tokio::sync::oneshot;

use super::unlock::UnlockOutcome;
use crate::model::{ApprovalDecision, PendingApproval};
use crate::services::own_devices::store::{self as devices, RowState};
use crate::services::AppState;

/// The phone item's tool
pub const PHONE_TOOL: &str = "lock_box_unlock";
/// The phone item's ID starts with this
pub const PHONE_PREFIX: &str = "lockbox-unlock:";
/// How long the phone has to answer
pub const PHONE_WAIT: Duration = Duration::from_secs(3 * 60);

/// Which second step unlocking asks for here
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum SecondStep {
    /// The OS prompt (Windows Hello)
    SystemUnlock,
    /// An approval on a paired phone
    Phone,
    /// The password alone
    None,
}

/// The step, from what this computer has: Windows Hello first, then a
/// paired phone, then none
pub fn choose(system_unlock: bool, phone_paired: bool) -> SecondStep {
    if system_unlock {
        SecondStep::SystemUnlock
    } else if phone_paired {
        SecondStep::Phone
    } else {
        SecondStep::None
    }
}

/// The phone's waiting item (memory only)
pub(super) struct PhoneAsk {
    id: String,
    created_at: i64,
    expires_at: i64,
    minutes: u32,
    answer: oneshot::Sender<(ApprovalDecision, String)>,
}

impl PhoneAsk {
    pub(super) fn id(&self) -> &str {
        &self.id
    }
}

/// The paired phones that may answer: confirmed, and not locked by wrong PINs
async fn active_phones(state: &AppState) -> Vec<String> {
    state
        .db()
        .call(|conn| devices::list(conn))
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|row| row.state == RowState::Active && !row.is_locked())
        .map(|row| row.name)
        .collect()
}

/// The step unlocking asks for here, and what it is called (`Windows
/// Hello`, the phone's name)
pub async fn current(state: &AppState) -> (SecondStep, Option<String>) {
    if let Some(prompt) = state.lock_box().unlocker().available().await {
        return (SecondStep::SystemUnlock, Some(prompt.to_string()));
    }
    let phones = active_phones(state).await;
    match choose(false, !phones.is_empty()) {
        SecondStep::Phone => (SecondStep::Phone, Some(phones.join(", "))),
        step => (step, None),
    }
}

/// Runs the second step for an unlock of `minutes`. `Ok`: how the person
/// proved it (for the record); `Err`: why the box stays locked.
pub(super) async fn verify(state: &AppState, minutes: u32) -> Result<String, String> {
    match current(state).await {
        (SecondStep::SystemUnlock, prompt) => {
            let prompt = prompt.unwrap_or_default();
            system_unlock(state, &prompt, minutes).await
        }
        (SecondStep::Phone, _) => phone(state, minutes).await,
        (SecondStep::None, _) => Ok("no second step on this computer".to_string()),
    }
}

async fn system_unlock(state: &AppState, prompt: &str, minutes: u32) -> Result<String, String> {
    let lock_box = state.lock_box();
    let unlocker = lock_box.unlocker();
    // One OS prompt at a time, held until it is answered
    let _prompt_guard = lock_box.prompting.lock().await;
    let message = format!("Unlock the Lock box for {minutes} minutes");
    match unlocker.verify(&message).await {
        UnlockOutcome::Verified => Ok(prompt.to_string()),
        UnlockOutcome::Declined => Err(format!(
            "{prompt} didn't confirm it's you: the Lock box stays locked"
        )),
        UnlockOutcome::Unavailable => Err(format!(
            "{prompt} couldn't ask right now: the Lock box stays locked. Try again"
        )),
    }
}

/// Whether a phone can reach this Nandi now: through the relay
fn phone_reachable(state: &AppState) -> bool {
    #[cfg(test)]
    if state.lock_box().test_relay_up() {
        return true;
    }
    crate::services::relay::unavailable::connected(state.relay_client()).is_ok()
}

/// The phone's step: an item in its Inbox, approved with its PIN, within
/// the wait
async fn phone(state: &AppState, minutes: u32) -> Result<String, String> {
    if !phone_reachable(state) {
        return Err(
            "Your phone can't be reached: Nandi isn't connected to your relay. Unlock when it is, \
             or set a new password with your recovery phrase"
                .to_string(),
        );
    }
    let lock_box = state.lock_box();
    let wait = lock_box.phone_wait();
    let now = crate::db::now_ms();
    let id = format!("{PHONE_PREFIX}{}", uuid::Uuid::new_v4().simple());
    let (sender, receiver) = oneshot::channel();
    // A newer unlock replaces one still waiting: that one ends cancelled
    lock_box.set_phone_ask(Some(PhoneAsk {
        id: id.clone(),
        created_at: now,
        expires_at: now + i64::try_from(wait.as_millis()).unwrap_or(i64::MAX),
        minutes,
        answer: sender,
    }));
    let answered = tokio::time::timeout(wait, receiver).await;
    lock_box.clear_phone_ask(&id);
    match answered {
        Ok(Ok((ApprovalDecision::Approved, device))) => Ok(format!("approved on {device}")),
        Ok(Ok((ApprovalDecision::Rejected, device))) => {
            Err(format!("Declined on {device}: the Lock box stays locked"))
        }
        Ok(Err(_)) => Err("The unlock was cancelled: the Lock box stays locked".to_string()),
        Err(_) => Err(format!(
            "Your phone didn't answer within {} minutes: the Lock box stays locked",
            wait.as_secs().div_ceil(60)
        )),
    }
}

/// The phone's Inbox item for an unlock waiting on it, if one is
pub fn phone_item(state: &AppState) -> Option<PendingApproval> {
    state.lock_box().with_phone_ask(|ask| PendingApproval {
        id: ask.id.clone(),
        agent_id: crate::services::builtin_agents::DEFAULT_AGENT.to_string(),
        run_id: String::new(),
        conversation_id: String::new(),
        tool: PHONE_TOOL.to_string(),
        args: serde_json::json!({
            "title": "Unlock the Lock box on your computer",
            "minutes": ask.minutes,
        }),
        created_at: ask.created_at as f64,
        expires_at: Some(ask.expires_at as f64),
    })
}

/// Whether `id` names a phone unlock item
pub fn is_phone_item(id: &str) -> bool {
    id.starts_with(PHONE_PREFIX)
}

/// A phone's answer to unlock item `id`, after its PIN was checked
/// (`own_devices`). `device` names the phone for the record.
pub fn phone_answered(
    state: &AppState,
    id: &str,
    decision: ApprovalDecision,
    device: String,
) -> Result<(), String> {
    let ask = state
        .lock_box()
        .take_phone_ask(id)
        .ok_or("Nothing waits for that any more")?;
    ask.answer
        .send((decision, device))
        .map_err(|_| "Nothing waits for that any more".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_hello_first_then_a_phone_then_the_password_alone() {
        assert_eq!(choose(true, true), SecondStep::SystemUnlock);
        assert_eq!(choose(true, false), SecondStep::SystemUnlock);
        assert_eq!(choose(false, true), SecondStep::Phone);
        assert_eq!(choose(false, false), SecondStep::None);
    }
}
