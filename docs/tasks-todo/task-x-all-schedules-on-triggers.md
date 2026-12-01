# All of Nandi's Own Schedules on the Triggers Page

**Parked (owner, 2026-12-01):** "current way is good enough for now." Pick up if people find the two places confusing.

Serves **verification**: one place shows everything Nandi does on its own with your data, and Nandi can explain each one.

## Today

Two schedules that read your data and cost model calls live outside Triggers, in Settings › Email:

| Schedule       | Where            | Default | Code                                                     |
| -------------- | ---------------- | ------- | -------------------------------------------------------- |
| Email check    | "Check every"    | 30 min  | `services/email/mod.rs` loop, `interval_minutes`         |
| Calendar check | the calendar row | 60 min  | `services/workspace/mod.rs`, `calendar_interval_minutes` |

Not triggers on purpose: run retries, duty handover and delegated tasks (reactions to runs, shown on Work), the older-mail backfill (one-time), and plumbing (heartbeats, refreshes, cleanup; no model calls).

## The Plan

1. "New mail" and "Calendar changes" become built-in triggers with the same defaults, replacing the two timers.
2. "Mail check" is renamed "Follow-ups" (id stays `mail-check`), with a 7:30 time beside 16:00.
3. A changed interval carries over into the trigger's schedule (a format step, with its upgrade test).
4. Settings › Email shows "Runs from Triggers" with a link.
5. Same cost rules: no new mail or changes, no model run; paused without an account; every skip recorded with its reason.
