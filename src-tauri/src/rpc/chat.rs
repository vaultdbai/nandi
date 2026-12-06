//! Chat commands (`services::chat`).

use crate::model::{
    ApprovalDecision, ChatMessage, ChatSummary, PendingApproval, StudioConversationSummary,
};
use crate::services::a2a::child_control::{self, MessageFrom};
use crate::services::chat::{self, SendMessageResult};
use crate::services::orchestrator::budget::{self, BudgetSettings};
use crate::services::people_ask::{self, AskTarget};
use crate::services::pilots::handover::HandOverAnswer;
use crate::services::stop::{self, StopOutcome};

super::commands! {
    fn send_message(state, agent_id: String, text: String, attachments: Vec<String>, client_message_id: Option<String>) -> SendMessageResult => chat::send_message(&state, agent_id, text, attachments, client_message_id).await;

    /// A reply in a live run's chat: the next turn in that run's own conversation, as its agent
    fn reply_to_run(state, run_id: String, text: String, attachments: Vec<String>, client_message_id: Option<String>) -> SendMessageResult => chat::reply_to_run(&state, run_id, text, attachments, client_message_id).await;

    fn send_studio_message(state, conversation_id: String, text: String, attachments: Vec<String>, client_message_id: Option<String>) -> SendMessageResult => chat::send_studio_message(&state, conversation_id, text, attachments, client_message_id).await;

    /// A new chat with an agent (Nandi by default), its own conversation
    fn create_chat(state, agent_id: String) -> ChatSummary => chat::create_chat(&state, agent_id).await;

    /// A message in one of the person's chats with an agent
    fn send_chat_message(state, conversation_id: String, text: String, attachments: Vec<String>, client_message_id: Option<String>) -> SendMessageResult => chat::send_chat_message(&state, conversation_id, text, attachments, client_message_id).await;

    fn create_studio_conversation(state) -> StudioConversationSummary => chat::create_studio_conversation(&state).await;

    /// Refused unless the approval belongs to `agent_id`
    fn approve_action(state, agent_id: String, approval_id: String, decision: ApprovalDecision) -> () => chat::approve_action(&state, Some(&agent_id), approval_id, decision).await;

    /// Answers a browser hand-over, whichever agent's: done, skipped, or
    /// changed (with the text that went out)
    fn answer_hand_over(state, approval_id: String, answer: HandOverAnswer) -> () => chat::answer_hand_over(&state, approval_id, answer).await;

    /// Answers a run's budget wait: allow `allow_tokens` more tokens, or stop the run (null)
    fn answer_budget_wait(state, approval_id: String, allow_tokens: Option<u32>) -> () => budget::answer(&state, approval_id, allow_tokens).await;

    /// The token caps runs get unless their agent.md sets its own
    fn get_budget_settings(state) -> BudgetSettings => Ok(budget::settings(&state));

    /// Saves the token caps (settings.yaml)
    fn set_budget_settings(state, caps: BudgetSettings) -> () => budget::save_settings(&state, caps).await;

    /// Every pending tool approval, oldest first, with when each expires
    fn list_pending_approvals(state) -> Vec<PendingApproval> => chat::list_pending_approvals(&state).await;

    fn cancel_turn(state, agent_id: String, turn_id: String) -> () => chat::cancel_turn(&state, agent_id, turn_id).await;

    /// `@Sam …` or `@Finance …` in a chat: the ask to that person or each member of the group, kept in the chat with its status (needs the relay)
    fn ask_people_in_chat(state, conversation_id: String, target: AskTarget, text: String) -> ChatMessage => people_ask::ask_in_chat(&state, conversation_id, target, text).await;

    /// Stops a run and everything it started: its delegated runs, the replies queued behind it, and asks about its browser
    fn stop_run(state, run_id: String) -> StopOutcome => stop::stop_run(&state, run_id, chat::decider(&state)).await;

    /// Stops one child chat for the person: its parent goes on with "stopped by the person"
    fn stop_child_chat(state, conversation_id: String) -> StopOutcome => child_control::stop_child_chat(&state, conversation_id, chat::decider(&state)).await;

    /// Stops every child chat a run waits on; the run goes on with "stopped by the person" for each
    fn stop_child_chats(state, run_id: String) -> StopOutcome => child_control::stop_child_chats(&state, run_id, chat::decider(&state)).await;

    /// The person's message to a working child chat: its run reads it at its next step, marked as theirs
    fn message_child_chat(state, conversation_id: String, text: String) -> String => child_control::message_child(&state, conversation_id, text, MessageFrom::Person, chat::decider(&state)).await;

    /// "Close the browser too?": `close` closes it now, otherwise it stays open; false when the question has gone
    fn answer_browser_question(question_id: String, close: bool) -> bool => Ok(stop::answer_browser_question(&question_id, close));
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use crate::services::AppState;

    async fn call(state: &AppState, name: &str, args: Value) -> Result<Value, String> {
        crate::rpc::call(state.clone(), name, args).await.unwrap()
    }

    #[tokio::test]
    async fn studio_conversation_round_trip() {
        let state = AppState::for_tests(vec![]);
        let created = call(&state, "create_studio_conversation", json!({}));
        let id = created.await.unwrap()["id"].as_str().unwrap().to_string();

        let message = json!({ "conversationId": id, "text": "hello", "attachments": [], "clientMessageId": null });
        let sent = call(&state, "send_studio_message", message).await.unwrap();
        assert!(sent["runId"].is_string());

        let listed = call(&state, "get_studio_conversations", json!({}));
        assert_eq!(listed.await.unwrap()[0]["title"], "hello");
        state.shutdown();
    }
}
