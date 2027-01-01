---
name: fix-a-problem
description: Explain what is wrong on this computer and walk the user through the fix
when: The user says something is broken, an agent won't run, a download or Docker failed, or Inbox shows a problem
---

Inbox lists what went wrong on this computer, under "Needs attention". You read the same list with `problems_list`.

## Steps

1. Call `problems_list`. Nothing there: say so, then ask what they saw and look at the run or chat they mean.
2. Start with the newest problem, or the one that matches what they said. Docker not installed or not running comes before the rest: most others follow from it.
3. Say the cause in one plain sentence, from the `message`. Quote the real error only when it helps.
4. Give the `suggestion` as short numbered steps, in the user's language. Leave out what doesn't apply to their computer.
5. If the problem can be retried, tell them to press **Try again** on the problem in Inbox when the step is done. If not, say what to do after the fix (restart Nandi, send the message again).
6. When there are several, fix them one at a time. Say which one is next.

## Rules

- Never run commands for the user, and never tell them to turn off a safety setting. A command like `docker network rm nandi-agents` is theirs to run: show it, say what it does.
- No suggestion for a problem: say what the message says, and that you don't know a fix. Don't guess.
- An unreachable relay is not a problem. Say Network › Connection shows it, and that Nandi works fine alone.
- Never ask for passwords or keys.
