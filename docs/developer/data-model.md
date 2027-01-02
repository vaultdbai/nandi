# Data Model: Gold Copy and Projection

Files in the user's git repo are the **single source of truth** for everything definitional. SQLite holds a **projection** of those files (a materialized, queryable view) plus runtime data that only exists locally. Delete `state.db` and Nandi rebuilds the projection from the files; nothing definitional is lost.

```
~/.nandi/repo/  (gold copy, git)     ──read──▶  AgentRepo (memory)  ──project──▶  SQLite (projection)
       ▲                                           ▲
       └── repositories write ◀── commands         └── file watcher reloads on edit / git pull
```

See [domain-model.md](./domain-model.md) for the types.

On every start, `services::migration::bootstrap` opens `~/.nandi/repo`, or creates it as a git repo on `main`, writes whatever it lacks of `.nandi/settings.yaml` (keyring references only), `.gitignore` and `.nandi/manifest.yaml`, and gives a new repo the commit "Initialize Nandi repo".

## What Lives Where

| Data                                                                                                       | Where                                                 | In git | Rebuildable               |
| ---------------------------------------------------------------------------------------------------------- | ----------------------------------------------------- | ------ | ------------------------- |
| Agents (`agent.md`, `instructions.md`)                                                                     | `~/.nandi/repo/.nandi/agents/<id>/`                   | ✅     | source                    |
| Agent playbooks                                                                                            | `~/.nandi/repo/.nandi/agents/<id>/skills/<name>.md`   | ✅     | source                    |
| Agent-scoped workflows                                                                                     | `~/.nandi/repo/.nandi/agents/<id>/workflows/<w>.yaml` | ✅     | source                    |
| Global workflows                                                                                           | `~/.nandi/repo/.nandi/workflows/<w>.yaml`             | ✅     | source                    |
| Triggers                                                                                                   | `~/.nandi/repo/.nandi/triggers/<t>.yaml`              | ✅     | source                    |
| Portable settings (theme, language, default model, provider pins, token limits)                            | `~/.nandi/repo/.nandi/settings.yaml`                  | ✅     | source                    |
| Connector declarations                                                                                     | `~/.nandi/repo/.nandi/connectors.yaml`                | ✅     | source                    |
| Groups I'm in: each group's signed policy and members ([groups](./groups.md))                              | `~/.nandi/repo/.nandi/groups/<group-id>.md`           | ✅     | refreshed from the relay  |
| My access level per group                                                                                  | `~/.nandi/repo/.nandi/groups/access.yaml`             | ✅     | source                    |
| Every Inbox decision: who, what, why, and the chat it came from                                            | `~/.nandi/repo/.nandi/decisions/<yyyy-mm>.md`         | ✅     | source (append-only)      |
| Repo format version, owner                                                                                 | `~/.nandi/repo/.nandi/manifest.yaml`                  | ✅     | source                    |
| Marketplace installs (read-only until forked)                                                              | `~/.nandi/repo/.nandi/agents/marketplace/…`           | ✅     | source                    |
| What was installed from where                                                                              | `~/.nandi/repo/.nandi/installed.yaml`                 | ✅     | source                    |
| Nandi's shipped files as last written, and Keep mine choices ([updates](#updates-to-nandis-shipped-files)) | `~/.nandi/repo/.nandi/shipped.yaml`                   | ✅     | source                    |
| Registry index cache, fetch scratch repos                                                                  | `~/.nandi/local/cache/`                               | ❌     | ✅ re-fetched             |
| Projection (`agents`, `workflows`, `triggers`, …)                                                          | `~/.nandi/local/state.db`                             | ❌     | ✅ `nandi rebuild`        |
| Tasks the relay held for my approval by a group's policy                                                   | `state.db` → `group_holds`                            | ❌     | ❌ runtime history        |
| Runs, messages, approvals, queue, fires, workflow runs                                                     | `~/.nandi/local/state.db`                             | ❌     | ❌ runtime history        |
| Run events and approval decisions, kept beyond `state.db` ([run trail](#run-trail))                        | `~/.nandi/local/run-trail.jsonl`                      | ❌     | source (append-only)      |
| Inbox Ask chats (`inbox:<kind>:<id>`, `intake:<id>`): their messages                                       | `state.db` → `conversations`, `messages`              | ❌     | ❌ stays on this computer |
| Engine choice, canned script                                                                               | `state.db` → `local_settings`                         | ❌     | ❌ machine-local          |
| First-run step reached (`onboarding.step`), per Nandi home                                                 | `state.db` → `local_settings`                         | ❌     | ❌ machine-local          |
| Start Docker when Nandi opens (`machine.start_docker_on_open`)                                             | `state.db` → `local_settings`                         | ❌     | ❌ machine-local          |
| Dismissed hints (Get started, backup nudge)                                                                | webview `localStorage` (`lib/dismissals.ts`)          | ❌     | ❌ hint comes back        |
| Audit logs (llm, egress, triggers)                                                                         | `~/.nandi/local/logs/`                                | ❌     | ❌                        |
| Agent workdirs                                                                                             | `~/.nandi/local/work/<id>/`                           | ❌     | ephemeral                 |
| Secrets (LLM/AWS keys, trigger secrets, remote credential)                                                 | OS keyring                                            | ❌     | ❌                        |
| Deleted agents, replaced repos                                                                             | `~/.nandi/trash/`                                     | ❌     | —                         |

**A chat's state is derived, not stored.** `conversations` has no status column. `db::list_chats` computes `ChatSummary.state` (`waiting`, `working`, `failed`, `done`) in its one query from `runs` and `approvals`: a live run (`queued`, `running`, `awaiting_approval`, `awaiting_children`) makes the chat working, or waiting when the run is awaiting approval or its child chats, or has a pending approval; with no live run, the latest run (by `started_at`) failing makes it failed; anything else is done. `runs` has no index on `conversation_id`, so the query reads it twice (a window function for the latest run, the status index for live runs) rather than once per chat. If chat lists grow slow, add a numbered migration with an index on `runs(conversation_id, started_at)` and an upgrade test.

The audit logs in `~/.nandi/local/logs/` (`llm`, `egress`, `triggers`, `pilots`, `connectors`) are plain JSONL written only through `audit::append`. Each line carries `prev_sha256`, the SHA-256 of the line before it (zeros for the first), and each append is fsynced. `audit::chain::verify` finds the first line that doesn't follow the one before it (an edited, removed or moved line). A failed write is counted against its log; the Logs view shows "Audit degraded" for lost entries or a broken chain (`get_audit_health`).

Nandi 0.1.0 wrote these logs without the chain. At start (`audit::set_aside_unchained_logs`), and before the first write to any log in a session, a log whose first line has no `prev_sha256` is renamed to `<name>.pre-chain.log` (`llm.log` becomes `llm.pre-chain.log`) and a new chain starts in its place. An existing `.pre-chain.log` is never overwritten. `verify` then reports `ChainCheck::BeforeTheChain { lines, older, file }`, not `Broken`, and Settings › Logs shows a calm "Older entries kept" note instead of "Audit degraded". The older entries are kept but nothing vouches for them.

## Run Trail

`run_events` and approval decisions are the audit-relevant part of `state.db`. They survive a `state.db` reset (owner decision 5, 2026-11-14): `services::run_trail` appends each one to `~/.nandi/local/run-trail.jsonl` as its transaction commits.

- **One file, a `record` field per line**: `run_event` (the `run_events` row, with its ID) or `approval_decision` (the whole `approvals` row as it closed: approved, rejected or expired, with `decided_by` and `resolved_at`). One file keeps both in the order they happened, with one chain to check.
- **Same chain as the audit logs**: each line carries `prev_sha256`, written through `audit::append_all_blocking`.
- **Written only by `EventBus`.** A bus transaction stages the entries in its `Outbox` and appends them right after `tx.commit()`, before it returns: one fsync per commit, nothing for a failed one. Streamed tokens record no run event, so token batches never touch the file. Writers outside the bus go through it (`EventBus::add_continuation`, `EventBus::close_approvals`).
- **SQLite stays the queryable copy.** At start, when `run_events` and `approvals` are both empty (a new `state.db`), `RunTrail::restore` puts the rows back in one transaction, the way the gold copy rebuilds the definitions. A database that has rows is never touched.
- **A broken trail is reported, never skipped silently.** Restore puts back every line it can read. A broken chain (`audit::verify`) and unreadable lines are in its `Restored` report and logged as errors. Settings › Logs also shows "Run trail degraded" on every tab for a broken chain or entries that failed to write this session (`RunTrail::health`, `get_run_trail_health`), the same alert as the audit logs.

```rust
// ❌ BAD: a run event written beside the bus never reaches the trail
db.call(move |conn| db::insert_run_event(conn, &run_id, kind, &payload)).await?;

// ✅ GOOD: through the bus; the trail gets it when the transaction commits
bus.record(&run_id, event).await?;
```

The repo's `.gitignore` (written by the bootstrap) keeps `.nandi/local/`, `*.db*`, `*.log`, `work/`, and Nandi's atomic-write temp files out of commits.

## Decisions

Every decision is appended to `.nandi/decisions/<yyyy-mm>.md`, the one record of them: a person's, on an Inbox item from its button or its Ask chat ([interaction-layer](./interaction-layer.md#inbox-ask-chats)), on an access request or a connector grant; an auto-approve rule's or the groups' (work they let through); and every call a policy refused. The owner decided this on 2026-11-08 (the record of who decided what, and why, belongs to the company's gold copy; the chats stay local) and on 2026-11-09 folded the old `decisions.log` into it. The file is written only by `repos::decision_repo` (atomic, staged like every gold-copy file, never projected), from `services::inbox::audit::record` (a person; **Decided by** is the local user's name) or `record_in` (a rule or policy, named in `Decided::by`: `auto-approve rule (mail from chase.com)`, `group policies`, `policy no-shell`), which each decision service calls once after the decision took effect (`chat::approve_action`, `workflows::approve_workflow_step`, `gateway::decide_gateway_hold`, `close_gateway_assignment`, `manual_steps::complete_manual_step`, `clarification::respond_to_clarification`, `trust_requests::respond_trust_request`, `returns::dismiss_request_return`, `requests::retry_task`, `work::dismiss_work`, `intake::approve_as` and `dismiss`, `intake::gate_task` (a rule's or the groups' approval), `reassign::reassign_task`, `policies::record_refused` (a tool, pilot or browser control a policy refused; kind `policy`), `access::decide` (a connector a policy forbids), `grants::record` (kind `connectorGrant`, `granted` or `removed`)). A chat decision runs inside `audit::in_chat`, which adds the conversation ID and the confirmed note. The entry format is `domain::decision` (pure):

```markdown
# Decisions, 2026-11

…

## 2026-11-08 14:32:05 UTC · gatewayHold

- **Decided by:** Dev Chechi
- **Item:** gatewayHold `task-123` (Sam Lee, ask-me: Can you send the Q3 numbers?)
- **Decision:** declined
- **Reason:** Not before the board meeting
- **Chat:** `inbox:gatewayHold:task-123`
```

A note's later lines are indented under its field, so it can't start a heading or a field of its own. Writing is best effort: the decision already happened, so a failure is logged. An approval that expired isn't a decision (nobody made one): it stays on the approval row and in the run's history. What stays out of the file on purpose: per-call usage logs (`connectors.log`, `egress.log`, `pilots.log`, `llm.log`), which say what was used, not who allowed it.

**Reading them back.** `domain::decision::parse_month` turns a month file into `DecisionRecord`s
(`at`, `kind`, `itemId`, `itemLabel`, `decision`, `decidedBy`, `reason?`, `chatId?`), the inverse of
`DecisionEntry::render`. It is tolerant of hand edits: text outside entries is ignored, an entry that has no
readable time, item or decision is skipped and logged (`repos::decision_repo::entries`), and the rest are returned.
`months()` lists the `<yyyy-mm>.md` files, newest first. The Decisions page (Inbox › Decisions) is the reader;
`DecisionFilter` (kind, decision word, text in the item or reason) is applied in `domain::decision::select`.

## Projected vs Runtime Tables

| Table                                                       | Kind       | Written by                  |
| ----------------------------------------------------------- | ---------- | --------------------------- |
| `agents`, `workflows`, `triggers`, `settings`, `connectors` | projection | `services::projection` only |
| `sync_state` (kind, id, source path, file hash)             | projection | `services::projection` only |
| everything else (`runs`, `trigger_state`, …)                | runtime    | the services that own them  |

Every projected row has `source_path` (the file it came from) and `projection_version`. Runtime tables never reference projected rows with cascading foreign keys: a rebuild must not delete run history (so `workflow_runs` has no cascading key to `workflows`).

```rust
// ❌ BAD: writing a definition straight into SQLite — the next rebuild erases it
conn.execute("UPDATE agents SET name = ?1 WHERE id = ?2", params![name, id])?;

// ✅ GOOD: domain validates → repository writes the file → commit projects and publishes
let mut agent = store.agent(id)?;
agent.update_profile(name, description)?;
store.repos().agents.save(&agent)?;
store.commit(EntityKind::Agent, id)?;
```

## Keeping the Projection in Step

| When                                                          | What happens                                                                                                                                                                                                                                                                                                                                                                                                                    |
| ------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| App start                                                     | `RepoStore::load` reads every file. Empty projection or a different `PROJECTION_VERSION` → full rebuild; otherwise only entities whose file hash differs from `sync_state` (drift while the app was closed) are re-projected, and rows whose file is gone are dropped.                                                                                                                                                          |
| A command changes something                                   | Repository writes the file atomically and stages it → `RepoStore::commit` reloads it, updates the aggregate and projection in one transaction, publishes `repo://<kind>-<action>`.                                                                                                                                                                                                                                              |
| A file changes outside Nandi                                  | The watcher (500 ms debounce) reloads it the same way, `changed_by: "watcher"`. An invalid file emits `repo://validation_failed` and the last good version stays live, in memory and in SQLite. Policies (`.nandi/policies/`) aren't projected: runs read them from disk, so the watcher only checks a changed one and emits `repo://file_changed` (`kind: policy`); a broken one blocks the agents it may cover (fail closed). |
| `git pull` / Restore from remote                              | Files change on disk; the watcher picks them up, and the sync re-scans everything with `changed_by: "git"`. Every change also reaches the screens as `live://changed`, with who made it (see [Live UI](./live-ui.md)).                                                                                                                                                                                                          |
| `nandi rebuild`, `POST /api/rpc/repo_rebuild`, `repo_rebuild` | Wipes the projection and rebuilds it. Refuses while a file is invalid unless `force` (which skips invalid files). Runtime tables are untouched.                                                                                                                                                                                                                                                                                 |

Bump `PROJECTION_VERSION` (`services/projection.rs`) whenever the shape of a projected row changes: every install then rebuilds on its next start.

## Schema Changes

The owner set these rules on 2026-11-14 (decision 5) and on 2026-11-15: `state.db` upgrades in place.

| What changes                               | What to do                                                                                                                                                                                                |
| ------------------------------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Config and definitions (the gold copy)     | Add a format upgrade step for that kind of file ([File Format Versions](#file-format-versions)), change the domain, and bump `PROJECTION_VERSION` so the projection rebuilds from the files               |
| A projected table                          | A migration, like any table, and bump `PROJECTION_VERSION`                                                                                                                                                |
| Any table in `state.db`                    | Add the next numbered migration ([State Database Migrations](#state-database-migrations)). The run trail still restores `run_events` and approval decisions into a new database ([Run Trail](#run-trail)) |
| A serde shape, a name, an env var, a route | No serde aliases, old-name fallbacks or shims. When renaming, just change it                                                                                                                              |

```rust
// ❌ BAD: an alias that keeps an old name alive
#[serde(alias = "agentName")]
pub display_name: String,

// ✅ GOOD: rename it everywhere; config and definitions rebuild from the gold copy
pub display_name: String,
```

### State Database Migrations

`state.db` is versioned by numbered, forward-only migrations in `src-tauri/src/db/migrations/`, embedded in the app (`db::migrations`). `PRAGMA user_version` holds the number of the last one applied.

The numbers follow what released builds stamped. Nandi 0.1.0 wrote version 2, so its schema is `002_nandi_0_1_0.sql`, word for word from the tag. `006_since_0_1_0.sql` takes it to Nandi 0.2.0's schema, `007_run_retries.sql` adds `runs.retry_of` and `runs.attempt` ([triggers.md](./triggers.md#when-a-run-fails-or-a-time-is-missed)), and `008_todos.sql` adds the to-do columns to `gateway_assignments` ([todos.md](./todos.md)): `kind` (`do` for every existing row), `source`, `source_ref` (unique per source), `related_ref`, `run_id`, `assigned_agent`. `009_retro.sql` adds `retro_proposals`, the weekly retro's proposals and their commits ([triggers.md](./triggers.md#the-weekly-retro)). `010_own_devices.sql` adds `own_devices`, the person's paired phones: name, confirmed keys, the PIN's Argon2id hash, the lockout and the replay cursor ([own-devices.md](./own-devices.md)). `011_agent_md.sql` names an agent's file `agent.md` in the retro's proposals: `target` `skill` becomes `agent`, and a `path` ending in `/skill.md` (not a playbook) ends in `/agent.md`. `012_lock_box.sql` adds `lock_box_keys`, the Lock box's rules and last use per key, never a value ([lock-box.md](./lock-box.md)). `016_lock_box_vault.sql` adds the Lock box's own lock: `lock_box_vault`, one row once the box is set up (the Argon2id cost and the box key wrapped by the password and by the recovery phrase, never a key in plain form), `lock_box_passwords`, each password's site and sealed username, and `lock_box_sign_ins`, the browser sign-ins always allowed per agent and site ([lock-box.md](./lock-box.md#the-boxs-own-lock)). `017_tracker_grants.sql` adds `browser_tracker_grants`, the trackers an agent's browser may always reach, one row per agent and exact host (`services::pilots::trackers`). `018_child_chats.sql` adds child chats ([a2a-delegation.md](./a2a-delegation.md#child-chats)): `conversations.parent_id` (the chat a child works for) and, on `delegations`, `child_conversation_id` and `parent_call_id` (with the `parent_run_id` column 0.1.0 already had, unused until now), all NULL for existing rows, and their indexes. No foreign keys, so a deleted parent chat leaves its children readable. `019_run_replays.sql` adds `run_replays`, one row per replay of a run from a step ([agent-runtime.md](./agent-runtime.md#replay-from-a-step)): the new run, the run it replays, the step, the model and instruction chosen, and whether the agent changed since. Versions 1 and 3 to 5 were written only by development builds and have no migration.

| When the app opens `state.db` and finds    | What happens                                                                                                                                           |
| ------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Version 0 (a new, empty file)              | Every migration runs, from `002_nandi_0_1_0.sql`. No copy is kept                                                                                      |
| An older released version (2, Nandi 0.1.0) | After a WAL checkpoint, the file is copied to `state.db.bak-v<old>`. The missing migrations run in order in **one** transaction                        |
| The latest version                         | Nothing                                                                                                                                                |
| A version no migration ends at (1, 3 to 5) | Refused untouched: "… written by a development build of Nandi that was never released … Reset your dev data: …"                                        |
| A newer version                            | Refused untouched: "The local database was written by a newer version of Nandi … Install the newer Nandi again to open it."                            |
| A migration fails                          | Everything rolls back, the database stays at its old version, and the app stops with a calm error naming the copy. Agents and workflows aren't touched |

A fresh database runs the same chain as an upgraded one, so their schemas are always the same (`a_fresh_database_and_an_upgraded_one_have_the_same_schema`). Foreign keys are off while the migrations run and every key is checked before the commit. `db::standing` tells these cases apart, for `upgrade` and for `nandi verify`.

**From 0.1.0 (`006`):** every row the person owns is kept, with `chief-of-staff` renamed to `nandi` in every agent ID column (conversations of Inbox and intake threads included) and RequestSource `chiefOfStaff` renamed to `nandi`. A table keyed by agent that already has a `nandi` row keeps it. The tables of removed features (teams and rosters, capability registries, circuit breakers) and three unread columns are dropped. The projection and the capability index are emptied: the next start rebuilds them from the gold copy, after the gold copy upgrade has moved the agent's folder. `migrations/fixtures/v0_1_0_rows.sql` holds a 0.1.0 database's rows; `a_0_1_0_database_upgrades_row_by_row` checks each one.

**Adding a migration:**

1. Add `src-tauri/src/db/migrations/NNN_<what>.sql`, the next number after the last migration, three digits. Write plain SQL: `ALTER TABLE … ADD COLUMN`, or SQLite's 12-step table rebuild (create `<table>_new`, copy, drop, rename, recreate indexes) for anything `ALTER TABLE` can't do.
2. Append `migration!(NNN, "NNN_<what>.sql")` to `MIGRATIONS` in `db/migrations.rs`. `SCHEMA_VERSION` follows.
3. Append its SHA-256 to `SHIPPED` in `db/migrations_tests.rs`.
4. If the migration moves or reshapes data, add rows for it to `migrations/fixtures/v0_1_0_rows.sql` (or a fixture of its own) and a check like `a_0_1_0_database_upgrades_row_by_row`.
5. If it changes a projected table, bump `PROJECTION_VERSION` too.

| ✅ Do                                          | ❌ Don't                                                          |
| ---------------------------------------------- | ----------------------------------------------------------------- |
| Add `010_runs_label.sql`                       | Edit `009_retro.sql` (the checksum test fails)                    |
| Copy rows forward when rebuilding a table      | Drop a table and let a rebuild fill it (runtime rows are history) |
| Keep each migration small and about one change | Read or write the gold copy from a migration                      |

### File Format Versions

Each kind of definition file has a format version (`services::repos::formats`), in its top-level `format_version` key. A file without one is at format 1. Agents are at format 3 (format 2: `aws.mode: sts` became `keys`, step `aws_mode_sts_to_keys`; format 3: the container's own tools left `requires_approval`, step `sandbox_tools_run_without_asking`, because approvals follow what crosses the sandbox and older files listed them only for the old default; every saved `agent.md` carries `format_version: 3`, and the agent type drops the key so a raw read and save never doubles it). Every other kind is at format 1, so those files carry no key yet.

| Kind              | `FileFormat` | Where the version sits              |
| ----------------- | ------------ | ----------------------------------- |
| An agent          | `AGENT`      | `agent.md` frontmatter              |
| A workflow        | `WORKFLOW`   | the `.yaml`, global or agent-scoped |
| A trigger         | `TRIGGER`    | the `.yaml`                         |
| `settings.yaml`   | `SETTINGS`   | the file                            |
| `connectors.yaml` | `CONNECTORS` | the file                            |

| When                         | What happens                                                                                                                                                                                                    |
| ---------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| App start, before the load   | `repo_bootstrap::upgrade_formats` writes every older file back at the current format (key first), stages it, and commits only those files: "Upgrade 3 workflows to format 2". The old text stays in git history |
| A repository reads a file    | `FileFormat::read` upgrades an older file in memory and takes the key off, so the domain parses the current shape and never sees `format_version`                                                               |
| A file is from a newer Nandi | Refused like any invalid file ("written by a newer version of Nandi … It is left as it is"), never rewritten                                                                                                    |
| A repository saves a file    | `FileFormat::stamp` adds the current version (nothing at format 1). A person's own text (a workflow's YAML) goes through `canonical`: no version means format 1                                                 |

**Changing a file format:**

1. Write one pure function `fn(&mut serde_yaml::Mapping) -> Result<(), String>` that turns format N into N+1 for that kind, next to its `FileFormat`.
2. Append it to the kind's `steps` in `services/repos/formats.rs`. `current()` follows.
3. Change the domain type to the new shape, and bump `PROJECTION_VERSION`.
4. Add a case for it to the table test in `formats_tests.rs`: the old text in, the new text out.

| ✅ Do                                                | ❌ Don't                                                |
| ---------------------------------------------------- | ------------------------------------------------------- |
| `steps: &[rename_title_to_name]`, a step per version | `#[serde(alias = "title")]` on the domain type          |
| Keep a step pure: the mapping in, the mapping out    | Read other files, the database or the network in a step |
| Leave the old file in git history                    | Keep an old copy beside the file                        |

Groups (signed by their admin), decisions (append-only records) and marketplace copies are never rewritten. Playbooks, policies, `access.yaml` and `installed.yaml` have no format version yet.

### Upgrade from Nandi 0.2: `agent.md`

An agent's one required file is `agent.md` (`layout::AGENT_FILE`). Nandi 0.2 and before named it `skill.md`. At start, first of all (before the 0.1.0 upgrade and the scaffolding, so no fresh Nandi is seeded beside the person's file), `repos::from_0_2::upgrade` runs and commits everything once as "Upgrade agents to agent.md". The code knows only `agent.md`; `skill.md` appears only in this step.

| Found                                                                                 | What happens                                                                                                                             |
| ------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------- |
| `skill.md` in any agent folder (`agent_locator::folders`: local, installed, in packs) | Renamed to `agent.md`, byte for byte                                                                                                     |
| Both `skill.md` and `agent.md`                                                        | `agent.md` stays; `skill.md` is removed (its last committed text stays in history)                                                       |
| An installed copy whose files are exactly the signed release's but for the rename     | `installed.yaml` records its new tree hash, so it still counts as unmodified; the commit message lists it                                |
| An installed copy changed in any other way                                            | Its tree hash stays, so it still shows as modified. The upgrade never vouches for files nobody signed                                    |
| `shipped.yaml` entries for `<agent folder>/skill.md`                                  | Renamed to `…/agent.md` (in `files` and `kept`), so an unedited Nandi still takes this build's updates and an edited one is offered them |
| A playbook named `skills/skill.md`                                                    | Untouched                                                                                                                                |
| A folder whose `skill.md` is still in the last commit (a start cut short)             | Committed with the others: every step is idempotent                                                                                      |

**Signed packs.** A publisher signs a release's commit (`signature.rs`), and the install records whether that signature verified and the tree hash of what it vendored from that commit. Nothing rechecks the signature against files on disk, so the rename never touches `signature_verified`. What would change is the tree hash, which covers each path: `from_0_2::renamed_hash` maps `agent.md` back to `skill.md` for the agent files only and records the new hash only when the result is the recorded one. Updating a pack later fetches the new release's files, so a release published with `agent.md` verifies as any release does. A release that still has `skill.md` fails to install or update ("has no agent.md. Packs made for Nandi 0.2 name it skill.md…"): publishers re-release with `agent.md`.

State.db's side is migration 011. `from_0_2_tests.rs` upgrades a committed 0.2-shaped gold copy (Nandi edited and not, a person's agent, a signed pack and agent, a pack changed by hand), a start cut short, a folder with both files, a new install and a 0.1.0 gold copy through both steps.

### Upgrade from Nandi 0.1.0

0.1.0 shipped the default agent as `chief-of-staff`; it is now `nandi`. At start, before the scaffolding seeds a fresh Nandi, `repos::from_0_1_0::upgrade` runs when `.nandi/agents/chief-of-staff/` exists, and commits everything once as "Upgrade from Nandi 0.1.0", so git history keeps the old files.

| Found                                                                                                          | What happens                                                              |
| -------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------- |
| Only `chief-of-staff/`                                                                                         | It moves to `nandi/` with every edit                                      |
| Both, `nandi/` exactly as this build seeds it                                                                  | `chief-of-staff/` replaces it                                             |
| Both, `chief-of-staff/` exactly as 0.1.0 seeded it                                                             | `nandi/` stays, `chief-of-staff/` is removed                              |
| Both, both edited                                                                                              | `nandi/` stays; the commit message says the old files are in its parent   |
| A definition file (settings grants, triggers, workflows, agents) with a value that is exactly `chief-of-staff` | The value becomes `nandi` (`FileFormat::edit`, the file keeps its format) |

"Edited" compares each file's SHA-256 with LF line endings against the shipped files: `SHIPPED_IN_0_1_0` (from the tag) or this build's. Files git ignores (`work/`) are neither compared nor committed. State.db's side of the rename is migration 006.

### Updates to Nandi's Shipped Files

Nandi ships its default agent's files: `agent.md`, `instructions.md`, the playbooks (`resources/builtin-agents/nandi/`) and its default triggers. A newer build updates the ones the person never edited and offers the others (`services::shipped_files`).

`.nandi/shipped.yaml` records, for each shipped file by its path, the SHA-256 (LF line endings) of the version Nandi last wrote there, and under `kept` the shipped version the person chose Keep mine over. It lives in the gold copy, not in `state.db`, because it is about the gold copy's files: it is committed with them, travels with Backup and a restore, and a new `state.db` never loses it.

At start, after the scaffolding and before the format upgrade, `repo_bootstrap::bootstrap` runs `shipped_files::update` and commits what it wrote, "Update Nandi's shipped files" (in a fresh install, the initial commit). `shipped_files::decide` is the whole rule:

| The file in the gold copy               | Step      | What happens                             |
| --------------------------------------- | --------- | ---------------------------------------- |
| Already this build's version            | `Record`  | Its hash is recorded                     |
| As Nandi last wrote it, and it changed  | `Replace` | The new version is written and committed |
| Edited, and this build changed it       | `Offer`   | Kept; Nandi's page offers the update     |
| Edited, and this build didn't change it | `Leave`   | Nothing                                  |
| Kept mine over this build's version     | `Leave`   | Nothing until a newer version ships      |
| Deleted after Nandi wrote it            | `Leave`   | Stays deleted                            |
| Not there and never written             | `Add`     | Written and committed                    |

A gold copy from 0.1.0 has no `shipped.yaml`. Its `agent.md` (its `skill.md` until the 0.2 upgrade renamed it) and `instructions.md` are compared with `SHIPPED_IN_0_1_0`; everything else is new.

| Action on Nandi's page | What happens                                                                                               |
| ---------------------- | ---------------------------------------------------------------------------------------------------------- |
| Take update            | Commits the person's version, then writes the new one, records it and commits ("Take Nandi's update to …") |
| Keep mine              | Records the shipped version's hash under `kept` and commits `shipped.yaml`                                 |
| Reset to defaults      | Writes each file byte for byte as it ships, records it and clears `kept`, in the reset's commit            |

## Secrets Boundary

`settings.yaml`, `connectors.yaml`, and trigger files hold **keyring references only** (`secret_refs: {deepseek_api_key: nandi.llm.deepseek}`, trigger `secretRef`, default `nandi.trigger.<id>`). The domain rejects a `secret` key in trigger configs and credential-looking connector config keys, and `settings.yaml` rejects unknown top-level keys, so a pasted API key fails validation instead of being committed.

Updating a secret in the UI writes the keyring only; the reference in the file stays the same, which is what makes the repo safe to push.

## Portable Paths

A path in the repo has to work on another machine, where Nandi may live in another folder. Shared folders (`connectors.yaml`) and a file trigger's watched folder are stored in the most portable form (`connectors::folders::portable`), with `/` separators:

| On this machine                   | Stored as           | Read back as (`connectors::expand_home`) |
| --------------------------------- | ------------------- | ---------------------------------------- |
| Inside the Nandi home             | `notes` (relative)  | `<Nandi home>/notes`                     |
| Inside the user's home            | `~/Documents/share` | `<user's home>/Documents/share`          |
| Anywhere else (`D:\work\reports`) | `D:/work/reports`   | the same: it only exists on this machine |

The Nandi home is `NANDI_HOME` when set, else `~/.nandi`. Machine-only state (the database, logs, work folders) stays in `.nandi/local/` and `~/.nandi/local/`, outside the repo.

Each home is one profile (`utils/nandi_config.rs`):

| What             | `~/.nandi`                        | Any other home                             |
| ---------------- | --------------------------------- | ------------------------------------------ |
| Process          | one, by the lock on `local/.lock` | one, by the same lock                      |
| Keychain service | `com.nandi.app`                   | `com.nandi.app.<instance tag>`             |
| Docker names     | `nandi-agents`, `nandi-egress`    | `nandi-agents-<tag>`, `nandi-egress-<tag>` |
| Agent containers | `nandi-agent-<tag>-<agent>`       | the same                                   |

- Take the lock with `lock_this_home()` before `Db::open` in any entry point that opens `state.db`. A held lock means another Nandi has this home: exit with its message.
- Get the keychain service only from `keyring_service()`, and shared Docker names only from `per_home_name()`. Never write `com.nandi.app` or a network name in a call site.
- The publisher signing key is the one exception: `nandi keygen` and `nandi sign` use `APP_IDENTIFIER` in every home, because the key belongs to the person.
- A new home starts with no secrets. Nothing copies keys between homes.

### Profiles

A profile is a named home. The list is `profiles.json` in the OS config folder (`<config dir>/nandi/profiles.json`), outside every home, kept by `utils/profiles.rs` (`ProfileStore`): `{name, path (canonical), last_used}`. `~/.nandi` is always listed first as "Default" and can't be renamed or removed. Removing a profile only drops it from the list; its folder is never deleted. A missing or corrupt file reads as an empty list.

Which home a launch uses (`profiles::startup_home`, applied in `lib.rs` before anything calls `nandi_dir()`):

1. `--home <path>` or `--profile <name>` (an explicit request names its folder, so it wins over an inherited `NANDI_HOME`)
2. `NANDI_HOME`
3. The last used profile (`mark_used` runs at startup)
4. `~/.nandi`

`apply_startup` sets `NANDI_HOME` in the process, so everything else keeps reading one source. Switching is a new process: `desktop/profiles.rs` (`open_profile`) starts the same exe with `--home <path>`. There is no in-process switch. A profile already open holds its lock, so the new process exits with the home-lock message. The window title is "Nandi - <name>" unless the profile is Default.

Files that live in the home for a custom home, and keep today's place for `~/.nandi` (so nobody loses settings):

| File               | `~/.nandi`                         | Any other home                   |
| ------------------ | ---------------------------------- | -------------------------------- |
| `preferences.json` | the OS app data folder             | `<home>/preferences.json`        |
| Log file           | the app's log folder (`nandi.log`) | `<home>/local/logs/nandi.log`    |
| Window state       | the app config folder              | `<home>/local/window-state.json` |

Use `nandi_config::app_data_dir_for` for the first, never `app_data_dir()` directly. Profiles are fully separate: no shared keychain service, egress or network, and "copy sign-ins from profile X" is out of scope.

## Backup

The repo is a workspace, not a mirror. Settings › Backup sets a git remote (`services::remote`): **Back up now** commits local changes and pushes them to `<prefix>/<slug>`, never to the default branch; **Restore from remote** pulls. A conflict aborts cleanly and lists the files.

Every app write is staged (`git add`), so `git status` in `~/.nandi/repo` shows exactly what the app changed.
