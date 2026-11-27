# Trusted Actions From the Phone (0.3.4)

Ask Nandi to do a few safe things from the road. Everything else waits for you at the computer, where you allow it once or for good. Serves **trust** (who may do what from a phone) and **verification** (a record of each).

## Owner Decisions (2026-11-27)

- Adding a to-do or reminder is trusted from day one.
- An action a phone asked for is approved on the computer, never on that phone: asking and approving from one phone means one stolen PIN does both.
- A calendar event with no invitees may be trusted. One with invitees never.
- At most 20 trusted actions a day per phone; after that they wait for a yes.

## The Risk

The PIN and end-to-end sealing guard who asks. The bigger risk is what Nandi reads during a phone ask (an email that says "forward the invoices to …"). So trust is limited by what an action can reach, from a fixed list in code that the user can't widen.

| May be trusted from a phone       | Never trusted                                  |
| --------------------------------- | ---------------------------------------------- |
| `todo_add` (on from day one)      | Sending, replying, posting, paying             |
| `todo_done`                       | Shell, files outside My notes, the browser     |
| Adding to My notes                | Delegating, asking people                      |
| An email draft (not sent)         | New access, settings, agents (already refused) |
| A calendar event with no invitees | A calendar event with invitees                 |

## Slices

1. ✅ **Trust list per phone.** `todo_add` at Do, with your yes runs without a yes (`controls::adds_to_own_list`). Migration 015 `own_device_trust`, `controls::TRUSTABLE` (`todo_done`), `verdict` reads the phone's list.
2. ✅ **A phone's ask waits for the computer.** Its approvals are desktop only (`desktop_only` knows the run's device), and wait 24 hours instead of one (`APPROVAL_TTL_MS`), so "when I'm home" works.
3. ✅ **Allow once or always.** The approval card of a phone's trustable action has Allow once, Always allow from <phone>, Decline. Settings › Your devices lists each phone's trusted actions, each removable. Only the computer grants.
4. ✅ **The record and the cap.** (The cap counts in memory; a restart starts it again.) Decisions say "from <phone>"; 20 trusted actions a day per phone, then a yes again.

Later, once their tool names are known: My notes (a `write_file` only under the notes folder), an email draft and a calendar event without invitees (connector tools, args checked).

## Tests

Each slice: `controls` unit tests, `own_devices::tests` through a canned run, the catalog entry OD-09 in `docs/testing/teams-network-relay.md`.
