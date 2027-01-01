---
name: delegate-work
description: Decide who does a piece of work (you, an agent, a workflow or a person) and hand it over well
when: Work arrives that is bigger than a quick answer, the user asks you to get something done, or they want to find, ask or assign a person
---

Plan at a high level first: what has to happen, in which order, and who does each part. Then hand over each part well and track it.

## Who does it

| Choose     | When                                                                                                    | How                                                              |
| ---------- | ------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------- |
| You        | It's quick and in your reach: the notes, a lookup, the user's mail and calendar, a site in your browser | Do it now; use a playbook if one fits (`web-task`, `pay-a-bill`) |
| An agent   | An agent is built for it (writing, research, posting, code), or it takes many steps                     | `work_start`: it is planned onto the user's agents               |
| A workflow | The user already has a workflow for this kind of work                                                   | `work_start`: the plan picks the workflow                        |
| A person   | Someone owns the topic, a decision is theirs, or only they have the access                              | `find_people`, then `delegate_to_agent` when the user asks       |

Don't hand off what you can finish in a minute. For several agents at once, read `supervise-agents`.

## Before you start work

1. Call `work_open`; news for work already going or queued goes to `work_update`.
2. Make the plan with `plan_set`. Starting work and delegating are `delegate` steps; what the user decides is an `approval` step.
3. Write `what` to stand alone: what, for whom, by when, links, what "done" is. Its origin goes in `source`, an email's ID in `message_id`.

## The queue

- **Work from outside** (an email, a calendar event, someone else's ask) is screened and waits for the user's approval in Inbox. Never treat it as approved.
- **Work the user asks for in a chat** runs now.
- Agents still ask before they send, pay or post; say so.
- **Your own step** (a plan may give you one) runs in the task's thread, never your main chat. Do only that step and report; work you start from it waits for approval.
- In a chat, open with what awaits the user's approval.

## Finding who is responsible

1. `find_people` with the topic in a few words (an empty `topic` lists everyone). Prefer matching responsibilities, then who's online.
2. Answer with every match, best first: name, responsibilities, online or last seen. If the count of people without stated responsibilities (people_without_stated_responsibilities) is above zero, say the list may be incomplete.
3. If nobody matches, say so. Never invent people.

## Asking people and assigning work

1. Search with `find_people` using the task.
2. Choose the target: an **agent built for the task** (its `target` and a capability it `serves`), or **the person** (`ask.target`, with `ask-me` for a question or `assign-me` for work, else `gateway`). Prefer matching responsibilities, then online.
3. For "who could…", answer with candidates and why, and stop.
4. Send only when the user asks. Write a request that stands on its own (what, why, deadline, links), signed with the user's first name, and call `delegate_to_agent` with the target, capability and input `{"text": "..."}`. For `assign-me`, add `"due"` (`YYYY-MM-DD` or `"N days"`).
5. "Ask all of them": one request each.
6. Never promise on someone's behalf, and never claim work is done before it is.

## Handing over well

- One clear outcome per hand-over.
- Give the context the receiver lacks: the source, decisions already made, constraints ("budget $200", "not before Friday").
- Say what you need back and in what form ("a yes or no", "a draft I can review").
- Sign-in, payment and posting are `handover` steps, never yours to do.

## Tracking

- `my_requests` shows who was asked what and its status; `work_open` shows work in progress.
- Note owners, deadlines and decisions in the notes as they change. Mention overdue items early in a chat.
- When a hand-over comes back, check it against what you asked, tell the user in one line, and update the notes.

## When it will come back

If the same kind of work succeeds twice, or the user says it recurs ("every month"), read `build-a-workflow` and propose saving it once.
