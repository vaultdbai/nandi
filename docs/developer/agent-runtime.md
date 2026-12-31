# Agent Runtime

Rust is the source of truth; React mirrors it. The core lives in `src-tauri/src/services/` and is served over both Tauri IPC and HTTP/WebSocket; see [transports.md](./transports.md). Each agent has a long-lived orchestrator task. Agent definitions are files in the gold copy (`~/.nandi/repo`, see [data-model.md](./data-model.md)); runtime state (runs, messages, approvals, queue) lives in SQLite at `~/.nandi/local/state.db`, and the UI rebuilds everything from snapshots plus event deltas. Navigation never affects execution.

```
React (agent-store; listeners registered once at boot)
  ├─ snapshots: get_agent_snapshot · get_dashboard_snapshot · get_conversation · get_run_detail · …
  └─ commands:  send_message · approve_action · cancel_turn ──▶ command (DB txn) ──▶ mpsc
                                                                                        ▼
                                          Orchestrator task per agent (+ "@studio"), app lifetime
                                                       │ executor: abortable child task per run
                                                       ▼
                                 events.rs: write SQLite (one txn) THEN emit agent://* · dashboard://*
```

## Rules

- **No state in React that Rust can't reproduce.** The agent store (`src/store/agent-store.ts`) holds snapshots plus deltas, nothing else. The one exception is the optimistic user message, which uses a client ID that Rust persists before `send_message` returns. If the reply says `queued`, the UI drops it again: Rust writes the message (same ID) when the run starts.
- **Write before emit.** Every `EventBus` method commits its transaction, then emits. A missed event is never lost; the next snapshot has it.
- **Events are idempotent.** Messages are upserted by ID; tokens carry the UTF-16 offset they were appended at. Reducers ignore duplicates and report a gap (→ snapshot reload) instead of guessing.
- **Event names are global** (`agent://token`, not per agent), with `agentId`/`conversationId` in the payload: the frontend registers listeners once and Tauri has no wildcard listeners.
- **Attachments are picked in Rust.** `pick_attachments` opens the dialog and stages files; the webview only holds IDs. Never accept file paths from the webview.
- **Specta field names:** avoid digits in snake_case fields (`failed_last_24h`). Serde and specta camelCase them differently, so the TS type won't match the JSON.
- **Keys are write-only from the UI**, agent IDs are paths (validate with `agents::validate_agent_id`), and agent output is untrusted (`MarkdownContent` renders no HTML or images).
- **An agent loads only when it is needed.** Its folder must hold `agent.md` (`layout::AGENT_FILE`), and creating or publishing one needs a `description` (`Agent::check_new`; loading an older file without one still works). A run's prompt carries that agent's own `agent.md` body and `instructions.md`, and an index of its own playbooks (bodies through `skill_get`). Other agents appear only by `name` and `description` (and what they serve): the ask context's `AgentBrief`, the provider cards of delegation. Never put another agent's body in a prompt. `services/loaded_when_needed_tests.rs` holds it for Nandi.

| ✅ Do                                                           | ❌ Don't                                                     |
| --------------------------------------------------------------- | ------------------------------------------------------------ |
| List other agents as `name: description`                        | Paste another agent's `agent.md` into a prompt "for context" |
| Load a playbook's body when the agent asks for it (`skill_get`) | Inline every playbook body in the system prompt              |

## One turn per agent

Each orchestrator runs one turn at a time. Its `current` field (the run ID of the running or approval-blocked turn) is what blocks a second turn, not the channel. A `SendMessage` that arrives while `current` is set, or while others are already waiting, becomes a `queued` run plus an `agent_queue` row holding its input. Whenever the turn ends (completed, failed, or cancelled), the orchestrator pops the next row (lowest `priority`, then oldest), writes its user message, and starts it. A run suspended for approval is still the current turn, so the queue waits until it's resolved or stopped.

| Source                      | Priority |
| --------------------------- | -------- |
| User (`PRIORITY_USER`)      | 10       |
| Critical workflow step      | 30       |
| Workflow step               | 50       |
| Agent delegation (A2A)      | 60       |
| Scheduled                   | 80       |
| Background (`runs` default) | 100      |

Triggers add `cron` (80), `file` (70), `webhook` (60), `device` (50), and `event` (60) sources by default; see [Triggers](./triggers.md).

- `Approve` and `Cancel` only act on the current turn. `cancel_queued_run` / `reprioritize_queued_run` change the queue; they're orchestrator commands too, so they're ordered with the turns.
- Every enqueue, start, cancel, reprioritize, and turn end emits `agent://queue_changed` `{ agentId, queue, current }` from the same transaction. It carries the whole state, so the latest event wins and the UI needs no polling.
- The queue is in SQLite, so it survives restarts: on startup an orchestrator takes any approval-blocked run as its current turn, then drains the queue in order.
- A run waiting on its child chats (`awaiting_children`) is **not** the current turn: the agent takes its next request meanwhile. When its children end, `ResumeChildren` puts it back as the current turn, at once if the agent is free, else right after the current turn and before the queue (`Orchestrator::resumable`, in memory; `a2a::children::reconcile` resumes it after a restart).
- One turn per agent still holds for children: two child chats for the same agent run one after the other. Per-chat concurrency, with a cap, is a later slice if needed.

## Run state machine

A run is persisted, so it can suspend for approval (even across restarts) and resume:

```
queued ─▶ (agent free) ─▶ running ─▶ plan step (assistant message + planned calls) ─▶ stream text ─▶ each planned call:
  needs approval, none yet ─▶ approval row + message ─▶ awaiting_approval   (suspend; task stays free)
  approved / no approval   ─▶ tool_call ─▶ execute ─▶ tool_result
  rejected / expired       ─▶ skipped
  delegate_to_agent to my own agent ─▶ child chat + its turn ─▶ (after the step's calls) awaiting_children   (suspend; agent free)
no more steps ─▶ completed ─▶ turn_done
approve_action ─▶ resolve txn ─▶ resume     cancel_turn ─▶ abort child, expire approvals ─▶ turn_done(cancelled)
expires_at passed (sweep, every 60 s) ─▶ ExpireApproval ─▶ close as expired ─▶ resume
every child chat of the step ended ─▶ ResumeChildren ─▶ running ─▶ each call reads its child's answer
```

**Child chats** are the LangGraph supervisor pattern ("sub-agents as tools", `interrupt()` and a checkpointer), kept in `state.db` with no second store. See [A2A Delegation › Child Chats](./a2a-delegation.md#child-chats).

| LangGraph                          | Nandi                                                                    |
| ---------------------------------- | ------------------------------------------------------------------------ |
| A sub-agent called as a tool       | `delegate_to_agent`; each call to my own agent is a child chat           |
| The sub-agent's own context        | A new conversation (`child:<call id>`) for the target agent              |
| `interrupt()` and the checkpointer | The run's `awaiting_children` status and its `delegations` rows          |
| `Command(resume=...)`              | `ResumeChildren`; the child's final reply becomes the call's tool result |
| Thread status: busy, interrupted   | Chat state: working, waiting                                             |

Every tool approval gets `expires_at = created + APPROVAL_TTL_MS` (one hour, `model.rs`; v16 backfilled pending ones). `AppState::start` runs `chat::expire_overdue_approvals` once a minute: each overdue approval is sent to its orchestrator as `OrchestratorCommand::ExpireApproval`, which closes it through the same path as a decision (`EventBus::approval_closed`, status `expired`, `agent://approval_resolved`) and resumes the run; the model reads the expiry when it replans. Escalated clarification questions (`delegation_question`) have no `expires_at`: their clarification's deadline governs them. `list_pending_approvals` feeds the Inbox (`src/components/inbox`).

On startup, runs left `running` are marked failed (their step died with the process); runs `awaiting_approval` and `awaiting_children` survive, and each orchestrator re-announces its pending approvals. A child chat whose run was failed that way ends its parent's call with that failure, and a waiting run with nothing open resumes (`a2a::children::reconcile`). A panicking run or orchestrator is logged, the agent is marked `error` in `agent_state`, and the orchestrator restarts (up to 5 times).

## Engine

Runs are planned by a real model by default (`settings.engine` absent or `"llm"`). Each step, `services/orchestrator/llm_step.rs` and `tool_calls.rs`:

1. loads agent.md (+ optional `instructions.md`) for the system prompt and model (`model:` frontmatter; default: the settings default model, `claude:claude-sonnet-5` out of the box). `llm::stream` calls that model when its provider has a key in the keychain, else the first provider with a key (Anthropic, OpenAI, DeepSeek; `llm_keys::usable_model`);
2. for agents, gets the runtime container + MCP session (`services/runtimes.rs`, started on first use; needs Docker and the `nandi-runtime` image) and offers its tools, filtered by `allowed-tools` and its policies (`RepoStore::skill` → `services::policies::narrow`);
3. rebuilds the history from the DB (`services/history.rs`): every tool call is answered (output, "rejected", or "not run"), and DeepSeek `reasoning_content` is replayed (required with tools);
4. streams the reply (`llm::stream`), batching tokens into ~50 ms DB writes + `agent://token` events, then records the planned calls and reasoning on the assistant message;
5. runs the calls (approval-gated per `requires_approval`) and loops. A step with no tool calls completes the run.

Studio uses the same loop with no tools and its own system prompt.

**DeepSeek** (`llm/deepseek.rs`): streamed Chat Completions with `stream_options.include_usage`. 429/500/503 retry twice before any output; 401/402/429 map to user-facing messages. Cost uses DeepSeek's peak/off-peak UTC windows (holidays not modeled) and is written to `~/.nandi/local/logs/llm.log` with token counts.

**Keys**: Settings → Models (`set_llm_api_key`, provider `deepSeek`) stores the key in the OS keychain as `nandi.llm.deepseek`; never in the DB or config.

**Cancel** aborts the run's child task, which drops the in-flight stream and closes the HTTP connection.

**Canned engine**: set `settings.engine` to `"canned"` to replay the `canned_script` setting instead of calling a model (tests use this):

```sql
INSERT INTO settings (key, value) VALUES ('engine', '"canned"')
  ON CONFLICT(key) DO UPDATE SET value = excluded.value;
```

## Turn middleware

Each engine step of a run (one LLM call and its tool calls) is wrapped by a pipeline of `TurnMiddleware`s (`services/orchestrator/middleware.rs`). A "turn" in this API is one step: `TurnContext::turn_number` is the 0-based step index.

```
execute_run: policy = TurnPolicy::from_extra(agent.extra()); pipeline = register_default_middlewares(deps, &policy)
loop:
  run the last step's planned calls  (a call some middleware's allows_tool() rejects gets an error result, no approval)
  last step text-only, no continuation after it ─▶ completed
  refresh TurnContext from the DB (cost, token estimate, tool results, files touched; system_extras cleared)
  pre_turn × N, in order ─▶ Continue | Abort(reason) | PauseForApproval(reason) | ctx.run_id replaced
  engine step (llm_step appends ctx.system_extras to the system prompt)
  post_turn × N, in reverse ─▶ continue_with? append it and loop : (text-only? completed)
```

**Pipeline order** (`register_default_middlewares`): `turn_limit`, `cost_cap`, `token_cap`, `token_budget` (always), `memory` (unless `memory_disabled`), `compaction`, `finish_check` and `verify_on_stop` (when enabled), `plan_first` (when enabled), `read_only` (when declared). See [Run plans](#run-plans). Studio, and agent IDs with no definition, keep only the four built-in limits, since the others work on an agent folder.

**agent.md keys** (unknown frontmatter, read from `Agent::extra()`; an invalid value logs a warning and takes its default):

| Key               | Default                                                                        | Notes                                                       |
| ----------------- | ------------------------------------------------------------------------------ | ----------------------------------------------------------- |
| `middlewares`     | not declared: `verify_on_stop`, `compaction`, `plan_first`, `finish_check`     | `[]` disables them; `[read_only]` is plan mode              |
| `max_turns`       | 50                                                                             | Steps per run (a positive integer)                          |
| `max_cost_usd`    | 5.0                                                                            | Stops once the run's summed `cost_usd` passes it            |
| `max_run_tokens`  | Settings' `budget.run_tokens` (5,000,000)                                      | The run's token cap ([Budget caps](#budget-caps))           |
| `max_tree_tokens` | Settings' `budget.tree_tokens` (10,000,000)                                    | The tree's token cap                                        |
| `compaction`      | `{ trigger_tokens: null, preserve_recent_percent: 30, iterative_merge: true }` | Each key falls back on its own; `null`: window minus buffer |
| `memory_disabled` | false                                                                          |                                                             |

**Decisions.**

- `Abort(reason)`: the run ends `failed` with `reason` as its error message (shown in the chat and as a dashboard attention item), then `agent://turn_aborted` `{ agentId, runId, middleware, reason }` is emitted. The child task returns `Ok`, so the queue moves on as after any finished turn.
- `PauseForApproval(reason)`: the run suspends through the normal approval flow, on a synthetic call (tool `continue_run`, args `{ middleware, reason }`, call ID `pause:<run>:<step>:<middleware>`). Approving resumes the run, and that middleware's pause counts as `Continue` for that step; rejecting ends the run as an abort ("… (not approved)").
- `continue_with` (set in `post_turn`): appended to the run as a **user-role** message (the role the model history replays; `continuation: true` in its metadata), and the loop takes another step instead of completing.
- A middleware that returns `Err` is logged and skipped, so a broken optional middleware never fails a run.

**Context fields.** `accumulated_cost` is the run's `cost_usd`; `token_estimate` is chars / 4 over the run's messages (content, plus metadata for non-user rows); `context_window` comes from the agent's model (`context_window_for`: 128k for DeepSeek, else 200k); `last_tool_results` and `files_touched` are rebuilt from the run's finished tool calls (`files_touched`: the `path` / `file_path` of successful write-like calls). `TurnResult::files_modified` holds the write paths the step _planned_: `post_turn` runs right after the step is planned, before its calls run. The context lives for one `execute_run` call: a run resumed after an approval rebuilds it from the DB, so middleware-private flags such as `verify_fired` reset across a suspension.

**Plan mode** (`read_only`) blocks `write_file`, `edit_file`, `create_file`, `append_file`, `delete_file`, `remove_file`, `move_file`, `rename_file`, `copy_file`, `make_dir`, `apply_patch`, `shell`, and `run_command`, matched after any connector prefix (`filesystem__write_file`). A blocked call is recorded with the error result "Blocked by plan mode (read-only): …" so the model reads why; it's never offered for approval.

**Limits.** `turn_limit` aborts before step `max_turns` (a run takes at most `max_turns` steps; this replaced the old fixed 25-step cap), `cost_cap` once the cost is over `max_cost_usd`, and `token_cap` once the estimate is over the context window (a hard stop; compaction normally starts a child run well before).

### Steering and Stopping Child Chats

`a2a/child_control.rs`. Serves state: the parent's record says who stopped its child, and the person's words are never passed off as the parent agent's.

| Action                         | What happens                                                                                                                                                                                                                                 |
| ------------------------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Stop one (`stop_child_chat`)   | `mark_stopped` ends the child's `delegations` row as cancelled with "Stopped by the person …" (`children::end_stopped`) **before** the run is cancelled, so `settle` later finds no open row. Then `stop::stop_run` cancels it like any stop |
| Stop all (`stop_child_chats`)  | The same for every open child of the run                                                                                                                                                                                                     |
| The header Stop in a child     | `stop::stop_run` marks the row first when the run is in a child chat                                                                                                                                                                         |
| Message (`message_child_chat`) | A user-role row in the child chat, `run_id` the child's live run, metadata `from: person` (`db::MessageFrom`). `history::build` puts `history::from_note` above it, so the next step reads who sent it                                       |

Both record `agent://child_stopped` / `agent://child_messaged` on the child's run and the parent's. A message to a child with no live run is refused.

### Supervising Child Chats

`a2a/supervise.rs`. Offered with `delegate_to_agent` (`llm_step.rs`), run on the host (`tool_calls.rs`).

| Tool              | Who         | Does                                                                                            |
| ----------------- | ----------- | ----------------------------------------------------------------------------------------------- |
| `children_status` | a delegator | Each child chat under the calling chat (`descendant_chats`): state, waits on, last step, tokens |
| `message_child`   | a delegator | `child_control::message_child` with `MessageFrom::ParentAgent`                                  |
| `stop_child`      | a delegator | `child_control::mark_stopped` (parent agent), then `stop::stop_run`                             |
| `runs_list`       | Nandi only  | Every live run: agent, state, waits on, started. Read-only                                      |

- Scope is the calling **chat**, not the run: a run that waits on children frees its agent, so the person's next message in that chat is a new run, and that run supervises the waiting one's children. Another chat is refused.
- A child's approval stays one record (`approvals`), answered by the person from the child chat or the parent's card (`DelegationBlock` passes the child's pending approvals to `ChildChatCard`). `children::watch` hears `agent://approval_request` from a child chat and records `agent://child_needs_approval` on the parent's run, with a continuation note it reads when it goes on. No tool decides an approval.

### Budget caps

`orchestrator/budget.rs`. A token limit per run and per tree (a run and every child chat under it), checked before each model call from the usage runs already record (`runs.input_tokens + output_tokens`). Serves trust: a runaway run can't spend without the person.

| Cap  | Counts                                                                                                              | Set by                                                                   |
| ---- | ------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------ |
| run  | the run and the runs it was compacted from (`parent_run_id` chain)                                                  | agent.md `max_run_tokens`, else `settings.yaml` `budget.run_tokens` (5M) |
| tree | the root (`budget::tree_root`: up through `delegations.child_conversation_id`) and every run under it (`tree_runs`) | agent.md `max_tree_tokens`, else `budget.tree_tokens` (10M)              |

- `drive_run` loads `budget::usage` into `TurnContext::budget` before the `pre_turn`s. `TokenBudgetMiddleware` returns `PauseForApproval` once used ≥ cap + allowed.
- The wait is the normal middleware pause (`continue_run`, call `pause:<run>:<step>:token_budget`), so it is durable, in the Inbox and on the run, and survives a restart. `pause_details` adds `{ scope, used, limit, costUsd, allowTokens }` to its args; `costUsd` is the summed `cost_usd` (null when no price is known: the card then shows tokens only).
- The person answers with `answer_budget_wait(approval_id, allow_tokens)`: a number is written to the approval's `args.allowTokens` (`budget::set_allowance`) and then approved; `null` rejects, so the run ends "… (not approved)". An expired wait ends it too.
- Allowances are read back from the approved waits themselves (`budget::allowed`): one allowance raises that run's cap and its tree's. No table of its own: the approval is the record of who allowed how much.
- Harness runs (`runtime:` other than native) don't pass through the pipeline, so the caps don't cover them yet.

**Compaction seam.** A `pre_turn` that replaces `ctx.run_id` (compaction's child run) makes the child task return `RunEnd::ContinuedIn(new_id)`. The orchestrator moves its current turn to the child run (so the queue keeps waiting and Approve/Cancel target the child) and starts executing it. The middleware must persist the child run as `running` and end the parent itself (e.g. as `compacted`).

### Run plans

A run plans how it does its part, step by step (task-x-run-plans-and-playbooks, step 1). The work plan (a Request's steps) says who does what; the run plan says how one run gets there.

| Piece                  | Where                               | What it does                                                                                                                      |
| ---------------------- | ----------------------------------- | --------------------------------------------------------------------------------------------------------------------------------- |
| Model                  | `services/run_plan/mod.rs`          | `RunPlan`, `RunPlanStep`; parses `plan_set`, applies `plan_update` (one `doing` step at a time), open steps, missing evidence     |
| What changes something | `services/run_plan/classify.rs`     | `effect(tool, args, browser_action)` → none, changes, or risky; `check_call` says why a call may not run. One table test          |
| Store                  | `services/run_plan/store.rs`        | `run_plans(run_id, revision, steps, updated_at)`; `plan_set` adds a revision; a compacted run's child carries the plan on         |
| Tools                  | `services/run_plan/tool.rs`         | `plan_set`, `plan_update`, answered on the host in `run_call`; emits `run://plan_updated` with the whole plan                     |
| Middlewares            | `services/orchestrator/run_plan.rs` | `plan_first` (`blocks_call`) and `finish_check` (`post_turn`), on by default like `verify_on_stop`                                |
| Screenshots            | `services/run_plan/screenshots.rs`  | `browser/<run>/<step>-<n>.png`, linked to the `doing` step; removed after 30 days (startup, then daily); excluded from S3 backups |
| Browser                | `services/pilots/browser.rs`        | `has_open_pages`, `close_pages`; `EventBus::turn_done` closes the agent's pages when a run ends (the profile stays)               |

**Per-call rules.** `TurnMiddleware::blocks_call(&CallCheck)` gets the call's effect, whether it is the browser's screenshot, and the run's plan (read per call, so a `plan_set` earlier in the same step counts). The call gate (`services/orchestrator/call_gate.rs`) checks it right after `allows_tool` and before access grants and approvals, so a refused call is never offered for approval. The model reads the reason in the call's error result.

**The call gate.** `run_call` asks `CallGate::decide` before it runs a planned call. The gate runs the checks in this order and stops at the first that fails: policy (`tools.deny`), middleware (plan mode), the run plan's rules, access grants, a proposed playbook, then the approval (which must be for the call's tool). It answers `Run` (with the allowed connectors and the plan check), `Refuse(reason)` (recorded as the call's error result), `Wait` (a person was asked) or `Declined` (the approval was rejected or expired: nothing is recorded, the model is told when it plans again). Whether a call needs approval is still decided when the model plans it and stored with the step. The checks are a `CallChecks` trait, so the gate's order is tested by a table in `call_gate.rs`.

| Effect  | Calls                                                                                                    | Rule                                                                     |
| ------- | -------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------ |
| none    | reads, `mail_*`, `work_open`, people tools, `tool_search`, shell, notes and memory writes, browser reads | never refused (a screenshot is refused while a `handover` step is doing) |
| changes | browser clicking and typing, uploads; `work_update`; file writes outside `my-notes/`, `notes/`, `memory` | needs a plan                                                             |
| risky   | browser submit, pay, secret, hand-over                                                                   | needs a `doing` step of kind `submit`, `handover` or `approval`          |
| risky   | `work_start`, `delegate_to_agent`                                                                        | needs a `doing` step of kind `delegate` or `approval`                    |

**Finish check.** When a step would end the run with open steps, a done `screenshot` step without files, or the agent's browser still open, `continue_with` asks it to finish, close the browser and report each step. It fires once per run: `refresh_turn` sets `finish_check_fired` when a user-role message starting with `FINISH_CHECK_LEAD` is in the run, so it holds across an approval's suspension. It is registered before `verify_on_stop`, so its `post_turn` runs after it and joins the two continuations.

**Not applied:** Studio, agents without a definition, runs the email or calendar check started (`execute_run` drops both middlewares; `data_run_allows` leaves the plan tools out), and agents with no tools (no plan tools offered).

**UI.** `RunPlanCard` (`components/agent-console/`) renders a run's plan from `useRunPlan(runId)` (`getRunPlan`, cached forever and replaced by `run://plan_updated` in `lib/agent-sync.ts`). `MessageList` shows the run's last successful `plan_set` call as the card and hides `plan_update` calls (`hiddenPlanCalls` in `run-plan-model.ts`); Run Detail shows it on Overview. Thumbnails come from `getRunScreenshot` (a `data:` URL, only for `browser/<run>/` images).

### Playbooks

An agent's playbooks are skill files next to its `agent.md`: `skills/<name>.md`, each with frontmatter `name` (kebab-case, the file stem), `description` and `when` (one line each), then the steps in Markdown (task-x-run-plans-and-playbooks, step 2). They are gold copy: files written only through the agent repository.

| Piece      | Where                                                                            | What it does                                                                                                                                                              |
| ---------- | -------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Domain     | `services/domain/playbook.rs`                                                    | `Playbook::new` / `from_md` / `to_md`: required fields, name = file stem, body ≤ 900 words, no `model:` or other keys; `check_unique`; `prompt_index`                     |
| Repository | `services/repos/agent_repo.rs`                                                   | `load_playbooks` (broken files come back as problems), `save_playbook` (new, edit or rename; a taken name is refused), `delete_playbook`; installed agents' are read-only |
| Commands   | `repo_agent_playbooks`, `repo_save_agent_playbook`, `repo_delete_agent_playbook` | validate, write, then `commit(EntityKind::Agent, …)`; HTTP `POST /api/rpc/{name}`                                                                                         |
| Run time   | `services/playbooks.rs`                                                          | the index in the prompt ("Your playbooks": name, description, when) and `skill_list` / `skill_get`, answered on the host in `run_call`, read-only                         |
| Proposing  | `services/playbooks.rs`                                                          | `skill_propose`: `gate` (always asks, adds `current`), `check` (domain rules, agent made here), `apply` (after approval: `save_agent_playbook`, which commits)            |
| Built-ins  | `services/builtin_agents.rs`                                                     | Nandi's nine, from `resources/builtin-agents/nandi/skills/`, written once when the agent has no `skills/` folder                                                          |

- **Progressive loading.** Only the index goes into the prompt; a body costs tokens only when the agent calls `skill_get`. Offered with the plan tools: every run with tools except the email and calendar checks, and only when the agent has a valid playbook. Broken files are logged and left out of runs.
- **Never a change.** `skill_list` and `skill_get` are reads for the run plan's classifier (no plan needed).
- **Proposing ("remember how I do this", step 5).** `skill_propose(name, description, when, body, reason)` is offered with the plan tools to an agent made on this computer (`can_propose`: not an installed one), even with no playbooks yet; the prompt's "Your playbooks" section says when to use it. The flow:
  1. `playbooks::gate` runs after every step (both engines): the call always `requires_approval`, and its args get `current` (the playbook of that name, read from the files; the model's own `current` is dropped).
  2. The call gate runs `playbooks::check` before raising the card: the domain rules (`Playbook::new`), a reason, an agent made here, no broken file under that name, never Studio or an email or calendar check run. A refusal is the call's error result; the user sees nothing.
  3. The approval card (`ApprovalRequestCard` → `PlaybookProposalPreview`, rules in `playbook-proposal-model.ts`) shows the name, why, what it covers, when, and the steps folded; with `current` it says "replaces the current one" and shows the old lines and a line diff.
  4. Approved: `playbooks::apply` checks again and writes through `RepoStore::save_agent_playbook` (repository, then `commit`). Rejected: nothing is written.
- **Not a change for the run plan.** The classifier maps `skill_propose` to `Effect::None`: the card is the user's decision and it writes only the agent's own guides, so a chat "remember: …" needs no plan and no `approval` step.
- **From repeated work.** A Nandi self-step whose Request repeats earlier `done` work it also did itself (`recurrence::same_work`: same title or same steps) gets `recurrence::playbook_hint` in its prompt: add `- [ ] Add a playbook "<name>" (from <n> similar tasks)` to `suggestions.md` once, and `skill_propose` only when the user ticks it or says yes. The rest is prose (`agent.md`, `build-a-workflow`).
- **Where it came from.** Not recorded: the frontmatter allows only `name`, `description` and `when`, and the commit doesn't carry an author yet.
- **Seeding.** A built-in agent's playbooks are written when its `skills/` folder is missing, so a playbook the user edits or deletes stays that way. Deleting the last one keeps the empty folder.
- **Watching and fingerprints.** A change under `skills/` maps to its agent (`watcher.rs`), and the agent's fingerprint includes its playbooks, so editing one publishes `repo://agent-updated`.
- **Installs.** A pack or published agent brings `skills/*.md` (no sub-folders, nothing else; `install.rs` `agent_file_allowed`).
- **Tests.** The shipped playbooks parse, stay under 600 words and name only real tools (`builtin_agents.rs`, like the Studio guides' test, sharing `studio::guides::known_names`).
- **UI.** The agent page's Playbooks tab (`AgentPlaybooksTab.tsx`, rules in `playbooks-model.ts`, data from `usePlaybooks`, keyed under `['agent-definition', id]` so file changes refresh it).

## Replay from a step

"Run again from here" on a finished run's step (`services::run_replay`, Verification) starts a new run that copies the first run's record up to that step and goes on live.

- **The copy.** `run_replay::store::copy_until` copies the run's user, assistant and tool-call rows before the step's assistant row into a new chat (`chat:<uuid>`, titled "↻ <ask>"), with the new run's ID. Approval and error rows stay with the first run. Each copy's metadata has `replayCopyOf` (the original row's ID).
- **No tool runs again.** A tool call's ID is also its result row's ID, so copies get their own (`<id>_r<8 chars of the new run ID>`, letters, digits and `_` only) in both the step's `plannedCalls` and the result row. Every copied call is `done`: a call that never ran (rejected, expired, interrupted) gets the result the model saw then (`history::REJECTED_RESULT`, `EXPIRED_RESULT`, `NOT_RUN_RESULT`). `run_call` skips a call whose result row is `done`, so the executor goes straight to the step.
- **Then live.** The step and everything after it run through the normal `drive_run`: call gate, approvals, sandbox, allowed sites. A write or send after the step asks again.
- **What can change.** The person's message after the copy is the changed instruction, or "Go on from here.". From the first step nothing is copied and the first run's ask is sent again, with the instruction after it. A chosen model (`provider:model`, checked with `llm::parse_model`) is read each step by `llm_step` through `run_replay::model_for`.
- **Today's definition.** The replay uses the agent as it is now. `new_definition` is set when its agent.md (or instructions) changed after the first run started (`Agent::updated_at`), and Run detail says so.
- **The link.** `run_replays` (migration 019) is written before the run starts, so the first step already reads the model. `get_replay_links` gives both directions. Run detail shows "Replayed from run X, step N" and "Replays: …" (`ReplayLinks.tsx`), and the Timeline's agent steps get **Run again from here** (`RunTimeline.tsx`, `ReplayDialog.tsx`, rules in `run-replay-model.ts`).
- **Not replayed.** Ask's chats, agents on a harness runtime, runs that compaction continued, and runs not finished (`completed`, `failed`, `cancelled` only). Earlier turns of the first run's chat are not copied: the replay sees only that run's record.
- **Tests.** `run_replay/tests.rs`: the copy matches the record, no earlier tool runs again, a changed instruction and another model reach the model call, the link is recorded both ways, a tool after the step asks for approval again. The upgrade test is `a_0_3_5_database_has_no_replays_yet_and_keeps_every_run`.

## Schema

`conversations`, `messages` (+ `run_id`), `runs` (+ summed LLM usage: `input_tokens`, `output_tokens`, `cost_usd`, `model`; + source: `source_type`, `source_id`, `source_label`, `priority`, `queued_at`, `queue_position`), `agent_queue` (waiting runs and their input), `run_events` (every non-token event, for the Activity tab and run detail), `approvals` (+ `message_id`, `tool_call_id`), `workflows`, `workflow_runs`, `settings`, `agent_state`. JSON columns are `TEXT`: a column declared `JSON` gets NUMERIC affinity and would coerce values like `"123"`.

Each agent has one conversation, `agent:<id>`. Studio conversations belong to the pseudo-agent `@studio`. A child chat is `child:<tool call id>`, with `conversations.parent_id` set to the chat that started it (migration 018, [data-model.md](./data-model.md#state-database-migrations)). A trigger's runs are in `trigger:<trigger id>` and a workflow run's steps in `workflow:<workflow run id>:<agent id>` (`db::is_automation_chat`): not chats (no chat-only tools, never in the person's chat history), listed on the Nandi home by the trigger's or workflow's name and read-only. Email and calendar checks use `email:<check id>` and `calendar:<check id>`.

## Frontend

- `src/lib/agent-sync.ts`: subscribes via `client.subscribe()` (IPC or WebSocket), then loads snapshots. Events for a conversation that is mid-load are buffered and replayed on top of the snapshot. Dashboard aggregates are refreshed from the DB when a run starts or ends.
- `src/lib/store-reducers.ts`: pure, idempotent reducers (unit-tested).
- `src/lib/agent-actions.ts`: user actions (`sendAgentMessage`, `decideApproval`, `cancelTurn`, `cancelQueuedRun`, `reprioritizeQueuedRun`, Studio).
- `src/components/agent-console/TurnQueue.tsx`: the strip above an agent's chat (current turn, "+N queued") and the queue panel. Dragging a row calls `priorityForMove` (`src/lib/queue-order.ts`) and reprioritizes.
- Selectors: `useAgent`, `useMessages`, `useCurrentRun`, `useCurrentTurn`, `useAgentQueue`, `usePendingApprovals`, `useDashboard`, `useConversation`, `useStudioConversations`.

## Container (for the LLM engine)

Image: pulled from GitHub's container registry, or built here (`docker build -t ghcr.io/vaultdbai/nandi-runtime:sandbox-7 runtimes/nandi-runtime`); see [Harness Container › Get the images](./harness-container.md#get-the-images). The agent folder mounts read-only at `/agent/skill` and `~/.nandi/local/work/<id>` read-write at `/agent/workdir`. Hardening: the agent user set by the app (`runtime::AgentUser`, below), read-only root filesystem (tmpfs `/tmp` and `/home/agent`), `cap_drop: ALL`, `no-new-privileges`, memory/PID limits, an image labelled `org.nandi.sandbox` at `runtime::SANDBOX_VERSION` or later, only the internal `nandi-agents` network and no published ports. The host runs the tool server per session with `docker exec -i <container> python /opt/nandi/app.py --stdio` (`mcp_client.rs`); the container's own process just idles. The sandbox suite (`pnpm run test:sandbox`, `src-tauri/src/sandbox_suite.rs`, the CI job `sandbox`) exercises it and the isolation claims against real Docker. Network, AWS, and LLM access go through the host egress proxy; see [Egress Proxy](./egress.md).

**Which uid an agent container runs as** (`runtime::AgentUser`, for the native container and the coding agents' alike). On Docker Desktop (Windows, macOS) it's the images' own user, `1000:1000`: Desktop's file sharing makes bind mounts writable to it. On a Linux engine bind mounts keep the host's ownership, so the container runs as the host user's own uid and gid (read from `/proc/self`), and the workdir and the shared folders the user owns are writable to their agent as to them. We chose this over making the folders writable for uid 1000 when they're created: that would hand the user's folders to whoever is uid 1000 on the machine (often the first human account), or make them world-writable. The home tmpfs is mounted owned by that uid, and `HOME` and `USER` are set, since the image has no passwd entry for it. Nandi running as root keeps 1000 (never root inside). Containers that write nothing of the host's keep the image's user: the egress relay, stdio connectors and tool installs (`runtime::AgentUser::IMAGE`).

**One spec for every container** (`sandbox::SandboxSpec`). The native container, the harness CLIs, stdio connectors, the headless browser, tool installs, the egress relay and the LiteLLM gateway are all described by one `SandboxSpec` and rendered with `to_cli_args()` (`docker run`) or `to_bollard()`. It starts hardened: `--cap-drop=ALL`, `no-new-privileges` and memory, CPU and process limits (`sandbox::Limits`, defaults `DEFAULT_MEMORY_MB`, `DEFAULT_CPU`, 256 processes) are always on; a read-only root, the image user and no network are on unless a caller says otherwise (`writable_root`, `image_user`, `network`). Mounts are `--mount type=bind|volume,...`, never `-v`, and a path with a comma or quote is CSV-quoted so it can't add options. Secrets pass by name only (`env_names`, `-e NAME`).

**Shared folders.** The filesystem connector's config lists folders (`folders: [{id, path, access: read|write}]`). An agent names the ones it gets in agent.md (`connectors: [{id: filesystem, folders: [docs, {id: reports, access: read}]}]`), and can narrow access but never widen it. Without `folders` it gets none, so a folder added later is never given to an agent silently. Its policies may then drop a folder or make it read-only (`services::policies`). The same set reaches the agent three ways, all from `connectors::agent_folders` / `folders::granted`: the connector's tools (`call_tool_for` gets the agent's item; paths are `<folder>/<path>`), bind mounts at `/agent/folders/<id>` (`:ro` unless write) in the native container and in CLI runtime containers (`adapter::Placement.folders`), and a line per folder in the system prompt (`folders::prompt`; native agents get `folders::tools_prompt`, which gives each tool its path form). The container's `read_file`, `write_file` and `list_dir` (`runtimes/nandi-runtime/app.py`) take a path relative to `/agent/workdir` or one inside `/agent/folders/<id>` (realpath must stay in that mount; a write to a read-only mount says "<id> is shared read-only with this agent"); anything else is refused with a message naming both roots and the mounted folders. The connector accepts the container form `/agent/folders/<id>/…` as the same folder, and refuses `/agent/workdir/…` with the tools to use. Folder IDs that aren't on the list fail `nandi_check_artifact` and `set_agent_connectors`.

**Text-only fallback.** If the container can't start when a run needs tools, the step runs text-only (no tools offered, and the system prompt says so) and the core emits `agent://warning` `{ agentId, message: "Tool execution unavailable: …" }`. The UI shows it as a banner until it's dismissed or the container is running. Warnings aren't recorded. See [Transports](./transports.md).

**Status reconciliation.** Container status is held in memory by `AgentRuntimes`. A container stopped outside Nandi (`docker stop`, a crash) is detected by `AgentRuntimes::reconcile`, which inspects it via Bollard on every `get_agent_snapshot` and from a background loop every 15s while any container is `running`. The loop exits when none are, so an idle app doesn't poll. On a mismatch the session is dropped, the status becomes `idle`, and `agent://agents_changed` is emitted; the next tool call starts a fresh container.

**Idle containers and the list.** Nothing a person left alone keeps running. `AgentRuntimes` notes each agent's last tool call and, from the 15 s reconciler loop, stops a container idle for `RUNTIME_IDLE_LIMIT` (30 min, `should_stop_runtime`) unless the agent has a run or approval pending (`db::active_runs`), a call in flight (a step holds the `Arc<ToolRuntime>`), an open port (`agent_ports::mappings`) or a browser window open; the next call starts it again. The headless browser's server stops after the same idle time (`browser::should_stop_server`; the profile is a bind mount, so Chrome restarts with its sign-ins). At app exit `AppState::shutdown` stops agent runtimes (their port relays go with them) and browsers, bounded to 4 s so quitting never waits long. At startup `services::containers::sweep_leftovers` removes this home's `nandi-agent-*`, `nandi-port-*`, `nandi-browser-*` and `nandi-tools-install-*` leftovers (by label and instance tag, `containers::classify`; never one created in the last 2 minutes), but does nothing while a run or harness session is live and skips agents that have a runtime or open window; never the egress relay, the gateway or connectors. Settings › This computer › Running containers (`list_containers`, `stop_container`, `stop_idle_containers`, `services/containers.rs`) lists them and stops one by ID, refusing anything that is not this home's Nandi container and the relay and gateway (information rows).

## Testing

- `cargo test`: DB queries, write-before-emit, and the full state machine (suspend/approve/reject/cancel/restart/Studio) with a recording event sink.
- `pnpm exec vitest run`: reducers, sync buffering and resync, optimistic send, and shell flows driven by mock events (`src/test/mock-events.ts`).
