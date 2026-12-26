# Egress Proxy

Agent containers reach the outside world only through the host's egress proxy (`src-tauri/src/services/egress/`). It listens on `127.0.0.1:11435` (another free port when that one is taken) and, on a Linux engine, on Docker's bridge gateway too (below).

## The agents' network

Every agent container (Nandi's tool sandbox and the coding agents' one) joins only `nandi-agents`, a Docker network created `--internal`: no route to the internet or the host. Its one way out is the `nandi-egress` relay (`egress/relay.rs`), on that network and on Docker's default bridge, which forwards `nandi-egress:11435` to `host.docker.internal:<proxy port>`. The relay decides nothing; the proxy authenticates every request by its token. A process that ignores `HTTPS_PROXY` gets nowhere.

```text
agent ──nandi-agents──▶ nandi-egress:11435 ──bridge──▶ host proxy (127.0.0.1:11435)
```

- The relay runs from the image starting an agent (`relay.py` in `nandi-runtime`, `relay.mjs` in `nandi-harness`), read-only, no capabilities, no env. It's recreated when the proxy took another port (label `org.nandi.egress.target`).
- Where the relay reaches the proxy: Docker Desktop (Windows, macOS) forwards `host.docker.internal` to the host's loopback. On a Linux engine `host-gateway` is the default bridge's gateway (`172.17.0.1` usually), so `relay::ensure_ready` reads it (`docker network inspect bridge`) and `egress::listen_on_bridge_gateway` binds the proxy's port on that one address as well, once per address, before the relay starts. Never `0.0.0.0` or another interface; the token check stays the guard. Nothing happens when this process runs no proxy or the relay is pointed at another process's port; an address that isn't the host's (Docker Desktop for Linux keeps the bridge in its VM) is skipped; any other bind failure stops the agent from starting.
- A home other than `~/.nandi` gets its own network and relay, `nandi-agents-<tag>` and `nandi-egress-<tag>` (`relay::agent_network`, `relay::relay_container`), so two Nandis never share or replace each other's relay. Agents still dial `nandi-egress`: the relay joins its home's network with that alias (`RELAY_HOST`).
- A pre-existing `nandi-agents` that isn't internal is refused, not used.
- The LiteLLM gateway is not on `nandi-agents`. Coding agents reach it only through the proxy's `/anthropic` route (see "Model passthrough").
- Stdio MCP connectors run in their own container on `nandi-agents` too (`connectors/mcp.rs`, `Placement::Container`). Their proxy identity is `connector:<id>` (`ProxyTokens`, issued when the container starts). They may reach the package registries (`registry.npmjs.org`, `pypi.org`, `files.pythonhosted.org`) and the hosts in their `config.network` list in `connectors.yaml`, nothing else. A connector runs on the host only for agents whose policy lists it in `connectors.run_on_host`.
- Settings' "Test harness" session runs on `nandi-agents` like a run (`runtime_router::plan_test_session`). Its proxy identity is `harness-test:<harness id>` (`harness::test_identity`): it has no `network.allow`, so it reaches only its model route while the session is open, and its token is revoked when the test ends.
- Coding agents' own model calls go to the proxy's model routes, never through the tunnel (see "Model passthrough"). Only Claude Code on Vertex from its own settings still needs a model host (`runtime_router::model_hosts`, allowed while the run lasts by `egress::allow_session_hosts`).

| Route                          | Module           | What it does                                             |
| ------------------------------ | ---------------- | -------------------------------------------------------- |
| `POST /llm`                    | `llm_proxy.rs`   | LLM completions with host-held provider keys             |
| `/anthropic/v1/messages`, …    | `model_proxy.rs` | A harness CLI's model calls; the host adds the key       |
| `/bedrock/model/{id}/{action}` | `model_proxy.rs` | Bedrock calls the host signs with SigV4 (`sigv4.rs`)     |
| `/openai/v1/responses`, …      | `model_proxy.rs` | Codex's model calls; the host adds the OpenAI key        |
| `POST /aws/{service}/{action}` | `aws_proxy.rs`   | AWS calls as the agent's identity (MVP: S3 Get/Put/List) |
| `POST /fetch`                  | `http_proxy.rs`  | HTTP requests to hosts in `network.allow`; Lock box keys |
| `CONNECT host:443`             | `tunnel.rs`      | HTTPS tunnels for tools that honor `HTTPS_PROXY`         |

## Model passthrough

Harness CLIs (Claude Code, Codex) never hold a provider credential. Each
speaks its provider's own API to the proxy, with the session's proxy token
where the key would go (`services/egress/model_proxy.rs`):

| CLI and provider               | Container env                                                                                                                           | The host adds                             |
| ------------------------------ | --------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------- |
| Claude Code: key, subscription | `ANTHROPIC_BASE_URL=http://nandi-egress:11435/anthropic`, token in `ANTHROPIC_AUTH_TOKEN`                                               | `x-api-key`, or the subscription bearer   |
| Claude Code: team gateway      | the same                                                                                                                                | the gateway's token                       |
| Claude Code: LiteLLM gateway   | the same                                                                                                                                | the master key                            |
| Claude Code: Foundry           | `CLAUDE_CODE_USE_FOUNDRY=1`, `ANTHROPIC_FOUNDRY_BASE_URL=…/anthropic`, token in `ANTHROPIC_FOUNDRY_API_KEY`                             | the Foundry key                           |
| Claude Code: Bedrock           | `CLAUDE_CODE_USE_BEDROCK=1`, `CLAUDE_CODE_SKIP_BEDROCK_AUTH=1`, `ANTHROPIC_BEDROCK_BASE_URL=…/bedrock`, token in `ANTHROPIC_AUTH_TOKEN` | a SigV4 signature, or the Bedrock API key |
| Codex                          | a `nandi` model provider at `…/openai/v1` (`-c` overrides), token in `OPENAI_API_KEY`                                                   | the OpenAI key                            |

- **The plan holds the upstream.** `runtime_router` decides each session's `ModelAccess`: the `ModelRoute` the CLI is told (no secret) and the `ModelUpstream` the host signs with. `execute_harness_run` and the test session open it with `ModelSessions::open` and the guard closes it when the session ends.
- **Refusals.** A missing, wrong or revoked token gets 401. A token whose session is closed, or open on another API, gets 403. A path that isn't a model call gets 404, so LiteLLM's admin routes stay out of reach although the host holds the master key.
- **Bedrock is signed on the host.** STS could narrow only long-term keys, and SSO keys can't be narrowed without a role, so the host signs each call as the user's own identity instead (`sigv4::AwsSigner`, keys re-resolved before they expire). Nothing AWS goes into the container.
- **LiteLLM virtual keys** need a Postgres database in v1.102.0. The per-session proxy token gives the same isolation without one.
- **Not supported in the container:** Gemini CLI (no route yet: each of its sign-ins would put a credential in), a ChatGPT login and Azure OpenAI for Codex, Vertex for Claude Code.
- Calls are audited to `egress.log` as `llm` entries (method and path, no query).

## Rules

- **Identity comes from the token.** Every route needs the per-container proxy token (`Authorization: Bearer`, or the Basic password for `CONNECT`). A body `agent_id` that names another agent is refused with 403.
- **Capabilities are re-read per request** from the agent's agent.md, so edits apply immediately. Anything not listed is denied.
- **Secrets never leave the host or reach the logs.** The long-term AWS key stays in the keychain (`nandi.aws.access_key`, `nandi.aws.secret_key`, `nandi.aws.region`). `Debug` output redacts it, and so does the status UI (`AKIA…WXYZ`). Audit entries drop URL query strings and userinfo.
- **Redirects are returned, not followed**, so a redirect can't lead outside the allowlist.
- `aws`, `fetch`, and `tunnel` requests (allowed or denied) are appended to `~/.nandi/local/logs/egress.log`. LLM calls keep going to `llm.log`.

## agent.md capabilities

```yaml
aws:
  mode: proxy # default. `keys`: the container fetches scoped, short-lived keys from the host (see Keys mode)
  services:
    - service: s3
      actions: [GetObject, PutObject, ListObjects]
      resources: ['arn:aws:s3:::reports', 'arn:aws:s3:::reports/*']
network:
  allow:
    - host: api.github.com
      methods: [GET] # omit for any method
    - host: '*.example.com' # subdomains only
    - host: 'localhost:8080' # non-default port
```

- `host: '*'` allows any site (still through the proxy, still audited).
- Users set the hosts on the agent page (Settings › Internet access: none, a list, or any site; `NetworkAccess.tsx`) or with **Allow** on a blocked request in Settings › Internet access (`useAllowSite`). Both save through `repo_save_agent`, which edits hosts only: each kept host keeps its `methods`.
- Omitting `methods` allows any method; omitting `resources` allows any resource of the listed actions.
- `ListObjects` is authorized by IAM's `s3:ListBucket` on the **bucket** ARN, so list both `arn:aws:s3:::bucket` and `arn:aws:s3:::bucket/*`.
- **Tunnels can't see methods** inside TLS, so `CONNECT` is allowed only for hosts whose rule has no `methods` limit. Method-limited hosts must use `/fetch`. Tunnels go to port 443 unless the rule names a port. `keys` agents can also tunnel to `*.amazonaws.com`.
- Parsed capabilities are stored in `agent_state.capabilities` (on start and snapshot) and returned as `AgentSnapshot.capabilities` for the Permissions panel.

## AWS sessions

`CredentialsManager::session(agent_id, profile, policy, duration, usage)` picks the agent's identity, in order:

1. `aws.profile` in its agent.md (chosen on the agent's Settings tab).
2. The keychain key (Settings → Cloud credentials → Access key).
3. The sign-in profile there (`AWS_PROFILE`, else the SDK's default chain).

Profiles resolve on the host through `aws_auth::agent_keys` (the same SDK chain Bedrock uses), wired in at start-up with `set_sign_in`.

- **Long-term keys** (the keychain key, or a profile's static keys) go through STS **GetFederationToken**, so no role ARN is needed. The session gets the intersection of the key's permissions and a session policy generated from the agent's grants (`Capabilities::session_policy`).
- **Temporary keys** (SSO, assume-role, `credential_process`) can't call GetFederationToken, and narrowing them would need a role to assume. They're used as they are for `SessionUse::Proxy` only: the proxy's grant check is then the only one. A keys-mode agent with temporary keys needs `aws.role` (AssumeRole with the session policy), or it doesn't start and says why.

Sessions are cached per `(agent_id, sha256(policy), profile)` until 60s before they expire, with whether they're narrowed: a proxy-only session is never handed to a container. Changing the key or region clears the cache. The region is the key's (Settings) or the profile's.

- Proxied calls use 1-hour sessions. With long-term keys, AWS enforces the grants a second time, after the proxy's own check.
- Keys-mode sessions last `aws.session_minutes` (30 to 60, default 60; botocore refreshes at 15 minutes left and fails under 10). They never enter the container as environment or files: see Keys mode.

## Keys mode

A `mode: keys` container holds no AWS key (`services/egress/aws_helper.rs`, `aws_credentials.rs`).

| Piece                               | What it does                                                                                                                                                                                                                                         |
| ----------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `~/.nandi/local/aws-helper/`        | Written by the host (only when it changed): `config`, the launcher `nandi-aws-creds` (POSIX `sh`) and `nandi-aws-creds.py` (standard library only). Bound read-only at `/agent/aws`. Source: `runtimes/nandi-aws-creds/`                             |
| `AWS_CONFIG_FILE=/agent/aws/config` | One `[default]` profile: `credential_process = /bin/sh /agent/aws/nandi-aws-creds`, `retry_mode = standard`, `max_attempts = 10`. No host profile, SSO setting or `credential_process` line is ever written. `AWS_SHARED_CREDENTIALS_FILE=/dev/null` |
| `GET /aws/credentials?agent=<id>`   | Bearer proxy token. 401 without a valid token or when the sign-in expired (`EXPIRED_MESSAGE`), 403 for another agent's name, an identity with `:` in it (browser pilots, connectors), an agent not in keys mode, or no usable grant, 502 otherwise   |
| Reply                               | `credential_process` JSON: `Version`, `AccessKeyId`, `SecretAccessKey`, `SessionToken`, `Expiration`. The session is cached per agent, and handed out only while more than 20 minutes remain, so the SDK always has time to refresh                  |
| `EgressState::container_env`        | Still issues a session at start (a missing sign-in fails the start with the reason, and the first fetch finds it cached), but returns only the config pointers and `AWS_REGION`, `AWS_DEFAULT_REGION`                                                |

Every call to the route is written to `egress.log` as target `credentials`, with no key material.

## Container environment

`runtime::start_container` takes its proxy env from `EgressState::container_env`; harness containers get the same (`egress::proxy_env`, through `runtime_router::plan`):

| Variable                                    | Value                                     |
| ------------------------------------------- | ----------------------------------------- |
| `NANDI_LLM_PROXY`, `NANDI_LLM_PROXY_URL`    | `http://nandi-egress:11435/llm`           |
| `NANDI_LLM_PROXY_TOKEN`                     | Per-container proxy token                 |
| `NANDI_AWS_PROXY`                           | `http://nandi-egress:11435/aws`           |
| `NANDI_FETCH_PROXY`                         | `http://nandi-egress:11435/fetch`         |
| `HTTPS_PROXY`, `HTTP_PROXY` (and lowercase) | `http://nandi:<token>@nandi-egress:11435` |
| `NO_PROXY`, `no_proxy`                      | `nandi-egress,localhost,127.0.0.1`        |
| `PIP_INDEX_URL`, `PIP_TRUSTED_HOST`         | Only with a pip registry set (below)      |
| `NPM_CONFIG_REGISTRY`                       | Only with an npm registry set (below)     |

## Package registries

Settings › Package registries (`package_registries:` in settings.yaml) names the company's pip index and npm registry, each with a Lock box entry: an API key, a token, or a login set up for HTTP basic (an Artifactory user and token). `egress::registry_proxy` forwards them; the entry never enters a container.

| Step          | What happens                                                                                                                                                                             |
| ------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Container env | `PIP_INDEX_URL=http://pip.nandi.internal/simple/`, `NPM_CONFIG_REGISTRY=http://npm.nandi.internal/`: no credentials                                                                      |
| Request       | pip and npm send plain HTTP to `HTTP_PROXY` in absolute form, with the proxy token as `Proxy-Authorization` (407 without it)                                                             |
| Opt-in        | The agent's own `network.allow` names `pip.nandi.internal` or `npm.nandi.internal` (a `*` rule doesn't count). 403 otherwise                                                             |
| Methods       | GET and HEAD only                                                                                                                                                                        |
| Paths         | Package paths only: pip index pages and package files, npm metadata and tarballs. No `..`/`.` segments, no npm `/-/` API, no other registry API                                          |
| Token         | `lock_box::release_for_registry`, judged as `nandi:registries`: sites, allowed agents and lock level apply; Ask is refused at once. https on 443 only                                    |
| Kept          | One release per agent and registry for 15 minutes (one decision record per install), dropped when the box locks. Every file is in the egress log                                         |
| Redirects     | Followed on the registry's own host, to a package path only. Another host (a CDN) is refused with the reason                                                                             |
| Replies       | The registry's absolute URLs (npm `dist.tarball`, pip `href`s) point back at the virtual host; every form of the entry is hidden in headers and in every reply that isn't a package file |

- `*.nandi.internal` must never be in `NO_PROXY`.
- The environment is fixed when a container starts: restart an agent after changing the registries.
- pip (`requests`) and npm 10 (`@npmcli/agent`, `http-proxy-agent`) send a proxy URL's user and password as `Proxy-Authorization`, so no `.npmrc` or `pip.conf` is written. If an npm version doesn't, the fallback in the design is a reverse-proxy path `/registry/npm/` with the per-container token from the environment.
- An entry must list "Package registries" (`nandi:registries`) among its agents and be Open or Locked: a download has no run to ask in. Settings checks this on save (`lock_box::check_registry_entry`).
- Docker uses the person's own `docker login` on the host.

### Build tokens

A build or tool install gets a temporary proxy token (`build:<purpose>:<id>`, revoked when it ends). It reaches only the pip and npm virtual hosts: every other route (`/llm`, model passthrough, `/aws/*` and SigV4, `/fetch`, CONNECT) answers 403 for it. If a registry is set and the proxy isn't running, builds fail instead of using the public registries. Output of a build or install hides the token.

The token is in the `HTTP_PROXY` build argument. bollard sends build arguments in the request's query string, so a Docker daemon with debug logging may log the short-lived token. It is dead once the build ends.

## Testing

Handlers take injectable dependencies (capability loader, AWS executor, STS issuer), so `cargo test` covers authentication, allow/deny decisions, STS caching and expiry, redaction, and a real `CONNECT` tunnel through the server, all without AWS or Docker.
