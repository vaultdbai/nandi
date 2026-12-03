# Triggers

A trigger is a rule that watches for something and dispatches work when it fires: an agent run (queued in that agent's [queue](./agent-runtime.md#one-turn-per-agent)) or a workflow run. The code is in `src-tauri/src/services/triggers/`. It has no Tauri imports.

```text
cron task ─┐
calendar  ─┤ (+ handover watches)
file watch ┤                              ┌─ storm guard / rate limit
webhook  ──┼─▶ TriggerEvent ─▶ dispatcher ─▶ trigger_fires row ─▶ chat::submit (agent queue)
device   ──┤    (mpsc, 1024)              │                     └ or WorkflowEngine::run_workflow
event bus ─┘                              └─ trigger://fired | rate_limited | error
```

## Sources

| Type       | Config (`sourceConfig`)                                                                                  | Fires when                                                                     | Default priority |
| ---------- | -------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------ | ---------------- |
| `cron`     | `{schedule}`                                                                                             | The schedule's next occurrence (local time)                                    | 80               |
| `calendar` | `{times, days?, skipDates?, people?, rotate?, startDate?, byDay?, cover?, backup?, backupAfterMinutes?}` | A listed time on a scheduled day, on this Nandi's duty days (see below)        | 80               |
| `file`     | `{path, patterns?, events?, debounceMs?, recursive?}`                                                    | A matching file is created/modified/deleted (debounced per path, default 2s)   | 70               |
| `webhook`  | `{}` (+ generated `secret`)                                                                              | `POST /api/triggers/webhook/{id}`                                              | 60               |
| `device`   | `{deviceId, events?}` (+ generated `secret`)                                                             | `POST /api/triggers/device/{deviceId}` with `{event, data}`, event in `events` | 50               |
| `event`    | `{eventName, filter?}`                                                                                   | `agent.turn_done`, `workflow.done`, or `workflow.failed` whose payload matches | 60               |

- **Cron** uses [`croner`](https://docs.rs/croner): standard POSIX fields, so `0 9 * * 1-5` is 9:00 on weekdays. An optional leading seconds field allows `* * * * * *`. The popular `cron` crate was avoided: it counts Sunday as 1, which silently shifts weekday schedules. Payload: `{scheduled_at, trigger_id}`.
- **Calendar** is a schedule plus who is responsible on each day (rules and examples in `domain::calendar`). For a given day, a stand-in (`cover`) comes first, then a fixed weekday owner (`byDay`), then whose turn it is (`people` from `startDate`, a `week` or a `day` each; daily turns skip days off). When the calendar names people but nobody is responsible that day, it doesn't fire. People are named the way the relay shows them: display name, handle or instance ID. This is a schedule, not a directory. Payload: `{scheduled_at, trigger_id, duty_id, date, role, responsible, backup, covering_for, duty_reason}`, where `duty_id` is `<trigger>/<YYYY-MM-DD>/<HH:MM>`. See [Calendar backups](#calendar-backups).
- **File** uses `notify` on the configured folder only. The folder must exist when the trigger is saved; if it disappears later, the watcher logs a warning and the rule stays. Patterns match the file name (case-insensitive on Windows). Payload: `{path, event, size, modified_at}`.
- **Webhook/device** receivers skip the web-token check (`http::auth::is_trigger_receiver`) and require the trigger's secret in `X-Trigger-Secret` instead (constant-time compare). They answer `202` as soon as the fire is in the dispatcher's channel; dispatch is asynchronous. Errors: `401` wrong/missing secret, `404` unknown or disabled trigger, `413` payload over 256 KB, `429` over 60 requests/minute (token bucket per trigger), `503` dispatcher backed up. The web port is only reachable from other machines with `--server`.
- **Device** requests fire every enabled device trigger for that device whose secret matches and whose `events` list includes the event (empty = all). Runs are queued even if the agent's container is stopped.
- **Event** triggers read the broadcast bus. `agent.turn_done` payloads carry `agent_id, run_id, status, error, source_type, source_id`; filters compare these fields (snake_case). A trigger never fires on a run it dispatched itself (the fire is recorded as `skipped`), so "retry on failure" rules can't loop on their own output.

## Calendar backups

Each day also has a backup: the stand-in's `backup`, else the calendar's `backup`, else the next person in the turns, and never the primary. What a Nandi does at a scheduled time depends on whether its owner's names appear in the calendar (`triggers::calendar::role`). Those names are its instance ID, display name, owner name, handle and user slug.

| Role                             | At the time                                                      |
| -------------------------------- | ---------------------------------------------------------------- |
| Owner (not named)                | Fires for the primary, then watches that run in its own database |
| Primary (named, their day)       | Fires; the backup's Nandi does the watching                      |
| Backup (named, their backup day) | Waits 5 min, then asks the primary's Nandi over the relay        |
| Bystander (named, not today)     | Nothing                                                          |

So one trigger file can sit in everyone's repo, and whoever is on duty runs it.

**How a watch decides** (`triggers::handover`). It asks how the duty is going until the duty settles:

- The answer comes from the duty's `trigger_fires` row (matched on `payload.duty_id` and `role`) and its run's status, so it survives restarts.
- It hands over when the run failed, never started, or is still going `backupAfterMinutes` after the fire.
- Over the relay it also hands over when the primary's Nandi is offline or doesn't answer `DutyQuery` within 15 s.
- If the primary's clock is behind (`Upcoming`), it asks again 5 min after the run is due.

**Handing over** fires the trigger again with `role: backup`, `responsible` set to the backup, and `primary` and `handover_reason` added. That fire skips the rate limit.

**Limits.** A Nandi answers a `DutyQuery` only when the asking member is named in that trigger's calendar. Watches live in memory: a restart cuts one short and it is not resumed, and a watch gives up a day after the scheduled time.

`DutyQuery` and `DutyStatus` are new `PeerMessage` variants, so the relay must be rebuilt from the same version.

## Dispatch

Fires are processed one at a time (the dispatcher task and manual test fires share a lock):

1. **Fire guard.** A `FireGuard` set at startup may hold a fire back for a reason outside the engine. The fire is recorded as `skipped` with the reason and starts nothing. Test fires are never held. Startup sets `FireGuards` with two: `email::MailCheckGuard` (Nandi's mail check waits for a connected mailbox) and `retro::guard::RetroGuard` (the weekly retro runs at most once in six days).
2. **Storm guard.** More than 5 fires in 10 seconds disables the trigger and emits `trigger://error`. Cron, calendar and test fires are exempt, so an every-second schedule is allowed.
3. **Rate limit.** If `rate_limit_seconds` hasn't passed since the last dispatched fire, the fire is recorded as `rate_limited` and `trigger://rate_limited {nextAllowedAt}` is emitted.
4. **Template.** `input_template` is rendered: `{{payload.a.b}}` (array indices allowed), `{{trigger.name}}`, `{{trigger.id}}`, `{{fired_at}}` (ISO 8601), `{{last_run.output}}` (the latest completed run's reply). Missing keys become empty strings and are logged. With no template, the agent gets the event as JSON.
5. **DB first.** The `trigger_fires` row is written (`queued`, no run yet), then the run is submitted with `source_type` = the trigger's type, `source_id` = the trigger ID, `source_label` = its name, and its priority. The row is then updated with the run ID, or set to `error`.
6. `trigger://fired` (or `trigger://error`) is emitted, and the fire is appended to `~/.nandi/local/logs/triggers.log` (metadata only, never the payload).

Workflow targets start `run_workflow` and record the workflow run's ID. Workflows don't take input yet, so the template is ignored for them.

## When a Run Fails or a Time Is Missed

Nandi's own work heals itself. The rules are code (state and trust); what to do differently on the next attempt is the model's job, from the note the retry carries.

| Case                                        | What happens                                                                                                                                                               | Where                                    |
| ------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------- |
| A trigger's agent run fails                 | Tried again 2 min later, then 10 min after that (3 attempts), within 6 h. A new run, same conversation, first input plus "(Nandi: Attempt 2 of 3…)"                        | `services::run_retry`                    |
| The app was closed while it ran             | Failed at the next start ("Interrupted: …"), then tried again the same way                                                                                                 | `EventBus::fail_interrupted_runs`, above |
| A cost, token or turn cap or read-only stop | Never tried again on its own: the abort is in `run_events` (`agent://turn_aborted`)                                                                                        | `executor::abort_run`                    |
| The user's own chat, a workflow step        | Never tried again on its own (workflows resume, the user sees the chat)                                                                                                    | `run_retry::RETRIED`                     |
| The user presses Retry                      | `retry_run`: the next attempt now, whatever the count                                                                                                                      | `Inbox.tsx` `FailedRow`                  |
| A cron time came while the app was closed   | Fires once at start (`caught_up: true`): the latest missed time since the last fire (or since it was made), schedules an hour or more apart, first schedule per start only | `cron::missed`, `Sources::caught_up`     |
| The laptop slept through the time           | Fires within a minute of waking: the job sleeps a minute at a time on the wall clock                                                                                       | `cron::spawn`                            |

- **The database is the schedule.** `runs.retry_of` names the run a retry tries again and `runs.attempt` counts (migration 007). The sweep (every minute, `run_retry::start_sweeper`) asks `store::open_failures` what failed, isn't tried again yet and isn't stopped by a policy, and starts what `due_at` says is due. Nothing is held in memory, so a retry due while the app was closed starts at the next start.
- **One line of attempts.** `run_waiter::newest_run` follows retries as it follows compactions, so Work, the Inbox and the overlap check above see the latest attempt. A fire whose retry succeeded is done, not failed. A failed run Nandi will try again is a `waiting` Work item with an `auto` next action, so the Inbox shows it only once Nandi gives up.
- **Retry never forks a line.** It refuses a run that already has a retry: act on the latest attempt.

| ✅ Do                                                          | ❌ Don't                                                  |
| -------------------------------------------------------------- | --------------------------------------------------------- |
| Tell the model what failed and let it work around it           | Parse the error to decide whether it's worth a retry      |
| Leave a run the user's limit stopped alone                     | Retry a cost or turn cap, or a run the user cancelled     |
| Keep the retry in the run's conversation, from the same source | Start a fresh conversation the model can't see the try in |

## Nandi's Default Triggers

Nandi, the default agent, ships with three ordinary cron triggers that target it (owner decision N-4). The files are in `src-tauri/resources/builtin-agents/nandi/triggers/`; `builtin_agents::DEFAULT_TRIGGERS` lists them.

| ID               | Schedule                      | What it asks Nandi                                                                    |
| ---------------- | ----------------------------- | ------------------------------------------------------------------------------------- |
| `morning-digest` | `0 8 * * *` (08:00 daily)     | A short brief for the day                                                             |
| `mail-check`     | `0 16 * * *` (16:00 daily)    | A look over the day's mail. Held while no mailbox is connected or Nandi may read none |
| `weekly-retro`   | `0 17 * * 5` (17:00, Fridays) | The weekly retro ([below](#the-weekly-retro)). Held within six days of the last       |

- `repo_bootstrap::bootstrap` writes them into a **fresh** gold copy only (`seed_triggers`), in its first commit. A trigger the person removes is never added again.
- `builtin_agents::reset_default` writes both back as they ship, through the trigger repository, and commits them with Nandi's other files.
- They are not the email check. That one hands new mail to Nandi every few minutes ([email.md](./email.md)).
- An existing install gets a newly shipped one through `shipped_files` ("new in this build"), like the weekly retro in 0.3.0.

### The Weekly Retro

`services::retro` (task "Weekly retro"). The model reads and proposes; the code keeps the record, the limits and the check.

| Part        | Where                    | What it does                                                                                                 |
| ----------- | ------------------------ | ------------------------------------------------------------------------------------------------------------ |
| The prompt  | `skills/weekly-retro.md` | Nandi's playbook: find patterns in the week's corrections, propose the smallest change                       |
| The tools   | `retro/tool.rs`          | `retro_runs`, `retro_read`, `retro_propose`, offered only in the run whose `source_id` is `weekly-retro`     |
| The record  | `retro/records.rs`       | Runs, refusals, hand-overs answered "Changed it" (`handover::CHANGED_RESULT`), failures, retries             |
| The limits  | `domain/retro.rs`        | `check_agent`, `check_workflow`, `check_trigger`: narrowing only. Run at propose and again at apply          |
| The store   | `retro/proposals.rs`     | `retro_proposals` in `state.db` (migration 009): pending, applied, refused, undone, kept                     |
| Apply, undo | `retro/mod.rs`           | `Repos::write_definition_text` then `GitService::commit_files`: one commit each, refused if the file changed |
| The check   | `retro/check.rs`         | Corrections per decision, 4 weeks before vs since; a verdict once after 5 decisions; a note when no better   |

| ✅ Do                                                  | ❌ Don't                                        |
| ------------------------------------------------------ | ----------------------------------------------- |
| Add a widening case to `domain/retro.rs` with its test | Rely on the playbook to keep a change narrow    |
| Measure from approvals and runs in `state.db`          | Ask the model whether its change helped         |
| Write the file the person saw in the diff, or refuse   | Merge a proposal into a file that changed since |

## Storage

Rules are files: `~/.nandi/repo/.nandi/triggers/<id>.yaml` (format below, validated by `domain::trigger`). The `triggers` table is their projection, `trigger_state` holds `last_fired_at`, and `trigger_fires` the fire history; see [data-model.md](./data-model.md). Every change (create, update, enable/disable, delete, rotate secret) writes the file through `TriggerRepository` (atomically, staged in git), commits it to the projection (`repo://trigger-*` + `trigger://changed`), and reloads the rules, re-registering cron jobs and watchers right away. Editing a file by hand, or pulling one, does the same through the file watcher.

```yaml
id: daily-digest
name: Daily AI News Digest
enabled: true
source:
  type: cron
  config:
    schedule: '0 9 * * 1-5' # 9am weekdays
target:
  type: agent
  id: research-agent
input_template: |
  Find AI infrastructure news from the last 24h and summarize the top 5.
priority: 80
rate_limit_seconds: 3600
```

**Secrets live in the OS keyring**, under the trigger's `secretRef` (default `nandi.trigger.<id>`), never in the file or SQLite. They're generated (256 bits) on save, returned once (`SavedTrigger.secret`, on create, on a change to a webhook/device source, and on `rotate_trigger_secret`), attached in memory when the rules load, stripped from every listing (`Trigger.hasSecret` says one exists), and never logged. A file with a `secret` key in its config is rejected. A trigger loaded from the repo on a new machine gets a fresh secret.

## API

Tauri: `list_triggers`, `get_trigger`, `create_trigger`, `update_trigger`, `delete_trigger`, `set_trigger_enabled`, `rotate_trigger_secret`, `test_fire_trigger` (works while disabled, skips the storm guard and rate limit), `list_trigger_fires`, `get_web_origin`, `preview_cron`, `preview_calendar` (the next 5 runs with who is on duty).

HTTP: every command is `POST /api/rpc/{name}` (`rpc/triggers.rs`), except the receivers `POST /api/triggers/webhook/{id}` and `POST /api/triggers/device/{deviceId}`.

```sh
curl -X POST http://127.0.0.1:17463/api/triggers/webhook/new-orders \
  -H "X-Trigger-Secret: $SECRET" -H "Content-Type: application/json" \
  -d '{"order": {"id": 42}}'
```

## Frontend

- `src/hooks/useTriggers.ts`: TanStack queries (`['triggers']`, `['trigger', id]`, `['triggerFires', id]`). `agent-sync` invalidates them on `trigger://*`, so lists, history, and the dashboard update live.
- `src/lib/trigger-form.ts`: form state ⇄ `TriggerInput` (unit-tested). `src/lib/trigger-actions.ts`: user actions.
- Views: `TriggersListView` (filter chips, enable toggles, test fire), `TriggerDetailView` (Definition / Fires / Payload tabs), `NewTriggerDialog` (a tab per source; shows a new secret once). The sidebar lists triggers by source type; the dashboard has a Recent triggers card with enabled / fired-today counts.
