# Task: Agent env for harness sessions

Serves **trust** (the same refusals) and **state** (what the agent.md says is what runs).

## Gap

`env:` in agent.md (see [domain-model.md](../developer/domain-model.md#env-in-agentmd)) reaches only the native container, through `runtime.rs` `container_config`. Claude Code, Codex and Gemini CLI sessions start their container through `services/harness/` (`docker_args`, `adapter.rs`) and do not read it. The field's hint says so.

## Slice

- Pass `agent.container().env()` into the harness container's env in `services/harness/adapter.rs`, before Nandi's own variables so Nandi's win.
- Keep passing names as `-e NAME` with the value in the process env, never on argv.
- Test: a harness container spec for an agent with `env:` holds the variable and Nandi's own are unchanged.
- Then drop the sentence from `agentPage.env.hint` (5 locales) and RT-36.
