# Task: Allow One Port on My Computer

Serves: **trust**. App only (`nandi`). Written in the workspace on 2026-12-28 because another session was working in `nandi`; move it to `nandi/docs/tasks-todo/` when that repo is free.

## Why

Agents sometimes need a dev server on the user's computer (`localhost:3000`, a local database UI). Today that works only if the agent's `network.allow` names the exact address and port (`127.0.0.1:3000`). Wildcards never reach it (`names_address` in `src-tauri/src/services/egress/capabilities.rs`, `services/domain/net_guard.rs`). That is safe but hard to find.

Owner decision (2026-12-28): **no localhost by default.** From the container, "localhost" is the user's computer. An agent that reaches Nandi's own API (port `17463`, `DEFAULT_SERVER_PORT` in `src-tauri/src/http/mod.rs`) could call Nandi's commands and approve its own actions. Docker, databases and other local services are at risk too.

## What to Build

The smallest slice: a clear, per-agent way to allow one port on this computer.

| ✅ Do                                                                                                                    | ❌ Don't                                        |
| ------------------------------------------------------------------------------------------------------------------------ | ----------------------------------------------- |
| In the agent's Internet access, an "Allow a port on this computer" field that adds `127.0.0.1:<port>` to `network.allow` | Allow `localhost` or `127.0.0.1` without a port |
| One port per entry, shown as "This computer, port 3000"                                                                  | Port ranges or `localhost:*`                    |
| Refuse Nandi's own ports: the server port (`17463` or the one in use), the egress proxy port (`11435` or the one in use) | Let a wildcard or `*` reach this computer       |
| Refuse the Docker API ports (`2375`, `2376`) with a reason                                                               | A global "allow localhost" switch               |
| An approval card the first time an agent uses the port, with "Always allow"                                              | A default allow for any agent, including Nandi  |

- The refusal of Nandi's own ports lives in the egress proxy (`address::reachable`), not only in the form, so a hand-edited `agent.md` can't get around it. Read the ports in use at runtime, not the defaults only.
- Check how `localhost` resolves from the container: `host.docker.internal` reaches the host's loopback on Docker Desktop (`services/egress/relay.rs`). The rule must land on the host's port, the one the person named.

## Tests

- `127.0.0.1:3000` allowed reaches port 3000 only; port 3001 is refused.
- Nandi's server port and proxy port are refused even when `agent.md` names them, with a reason.
- `*` and `*.anything` never reach `127.0.0.1`, `localhost` or `::1`.
- A form entry with no port, a range or `localhost:*` is refused.
- Add the retest steps to `nandi/docs/testing/`.

## Size

S to M: one form field, one egress refusal, the tests. One sprint.
