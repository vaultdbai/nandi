# Connector Hub: Packages, Grants, Calendars and Files

Connectors anyone can build, publish and install; grants given while an agent works; read-only calendars and files beside mail; Nandi keeping My notes from the calendar. Mail itself is in [email.md](./email.md).

## Connector packages

A published connector is **one file**, `connector.md`: short frontmatter and plain instructions for agents. The format is in `nandi-spec/registry-schema/connector-md.md`; the registry entry made from it is `connector.schema.json`.

```markdown
---
name: Issue tracker
description: Read and file issues.
version: 1.0.0
run: npx -y @acme/tracker-mcp@1.2.3 # or uvx <pkg>==<version>, or url: https://…
auth: { type: api_key, env: [TRACKER_TOKEN], label: Tracker API key }
hosts: [api.tracker.example]
tools:
  - { name: list_issues, description: List open issues, access: read }
  - { name: create_issue, description: File an issue, access: write }
reads: [Issues in your projects]
writes: [New issues you ask for]
---

Use it to look up issues. Never file one without asking.
```

| Rule                                                                       | Where                                       |
| -------------------------------------------------------------------------- | ------------------------------------------- |
| Exact versions only (no ranges, `latest`, `x`; npm needs `x.y.z`)          | `domain/connector_package.rs` `RunSpec`     |
| Every host listed; a stdio server's container reaches only those           | `declaration()` → `config.network` → egress |
| Tools not listed count as **write**; write tools ask for each call         | `tool_access`, `safe_tools` = read tools    |
| `placement: host` is never installed from the public registry (decision 2) | `check_public`, `marketplace/connectors.rs` |
| Instructions at most 600 words; they reach an agent once it's granted      | `connectors::package_instructions`          |
| An HTTP server has no image and no placement                               | `ConnectorPackage::check`                   |

Installed, a package is two files in the gold copy: its declaration in `.nandi/connectors.yaml` (`kind: mcp`, `config.package {version, registry, publisher, commit}`) and `.nandi/connectors/<id>/connector.md`. An API key goes to the keyring as `nandi.connector.<id>.key` (`secret_refs` only in the file).

### The connectors image

stdio connectors run in `ghcr.io/vaultdbai/nandi-connectors:sandbox-6` (`runtimes/nandi-connectors`: Node LTS, Python, uv, the egress relay; no coding CLIs), pulled on first use like the other sandbox images (`images::SandboxImage::Connectors`). A connector with `image:` runs in that image: pulled with the host's `docker pull` (`images::pull`) when it isn't on this computer, and never again once it is (it carries no Nandi label, so "here" is enough); the install dialog says so. `images.yml` builds it on pushes to main.

### Registry, install and publish

```text
index.json connectors[] ─▶ Library › Browse › Connectors (marketplace/connectors.rs list)
Install ─▶ connector.md fetched at the entry's ref (a moved tag is refused) ─▶ must say exactly
  what the entry says (matches_entry) ─▶ consent dialog ─▶ connectors.yaml + connector.md + key
Studio › New connector ─▶ studio/connector.rs scaffold (tools listed by starting the server once)
Publish ─▶ tag <id>-v<version> ─▶ entry signed with ~/.nandi/keys/publisher.key ─▶
  GitHub registry: pull request (publish.rs, EntryList::Connectors); file:// registry: written in place
```

Signature: `nandi-signature-v1\nconnector\n<id>\n<version>\n<commit>\n` (`nandi sign --kind connector`). Packs list what they need in `.nandi/manifest.yaml` `requires_connectors: [id]`; the registry carries it on the pack entry (`PackManifest.requires_connectors`).

## Any MCP server

Library › Installed › **Add MCP server** adds any MCP server by its `https://` address or the command that starts it (`npx`, `uvx`, `docker run`). **Find in Claude Code** lists the servers in Claude Code's and Claude Desktop's settings. Code: `domain/mcp_server.rs` (pure: command plans, the settings files), `connectors/any_mcp.rs` (service), `connectors/mcp_oauth.rs` (sign-in).

```text
check_mcp_server(input) ─▶ plan the command (needs this computer?) ─▶ pin an exact version
  (npm latest or the highest in a range; PyPI latest; a uvx range or an untagged image is asked)
  ─▶ start once (stdio: the connectors container; HTTP: Nandi on the host) ─▶ tools/list + readOnlyHint
add_mcp_server(input + confirmed tools) ─▶ env and header values to the keyring
  ─▶ connector.md (source: local) + connectors.yaml (config.package.source: local) ─▶ no grants
```

| Rule                                                                                                                | Where                                                          |
| ------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------- |
| A stdio server runs only in the connectors container                                                                | `mcp.rs`; an image server refuses `Placement::Host`            |
| A program, a path on this disk, a `-v` mount, `--network host` or `localhost` is **needs this computer**: never run | `mcp_server::plan_command`, `plan_url`                         |
| `readOnlyHint` only pre-ticks "Only reads"; the person confirms; any other tool is write and asks each call         | the dialog, `tool_access`, `safe_tools`                        |
| Each env and header value is its own keyring entry (`nandi.connector.<id>.env.<name>`, `.header.<name>`)            | `ConnectorPackage::declaration`, `secret_refs` `header:<Name>` |
| Found servers are a list: nothing runs or is granted until the person reviews one (the same dialog, names only)     | `find_claude_mcp_servers`, `FoundServer` (no `Serialize`)      |
| Review reads each value from the file again, straight to the keyring; values never cross to the UI                  | `any_mcp::secret_values`                                       |
| A new server has no grants: the first call asks through `connector_access`                                          | `install_package`                                              |

**Local-only rules** (`source: local`, explicit in `ConnectorPackage::check`): `run: docker run <image>:<tag>` (a pinned tag or digest), `env:` and `headers:` lists, and an empty `tools:` (a server that needs a sign-in first). `check_public` refuses a local package, so it is never published.

**Found in Claude Code** reads `~/.claude.json` (`mcpServers` and `projects.<folder>.mcpServers`), `.mcp.json` in each folder shared on the Filesystem connector, and Claude Desktop's `claude_desktop_config.json` (macOS `~/Library/Application Support/Claude/`, Windows `%APPDATA%\Claude\`, Linux `~/.config/Claude/`). `${VAR}` values take this computer's environment. The connectors view offers them once by itself (`config.json` `claudeImportOffered`), then from the button. An added one keeps `config.package.import: <origin>/<name>`.

### Sign-in (OAuth) for HTTP servers

The MCP authorization spec, on the shared browser flow (`auth/oauth.rs`):

```text
POST initialize without a token ─▶ 401 WWW-Authenticate resource_metadata="…" (else /.well-known/oauth-protected-resource)
  ─▶ authorization_servers[0] ─▶ /.well-known/oauth-authorization-server (RFC 8414; else openid-configuration)
  ─▶ registration_endpoint (RFC 7591, redirect http://127.0.0.1:<port>/callback)
  ─▶ PKCE S256 with resource=<server> (RFC 8707) on authorize, token and refresh
```

- The token is at `nandi.connector.<id>.oauth`, the registration at `….oauth-client`, both in the keyring. `secret_refs.oauth` points at the token.
- An HTTP server's MCP client runs in Nandi on the host and sends the token itself; `mcp_oauth::access_token` refreshes it there. No container holds it: agents reach the tools only through Nandi's tool calls, so no egress injection is needed.
- A server without dynamic client registration says so ("Nandi can't sign in to it yet").
- The host sends tokens and secret headers, so every remote address goes through `connectors/remote.rs` `RemoteGuard::CHECKED`: `https://` only, the name resolved and every address checked (`domain/net_guard.rs`), the client pinned to the checked addresses and following no redirects. What each address may reach (`Reach`), mirroring egress (a person's choice may reach their network, untrusted input may not):

  | Address                                                                                    | This computer, link-local and cloud metadata, multicast, reserved | Private network (RFC 1918, CGNAT, unique-local) |
  | ------------------------------------------------------------------------------------------ | ----------------------------------------------------------------- | ----------------------------------------------- |
  | The server the person saved (`plan_url` at save, `McpConnector::connect`)                  | never                                                             | allowed                                         |
  | An address a server's answer names (`resource_metadata`, issuer, endpoints, token refresh) | never                                                             | only on the saved server's own host             |

  Only the loopback redirect listener (`127.0.0.1:<port>`) is local. Token refresh posts to the stored `token_url` through the same check (`oauth::fresh_access_token_with`). Tests reach their `http://127.0.0.1` servers through `RemoteGuard::TEST_LOOPBACK`, which exists only in test builds.

### Library list

Installed, added and found servers show in one grid (`PackageConnectorsSection`): **Needs review**, **Needs this computer**, **Needs sign-in**, **Ready** or **Failing** (with the fix), the tools (read / ask each call) and the agents granted. A package connector that fails to start is in the problems record (`ProblemCode::ConnectorFailed`, source `connector:<id>`), cleared when it starts, signs in or is removed.

| Command                                                 | Route                     |
| ------------------------------------------------------- | ------------------------- |
| `check_mcp_server`, `add_mcp_server`                    | `POST /api/rpc/{command}` |
| `find_claude_mcp_servers`, `claude_mcp_servers_offered` | `POST /api/rpc/{command}` |
| `start_mcp_sign_in`, `poll_mcp_sign_in`                 | `POST /api/rpc/{command}` |

## Grants

One model for every connector that reaches the person's data: installed MCP connectors and the accounts (`outlook`, `gmail`, `outlook-calendar`, `google-calendar`, `onedrive`, `google-drive`). Built-ins (filesystem, web search, GitHub, AWS, S3 Backup) keep their agent.md declaration and install consent.

| Scope   | File                           | Travels           |
| ------- | ------------------------------ | ----------------- |
| `saved` | `.nandi/settings.yaml`         | yes, backed up    |
| `local` | `~/.nandi/settings.local.yaml` | no, this computer |

```yaml
connector_grants:
  - { agent: nandi, connector: outlook, access: read }
```

- Per agent and connector, `read` and `write` kept apart. Nothing expires (`domain/grant.rs`, `services/grants.rs`).
- Read on **every call** (`services/access.rs` `decide`), so removing one stops the next call mid-run.
- Connecting a mailbox, calendar or drive gives Nandi a saved read grant; disconnecting removes every grant on it.

### A call without a grant

```text
run_call ─▶ CallGate (access check) ─▶ decide(agent, tool)
  policy connectors.forbid matches   ─▶ refused (audit "forbidden")
  granted, or Allow once in this run ─▶ runs (mail/calendar/files: only the allowed accounts)
  else                               ─▶ approval tool `connector_access`, call id `<call>#access`
answer_access_request(choice) ─▶ grant (allowSaved | allowLocal) or not (allowOnce | deny)
  ─▶ choice written into the approval's args (the run record) ─▶ approve_action
```

- The request is an ordinary approval: it shows in the run, the Inbox and the companion, survives restarts and expires like any approval (expired = not allowed).
- `connectors.ask` in a policy asks every time: only Allow once and Don't allow (`askEveryTime`).
- Don't allow (or an expired request) isn't asked again in that run; the model is told to stop.
- Audit: each choice is a decision in `.nandi/decisions/<yyyy-mm>.md` (PO-14): the access request's entry names the connector and the choice (`approved (allowOnce)`, `refused (deny)`), a grant given or removed is kind `connectorGrant`, and a connector a policy forbids is kind `policy`, decided by it. `connectors.log` keeps only the calls themselves.
- A browser pilot opening a site outside the agent's allowed sites asks through the same approval, family `site` (no connectors; `args.site` holds the host). Its answers are Allow once (this run), Always allow for the agent (`allowSaved`: written into its agent.md) and Don't allow; `allowLocal` is refused. `answer_access_request` takes `subdomains` for it. See `docs/developer/pilots.md` › The browser pilots.

Policy:

```yaml
connectors: { forbid: [gmail, 'tracker:write'], ask: ['outlook*'] }
```

### Commands

| Command                                                               | Route                                                                |
| --------------------------------------------------------------------- | -------------------------------------------------------------------- |
| `list_connector_grants`                                               | `POST /api/rpc/list_connector_grants`                                |
| `grant_connector_access`                                              | `POST /api/rpc/grant_connector_access`                               |
| `revoke_connector_access`                                             | `POST /api/rpc/revoke_connector_access`                              |
| `answer_access_request`                                               | `POST /api/rpc/answer_access_request`                                |
| `list_registry_connectors`                                            | `POST /api/rpc/list_registry_connectors`                             |
| `get_connector_consent`, `install_registry_connector`                 | `POST /api/rpc/get_connector_consent`, `…/install`                   |
| `remove_connector`, `scaffold_connector`, `publish_connector`         | `POST /api/rpc/remove_connector`, `/connectors/scaffold`, `/publish` |
| `get_workspace_status`, `check_calendar_now`, `set_calendar_interval` | `POST /api/rpc/{command}`                                            |
| `list_note_suggestions`, `answer_note_suggestion`                     | `POST /api/rpc/{command}`                                            |

Events: `grants://changed`, `workspace://changed`, `connectors://changed`.

## Calendars and files

`services/workspace/`: our own connectors on each account's sign-in (`auth/oauth.rs`) and the GET-only client (`email/api.rs` `MailApi::for_account`). Tokens stay in the keyring under the account's entry; tools run on the host.

**One sign-in per account, incremental consent.** A drive and a calendar belong to a connected account (Settings › Email): connecting asks for mail plus only what the person ticks, and ticking one later signs in again for it. Each account has its own cursors, so several accounts each have their own drive and calendar. See [email.md › Files and calendar with each account](./email.md#files-and-calendar-with-each-account). The Entra app already has these delegated permissions.

| Account          | Scopes (plus `openid profile email`, Microsoft also `offline_access User.Read`) | Change feed                                                          |
| ---------------- | ------------------------------------------------------------------------------- | -------------------------------------------------------------------- |
| Outlook calendar | `Calendars.Read`                                                                | `GET /me/calendarView/delta` (yesterday to +14 days), then deltaLink |
| Google Calendar  | `https://www.googleapis.com/auth/calendar.readonly`                             | `GET calendars/primary/events?timeMin`, then `syncToken`             |
| OneDrive         | `Files.Read`, `Files.Read.All`                                                  | `GET /me/drive/root/delta?token=latest`, then deltaLink              |
| Google Drive     | `https://www.googleapis.com/auth/drive.readonly`                                | `GET changes/startPageToken`, then `changes?pageToken`               |

Cursors (`local_settings` `files.<provider>.<hash>.cursor`, `calendar.<provider>.<hash>.cursor`) restart on 410 and weekly (the calendar window moves). Free/busy comes from `calendarView` / `events` (no POST). File text: text, Markdown, CSV, JSON and Google Docs (`export`), at most 12,000 characters; other files are linked, never copied.

| Tool                                            | Returns                                                                     |
| ----------------------------------------------- | --------------------------------------------------------------------------- |
| `calendar_events {start?, end?, limit?}`        | events, soonest first (default the next 7 days)                             |
| `calendar_get_event {id}`, `calendar_free_busy` | one event with 2,000 characters of description; busy and time-off intervals |
| `files_recent`, `files_search {query}`          | files with links (OneDrive search includes shared files)                    |
| `files_read_text {id}`, `files_changes`         | a document's text; what changed since the last call (per account)           |

Every tool takes an optional `account` (an address) and otherwise reaches every granted account. With several, each event and file carries `account`. Offered to an agent with a grant on a connected account, or that names the account in agent.md `connectors:` (then the first call asks, listing the accounts each connector covers). IDs carry the kind: `outlook-calendar:<id>`; a tool reading one asks each account of that kind in turn.

## Nandi and the calendar

Every hour by default (`set_calendar_interval`, 15 minutes to 24 hours), `workspace::check_calendars` reads each account's granted calendar feed and hands every change to Nandi in **one** run (source `calendar_check`, conversation `calendar:<uuid>`), only when there is something. The run gets only the notes tools, `calendar_*` and Nandi's work tools (`orchestrator::data_run_allows`), and events sit in `<calendar-data>` (untrusted). Its agent.md › Calendar keeps `meetings.md`, `time-off.md` and `suggestions.md`.

**Suggestions and corrections** (`notes/corrections.rs`): `- [ ] …` lines in `suggestions.md` are accepted (ticked) or dismissed (removed) on My notes; both are remembered in `corrections.md`. Saving a note from My notes that drops or changes a cited line (`(from …)`, `(calendar…)`) adds "Removed from <note>: …" there. The agent.md reads `corrections.md` first and never adds those back.

## Tests

| What                                                                                                                        | Where                                                       |
| --------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------- |
| Studio scaffold → publish to a file:// registry → install on a second Nandi → pause → Allow → revoke → Don't allow → policy | `src-tauri/src/connector_hub_suite.rs`                      |
| Allow once lasts for the run                                                                                                | same                                                        |
| Mock Graph and Google: per-account grant and keys, one run per calendar check, cursors, tools naming accounts, GET only     | `services/workspace/tests.rs`                               |
| 0.2's own calendar and drive connections move under their accounts                                                          | `services/workspace/keys_from_0_2.rs`                       |
| Any MCP server: pinning, needs this computer, keyring-only values, inactive imports, problems                               | `connectors/any_mcp_tests.rs`, `domain/mcp_server_tests.rs` |
| OAuth discovery, registration, refresh with `resource`, the token never in a container                                      | `connectors/mcp_oauth_tests.rs`                             |
| Format, entry, declaration, grants, policies, suggestions                                                                   | unit tests in each module                                   |
