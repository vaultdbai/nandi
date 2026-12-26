//! Rebuilds the model's conversation history from persisted messages.
//!
//! Every assistant tool call gets a result message right after it (the API
//! rejects unanswered calls): the tool's output, or a note that the user
//! rejected it or that it never ran. DeepSeek's thinking is replayed via
//! `reasoning`, which it requires once tools are involved.

use std::collections::HashMap;

use crate::db::{role, AssistantMeta, MessageRow, ToolCallMeta, UserMeta};
use crate::llm::{Message, ToolCall};
use crate::model::ApprovalStatus;

/// Long tool output is cut before it goes back to the model. Connectors
/// that can return a lot (a PR's diff) size their answer to fit, so it
/// arrives whole.
pub const MAX_TOOL_RESULT_CHARS: usize = 40_000;

pub const REJECTED_RESULT: &str = "The user rejected this tool call.";
pub const EXPIRED_RESULT: &str = "Not run: the run ended before the user decided.";
pub const NOT_RUN_RESULT: &str = "Not run: the run was cancelled or interrupted.";

fn truncate(text: &str) -> String {
    match text.char_indices().nth(MAX_TOOL_RESULT_CHARS) {
        Some((index, _)) => format!("{}\n[… output truncated]", &text[..index]),
        None => text.to_string(),
    }
}

/// Tool results older than this many assistant turns are trimmed
/// (prompt assembly only; the stored transcript stays whole)
pub const KEEP_FULL_TURNS: usize = 6;
/// Only results longer than this are trimmed
const TRIM_OVER_CHARS: usize = 2_000;
/// How much of a trimmed result the model still reads
const TRIM_HEAD_CHARS: usize = 400;

/// Shortens long tool results from before the last [`KEEP_FULL_TURNS`]
/// assistant turns to their head plus a note. Only content changes: every
/// tool call keeps its result message, so the API pairing holds.
pub fn trim_old_tool_results(history: &mut [Message]) {
    let mut turns = 0;
    let mut cutoff = 0;
    for (index, message) in history.iter().enumerate().rev() {
        if matches!(message, Message::Assistant { .. }) {
            turns += 1;
            if turns == KEEP_FULL_TURNS {
                cutoff = index;
                break;
            }
        }
    }
    for message in &mut history[..cutoff] {
        if let Message::Tool { content, .. } = message {
            let total = content.chars().count();
            if total > TRIM_OVER_CHARS {
                let head: String = content.chars().take(TRIM_HEAD_CHARS).collect();
                let cut = total - TRIM_HEAD_CHARS;
                *content = format!(
                    "{head}\n[… trimmed {cut} chars from an earlier step; call the tool again if you need it]"
                );
            }
        }
    }
}

/// `rows` are a conversation's messages, oldest first; `approvals` maps tool
/// call IDs to their approval status.
/// The line the model reads above a message sent into a working child
/// chat, so the person's words never pass for the parent agent's
pub fn from_note(from: crate::db::MessageFrom) -> &'static str {
    match from {
        crate::db::MessageFrom::Person => {
            "[A message from the person, typed into this chat while you work. It comes from the person, not from the agent that asked you for this work.]"
        }
        crate::db::MessageFrom::ParentAgent => {
            "[New direction from the agent that asked you for this work, sent while you work.]"
        }
    }
}

pub fn build(rows: &[MessageRow], approvals: &HashMap<String, ApprovalStatus>) -> Vec<Message> {
    let results: HashMap<&str, ToolCallMeta> = rows
        .iter()
        .filter(|m| m.role == role::TOOL_CALL)
        .filter_map(|m| {
            Some((
                m.id.as_str(),
                serde_json::from_value(m.metadata.clone()).ok()?,
            ))
        })
        .collect();

    // A window may start mid-exchange; begin at its first user message
    let start = rows
        .iter()
        .position(|m| m.role == role::USER)
        .unwrap_or(rows.len());

    let mut history = Vec::new();
    for row in &rows[start..] {
        match row.role.as_str() {
            role::USER => {
                let meta =
                    serde_json::from_value::<UserMeta>(row.metadata.clone()).unwrap_or_default();
                let attachments = meta.attachments;
                let mut content = match meta.from {
                    Some(from) => format!("{}\n\n{}", from_note(from), row.content),
                    None => row.content.clone(),
                };
                if !meta.asked.is_empty() {
                    let who: Vec<_> = meta.asked.iter().map(|a| a.who.as_str()).collect();
                    content.push_str(&format!(
                        "

[The user sent this to {} as a request, not to you; their answer comes back to this chat.]",
                        who.join(", ")
                    ));
                }
                if !attachments.is_empty() {
                    let names: Vec<_> = attachments.iter().map(|a| a.name.as_str()).collect();
                    content.push_str(&format!(
                        "\n\n[The user attached: {}. Their contents aren't available to you yet.]",
                        names.join(", ")
                    ));
                }
                history.push(Message::User { content });
            }
            role::ASSISTANT => {
                let meta: AssistantMeta =
                    serde_json::from_value(row.metadata.clone()).unwrap_or_default();
                history.push(Message::Assistant {
                    content: row.content.clone(),
                    tool_calls: meta
                        .planned_calls
                        .iter()
                        .map(|call| ToolCall {
                            id: call.id.clone(),
                            name: call.tool.clone(),
                            arguments: call.args.clone(),
                        })
                        .collect(),
                    reasoning: meta.reasoning.clone(),
                });
                for call in &meta.planned_calls {
                    let (content, is_error) = match results.get(call.id.as_str()) {
                        Some(meta) => (
                            truncate(meta.result.as_deref().unwrap_or("(no output)")),
                            meta.is_error,
                        ),
                        None => match approvals.get(&call.id) {
                            Some(ApprovalStatus::Rejected) => (REJECTED_RESULT.to_string(), true),
                            Some(ApprovalStatus::Expired) => (EXPIRED_RESULT.to_string(), true),
                            _ => (NOT_RUN_RESULT.to_string(), true),
                        },
                    };
                    history.push(Message::Tool {
                        tool_call_id: call.id.clone(),
                        name: call.tool.clone(),
                        content,
                        is_error,
                    });
                }
            }
            // Tool results are attached to their call above; approvals and
            // errors are UI-only
            _ => {}
        }
    }
    history
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::PlannedCall;
    use crate::model::{AttachmentInfo, AttachmentKind, ToolCallStatus};
    use serde_json::json;

    fn call(id: &str, tool: &str) -> PlannedCall {
        PlannedCall {
            id: id.into(),
            tool: tool.into(),
            args: json!({}),
            requires_approval: false,
        }
    }

    fn assistant(id: &str, text: &str, calls: Vec<PlannedCall>) -> MessageRow {
        MessageRow::new(
            id,
            "c",
            Some("r"),
            role::ASSISTANT,
            text,
            AssistantMeta {
                step: 0,
                planned_calls: calls,
                reasoning: Some(format!("thinking about {id}")),
                tools_unavailable: None,
            },
        )
    }

    fn tool_result(id: &str, result: &str) -> MessageRow {
        MessageRow::new(
            id,
            "c",
            Some("r"),
            role::TOOL_CALL,
            "",
            ToolCallMeta {
                tool: "list_dir".into(),
                args: json!({}),
                status: ToolCallStatus::Done,
                result: Some(result.into()),
                is_error: false,
            },
        )
    }

    #[test]
    fn trims_only_long_results_older_than_the_last_turns() {
        let long = "x".repeat(5_000);
        let mut rows = vec![MessageRow::new(
            "u1",
            "c",
            Some("r"),
            role::USER,
            long.clone(),
            UserMeta::default(),
        )];
        for i in 0..8 {
            rows.push(assistant(
                &format!("a{i}"),
                "step",
                vec![call(&format!("t{i}"), "list_dir")],
            ));
            let text = if i == 1 { "short" } else { long.as_str() };
            rows.push(tool_result(&format!("t{i}"), text));
        }
        let stored = rows.clone();
        let mut history = build(&rows, &HashMap::new());
        let untrimmed = history.clone();
        trim_old_tool_results(&mut history);
        assert_eq!(rows, stored);
        assert_eq!(history.len(), untrimmed.len());
        let results: Vec<(&str, usize)> = history
            .iter()
            .filter_map(|m| match m {
                Message::Tool {
                    tool_call_id,
                    content,
                    ..
                } => Some((tool_call_id.as_str(), content.chars().count())),
                _ => None,
            })
            .collect();
        // Turns 0 and 1 are older than the last six; t1 is short
        assert!(results[0].1 < 700 && results[0].1 > 400);
        assert_eq!(results[1].1, 5);
        for (_, len) in &results[2..] {
            assert_eq!(*len, 5_000);
        }
        // Pairing and the user message are untouched
        for (a, b) in history.iter().zip(&untrimmed) {
            match (a, b) {
                (Message::User { content: x }, Message::User { content: y }) => assert_eq!(x, y),
                (Message::Assistant { .. }, Message::Assistant { .. }) => {}
                (
                    Message::Tool {
                        tool_call_id: x, ..
                    },
                    Message::Tool {
                        tool_call_id: y, ..
                    },
                ) => assert_eq!(x, y),
                _ => panic!("message order changed"),
            }
        }
        match &history[2] {
            Message::Tool { content, .. } => {
                assert!(content.contains("trimmed 4600 chars from an earlier step"));
            }
            _ => panic!("expected a tool result"),
        }
    }

    #[test]
    fn few_turns_are_never_trimmed() {
        let long = "y".repeat(5_000);
        let rows = vec![
            MessageRow::new("u1", "c", Some("r"), role::USER, "go", UserMeta::default()),
            assistant("a1", "x", vec![call("t1", "list_dir")]),
            tool_result("t1", &long),
        ];
        let mut history = build(&rows, &HashMap::new());
        trim_old_tool_results(&mut history);
        assert!(matches!(&history[2], Message::Tool { content, .. } if content.len() == 5_000));
    }

    #[test]
    fn answers_every_tool_call_in_order() {
        let rows = vec![
            // Left over from before the window: skipped
            tool_result("old", "x"),
            MessageRow::new(
                "u1",
                "c",
                Some("r"),
                role::USER,
                "check",
                UserMeta::default(),
            ),
            assistant(
                "a1",
                "Looking.",
                vec![
                    call("c1", "list_dir"),
                    call("c2", "shell"),
                    call("c3", "shell"),
                ],
            ),
            tool_result("c1", "a.txt"),
            MessageRow::new("ap", "c", Some("r"), role::APPROVAL, "", json!({})),
            assistant("a2", "Done.", vec![]),
        ];
        let approvals = HashMap::from([("c2".to_string(), ApprovalStatus::Rejected)]);

        let history = build(&rows, &approvals);

        assert_eq!(history.len(), 6, "{history:#?}");
        assert!(matches!(&history[0], Message::User { content } if content == "check"));
        assert!(
            matches!(&history[1], Message::Assistant { tool_calls, reasoning, .. }
            if tool_calls.len() == 3 && reasoning.as_deref() == Some("thinking about a1"))
        );
        assert!(
            matches!(&history[2], Message::Tool { content, is_error: false, .. } if content == "a.txt")
        );
        assert!(
            matches!(&history[3], Message::Tool { content, is_error: true, .. } if content == REJECTED_RESULT)
        );
        assert!(matches!(&history[4], Message::Tool { content, .. } if content == NOT_RUN_RESULT));
        assert!(matches!(&history[5], Message::Assistant { content, .. } if content == "Done."));
    }

    #[test]
    fn mentions_attachments_and_truncates_long_output() {
        let user = MessageRow::new(
            "u1",
            "c",
            None,
            role::USER,
            "see file",
            UserMeta {
                asked: Vec::new(),
                attachments: vec![AttachmentInfo {
                    id: "f".into(),
                    name: "brief.pdf".into(),
                    kind: AttachmentKind::File,
                    size_bytes: 10.0,
                }],
                from: None,
            },
        );
        let long = "x".repeat(MAX_TOOL_RESULT_CHARS + 10);
        let rows = vec![
            user,
            assistant("a1", "", vec![call("c1", "list_dir")]),
            tool_result("c1", &long),
        ];

        let history = build(&rows, &HashMap::new());

        assert!(matches!(&history[0], Message::User { content } if content.contains("brief.pdf")));
        assert!(
            matches!(&history[2], Message::Tool { content, .. } if content.ends_with("[… output truncated]"))
        );
    }
}
