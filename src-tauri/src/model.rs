//! Serializable domain types shared by the DB layer, events, and snapshots.
//!
//! These are the shapes the frontend sees (via tauri-specta). Timestamps are
//! milliseconds since the Unix epoch as `f64` (specta can't export `u64`).

use serde::{Deserialize, Serialize};
use specta::Type;
use strum::{EnumString, IntoStaticStr};

/// The pseudo-agent that owns Studio conversations. `@` can't appear in a
/// real agent ID, so it never collides with an agent folder.
pub const STUDIO_AGENT_ID: &str = "@studio";

pub use nandi_protocol::Timestamp;

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, EnumString, IntoStaticStr,
)]
#[serde(rename_all = "camelCase")]
#[strum(serialize_all = "snake_case")]
pub enum RunStatus {
    /// Waiting in the agent's queue behind its current turn
    Queued,
    Running,
    AwaitingApproval,
    /// Waiting on the child chats its `delegate_to_agent` calls started.
    /// Not the agent's turn: the agent is free meanwhile, and the run
    /// resumes once every child of the step has ended (`a2a::children`)
    AwaitingChildren,
    Completed,
    Failed,
    Cancelled,
    /// Ended by threshold compaction; a child run continues it
    Compacted,
}

impl RunStatus {
    /// The text stored in the database
    pub fn as_str(self) -> &'static str {
        self.into()
    }

    /// The agent's current turn: running or suspended for approval. A
    /// queued run is neither active nor finished.
    pub fn is_active(self) -> bool {
        matches!(self, RunStatus::Running | RunStatus::AwaitingApproval)
    }

    pub fn is_finished(self) -> bool {
        !self.is_active() && !matches!(self, RunStatus::Queued | RunStatus::AwaitingChildren)
    }
}

/// Who asked for a run.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, EnumString, IntoStaticStr,
)]
#[serde(rename_all = "camelCase")]
#[strum(serialize_all = "snake_case")]
pub enum SourceType {
    User,
    Workflow,
    /// Delegated by another agent (A2A)
    Agent,
    Scheduled,
    // Triggers (see `services::triggers`)
    Cron,
    Calendar,
    File,
    Webhook,
    Device,
    Event,
    /// The email check (`services::email`)
    Email,
    /// The calendar check (`services::workspace`)
    CalendarCheck,
    /// A step of a local Request Nandi does itself
    /// (`services::requests::self_step`); the source ID is the Request's
    Request,
}

impl SourceType {
    /// The text stored in the database
    pub fn as_str(self) -> &'static str {
        self.into()
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, EnumString, IntoStaticStr,
)]
#[serde(rename_all = "camelCase")]
#[strum(serialize_all = "snake_case")]
pub enum ApprovalStatus {
    Pending,
    Approved,
    Rejected,
    /// The run ended (e.g. was cancelled) before a decision
    Expired,
}

impl ApprovalStatus {
    /// The text stored in the database
    pub fn as_str(self) -> &'static str {
        self.into()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ApprovalDecision {
    Approved,
    Rejected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum AttachmentKind {
    File,
    Image,
}

/// A file attached to a user message, stored under `~/.nandi/attachments/`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentInfo {
    pub id: String,
    pub name: String,
    pub kind: AttachmentKind,
    pub size_bytes: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ToolCallStatus {
    Running,
    Done,
}

/// One entry in a conversation, as rendered by the chat UI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ChatMessage {
    #[serde(rename_all = "camelCase")]
    User {
        id: String,
        run_id: Option<String>,
        created_at: Timestamp,
        content: String,
        attachments: Vec<AttachmentInfo>,
        /// Sent to people as asks (`@Sam …`, `@Finance …`), not to an agent
        asked: Vec<PersonAsk>,
    },
    /// Assistant text; grows as `agent://token` chunks arrive
    #[serde(rename_all = "camelCase")]
    Agent {
        id: String,
        run_id: Option<String>,
        created_at: Timestamp,
        content: String,
    },
    #[serde(rename_all = "camelCase")]
    ToolCall {
        id: String,
        run_id: Option<String>,
        created_at: Timestamp,
        tool: String,
        args: serde_json::Value,
        status: ToolCallStatus,
        result: Option<String>,
        is_error: bool,
    },
    /// The message ID is also the approval ID
    #[serde(rename_all = "camelCase")]
    Approval {
        id: String,
        run_id: Option<String>,
        created_at: Timestamp,
        tool: String,
        args: serde_json::Value,
        status: ApprovalStatus,
        /// When it expires if nobody decides
        expires_at: Option<Timestamp>,
    },
    #[serde(rename_all = "camelCase")]
    Error {
        id: String,
        run_id: Option<String>,
        created_at: Timestamp,
        content: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RunSummary {
    pub id: String,
    pub agent_id: String,
    pub conversation_id: String,
    pub status: RunStatus,
    /// The user input that started the run
    pub input: String,
    /// Final agent text (truncated), once completed; the error, once failed
    pub summary: Option<String>,
    pub started_at: Timestamp,
    pub ended_at: Option<Timestamp>,
    /// LLM usage summed over the run's model calls
    pub input_tokens: u32,
    pub output_tokens: u32,
    /// `None` until a model with known pricing is called
    pub cost_usd: Option<f64>,
    /// The latest model call's model, e.g. `deepseek:deepseek-flash`
    pub model: Option<String>,
    pub source_type: SourceType,
    /// The workflow run or delegating agent, if any
    pub source_id: Option<String>,
    /// Human-readable source, e.g. "Daily Report · step 2"
    pub source_label: Option<String>,
    /// Lower runs sooner (see `orchestrator::PRIORITY_*`)
    pub priority: i32,
    /// When the request was queued, if it had to wait
    pub queued_at: Option<Timestamp>,
    /// The run this one continues after threshold compaction
    pub parent_run_id: Option<String>,
    /// The summary this run was started from (compaction)
    pub compaction_summary: Option<String>,
}

/// A run waiting for its agent's current turn to end.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct QueueEntry {
    pub id: String,
    pub agent_id: String,
    pub run_id: String,
    pub source_type: SourceType,
    pub source_id: Option<String>,
    pub source_label: Option<String>,
    pub priority: i32,
    /// The input text
    pub message: String,
    pub attachments: Vec<AttachmentInfo>,
    pub created_at: Timestamp,
    /// 0 = next to run
    pub position: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PendingApproval {
    pub id: String,
    pub agent_id: String,
    pub run_id: String,
    pub conversation_id: String,
    pub tool: String,
    pub args: serde_json::Value,
    pub created_at: Timestamp,
    /// When it expires if nobody decides
    pub expires_at: Option<Timestamp>,
}

/// How long a tool approval waits for a decision before it expires and the
/// run goes on without that call (one hour)
pub const APPROVAL_TTL_MS: i64 = 60 * 60 * 1000;

/// How long an approval of a run asked from a phone waits: a day, so it
/// still waits when the person is home (`own_devices::controls`)
pub const PHONE_APPROVAL_TTL_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum AttentionKind {
    Approval,
    Error,
    /// A workflow waits on a manual step: `agent_name` is the
    /// workflow's name, `run_id` the workflow run
    ManualStep,
}

/// Something a person needs to act on, shown on the dashboard.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AttentionItem {
    /// The approval ID, or the failed run's ID
    pub id: String,
    pub kind: AttentionKind,
    pub agent_id: String,
    pub agent_name: String,
    pub run_id: String,
    /// The chat message to scroll to when opened
    pub message_id: Option<String>,
    pub detail: String,
    pub created_at: Timestamp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ActivityAction {
    Started,
    Completed,
    Failed,
    Cancelled,
    Approved,
    Rejected,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ActivityItem {
    /// Stable per (run, action) so duplicate deltas are harmless
    pub id: String,
    pub agent_id: String,
    pub agent_name: String,
    pub run_id: String,
    pub action: ActivityAction,
    pub subject: String,
    pub created_at: Timestamp,
}

/// A raw persisted event, for the Activity (debug) tab.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RunEventRecord {
    pub id: f64,
    pub run_id: String,
    pub kind: String,
    pub payload: serde_json::Value,
    pub created_at: Timestamp,
}

/// One ask to a person made from a chat (`services::people_ask`): its
/// delegated task carries the status and the answer
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PersonAsk {
    pub task_id: String,
    /// Who it went to, in words
    pub who: String,
    pub instance_id: String,
    /// The group it was asked of, when it went to a group
    #[serde(default)]
    pub group: Option<String>,
}

/// One chat with an agent, as the Nandi home lists it: a new chat
/// (`chat:<id>`) or an agent's long-lived one (`agent:<id>`)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatSummary {
    pub id: String,
    pub agent_id: String,
    /// Empty until its first message names it
    pub title: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    pub last_message: Option<String>,
    /// Where the chat stands, from its runs and approvals (`ChatState`)
    pub state: ChatState,
    /// A child chat's parent: the chat whose `delegate_to_agent` call
    /// started it (`a2a::children`). `None` for the person's own chats
    pub parent_id: Option<String>,
    /// The `delegate_to_agent` calls that gave a child chat work, oldest
    /// first: a chat continued by follow-ups has one per task. Empty for
    /// the person's own chats
    pub call_ids: Vec<String>,
}

/// What a chat is doing, derived from its runs and pending approvals
/// (`db::list_chats`); never stored. Like an agent thread's status in
/// Claude Code or LangGraph: busy, interrupted, error, idle.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, EnumString, IntoStaticStr,
)]
#[serde(rename_all = "camelCase")]
#[strum(serialize_all = "snake_case")]
pub enum ChatState {
    /// A run waits on an approval, or on its child chats
    Waiting,
    /// A run is queued or running
    Working,
    /// The latest run failed
    Failed,
    /// Nothing is going on
    Done,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct StudioConversationSummary {
    pub id: String,
    pub title: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    pub last_message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowSummary {
    pub id: String,
    pub name: String,
    pub definition: serde_json::Value,
    pub created_at: Timestamp,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enum_text_round_trips_in_snake_case() {
        assert_eq!(RunStatus::AwaitingApproval.as_str(), "awaiting_approval");
        assert_eq!(
            "awaiting_approval".parse::<RunStatus>(),
            Ok(RunStatus::AwaitingApproval)
        );
        assert_eq!(SourceType::CalendarCheck.as_str(), "calendar_check");
        assert_eq!(
            "calendar_check".parse::<SourceType>(),
            Ok(SourceType::CalendarCheck)
        );
        assert_eq!(ApprovalStatus::Expired.as_str(), "expired");
        assert_eq!(
            "expired".parse::<ApprovalStatus>(),
            Ok(ApprovalStatus::Expired)
        );
    }

    #[test]
    fn a_run_waiting_on_children_is_neither_the_turn_nor_finished() {
        let waiting = RunStatus::AwaitingChildren;
        assert!(!waiting.is_active() && !waiting.is_finished());
    }

    #[test]
    fn unknown_enum_text_is_an_error_not_a_fallback() {
        assert!("finished".parse::<RunStatus>().is_err());
        assert_eq!(RunStatus::AwaitingChildren.as_str(), "awaiting_children");
        assert!("robot".parse::<SourceType>().is_err());
        assert!("maybe".parse::<ApprovalStatus>().is_err());
    }
}
