-- Migration 018: child chats (`a2a::children`, Nandi 0.3.6).
--
-- A `delegate_to_agent` call to one of this Nandi's own agents starts a
-- child chat: a new conversation for the target agent, its own context.
-- The calling run waits for it as `awaiting_children`, a durable pause
-- like `awaiting_approval`, and resumes with the child's final answer.
--
-- `conversations.parent_id` is the chat the child works for (NULL for the
-- person's own chats). On the outbound `delegations` row of a child,
-- `child_conversation_id` is its chat, and `parent_run_id` (there since
-- Nandi 0.1.0, unused until now) and `parent_call_id` the run and tool
-- call that wait for it. The new columns are NULL for every other
-- delegation. No foreign keys: a parent chat can be deleted and its
-- children stay readable.

ALTER TABLE conversations ADD COLUMN parent_id TEXT;
ALTER TABLE delegations ADD COLUMN child_conversation_id TEXT;
ALTER TABLE delegations ADD COLUMN parent_call_id TEXT;

CREATE INDEX idx_conversations_parent ON conversations(parent_id);
CREATE INDEX idx_delegations_child ON delegations(child_conversation_id);
CREATE INDEX idx_delegations_parent_run ON delegations(parent_run_id);
