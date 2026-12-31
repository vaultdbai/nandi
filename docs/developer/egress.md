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

| Route                          | Module               | What it does                                              |
| ------------------------------ | -------------------- | --------------------------------------------------------- |
| `POST /llm`                    | `llm_proxy.rs`       | LLM completions with host-held provider keys              |
| `/anthropic/v1/messages`, …    | `model_proxy.rs`     | A harness CLI's model calls; the host adds the key        |
| `/bedrock/model/{id}/{action}` | `model_proxy.rs`     | Bedrock calls the host signs with SigV4 (`sigv4.rs`)      |
| `/openai/v1/responses`, …      | `model_proxy.rs`     | Codex's model calls; the host adds the OpenAI key         |
| `POST /aws/{service}/{action}` | `aws_proxy.rs`       | AWS calls as the agent's identity (MVP: S3 Get/Put/List)  |
| `ANY /aws/sigv4/{*rest}`       | `aws_sigv4_proxy.rs` | The AWS endpoint of proxy-mode SDKs and CLIs (Proxy mode) |
| `POST /fetch`                  | `http_proxy.rs`      | HTTP requests to hosts in `network.allow`; Lock box keys  |
| `CONNECT host:443`             | `tunnel.rs`          | HTTPS tunnels for tools that honor `HTTPS_PROXY`          |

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
- **Resolved once, judged, pinned** (`address.rs`, for `CONNECT`, `/fetch` and web search's `read_page`). After the allowlist, the host's name is resolved on the host and each address judged; the connection goes only to the addresses kept, never resolving again:

  | Address (`domain/net_guard.rs`)                          | Reached when                                                  |
  | -------------------------------------------------------- | ------------------------------------------------------------- |
  | Public                                                   | the rules allow the host                                      |
  | Private network: RFC 1918, CGNAT, IPv6 unique-local      | a rule names the host exactly (`wiki.corp.example`) or the IP |
  | This computer: loopback, unspecified                     | a rule names the IP and port (`127.0.0.1:8080`)               |
  | Never reachable: link-local (169.254.169.254), multicast | a rule names the IP                                           |

  A port on this computer is allowed by one rule only, `127.0.0.1:<port>` (Settings › Internet access › "Allow a port on this computer", `site_pattern::local_port_entry`, or Always allow on a site card). Even then `pick` never reaches Nandi's own ports (the server, the proxy: `address::nandi_ports()`, read at runtime, the server's noted by `note_server_port` at startup) or Docker's API (`2375`, `2376`, `net_guard::refused_local_port`), so a hand-edited agent.md can't get around it. The proxy dials from the host, and `resolve` turns `localhost` and `host.docker.internal` (a container's name for the host, whose loopback Docker Desktop forwards to) into `127.0.0.1`, so the rule lands on the host port the person named; `Capabilities::as_address` lets a rule for `127.0.0.1:3000` cover those names.

  ✅ `wiki.corp.example` → `10.1.2.3`: reached. ❌ `*.corp.example` or `*` → `10.1.2.3`: refused, "Add the exact name … or name the IP". A wildcard also matches names like `10-0-0-1.nip.io` that point anywhere, so only an exact name stands for "this internal site". An exact rule counts only when it allows the use: the request's method for `/fetch`, no `methods` limit for a tunnel (`Capabilities::names_host_exactly`).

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
    - host: '*.example.com' # example.com and every name under it, any port
    - host: 'localhost:8080' # that port only
```

Site patterns have one definition, `services/domain/site_pattern.rs`, used by every place a site is authorised (`network.allow`, the Lock box's sites, a login's site, always-allowed sign-ins, the browser pilot's sites). `*.example.com` covers `example.com` and any number of names in front of it, never `evilexample.com`. A rule with no port covers any port; with a port, only that port. Exceptions: bare `*` covers only the default port unless it names one, and `Capabilities::names_address` (the only way an internal or loopback address is reached) matches the address and port exactly. A wildcard never reaches localhost or an internal address (`address::reachable` refuses them unless a rule names the address). A pasted address (`https://foo.example.com:8443/x`) is reduced to its host (and port, for `network.allow`) when saved.

- `host: '*'` allows any site (still through the proxy, still audited).
- Users set the hosts on the agent page (Settings › Internet access: none, a list, or any site; `NetworkAccess.tsx`) or with **Allow** on a blocked request in Settings › Internet access (`useAllowSite`). Both save through `repo_save_agent`, which edits hosts only: each kept host keeps its `methods`.
- Omitting `methods` allows any method; omitting `resources` allows any resource of the listed actions.
- `ListObjects` is authorized by IAM's `s3:ListBucket` on the **bucket** ARN, so list both `arn:aws:s3:::bucket` and `arn:aws:s3:::bucket/*`.
- **Tunnels can't see methods** inside TLS, so `CONNECT` is allowed only for hosts whose rule has no `methods` limit. Method-limited hosts must use `/fetch`. A rule with no port allows a tunnel to any port; with a port, to that port only (`tunnel_port` maps 443 to the default). `keys` agents can also tunnel to AWS endpoints (`*.amazonaws.com`, `*.amazonaws.com.cn`, `*.api.aws`); proxy-mode agents never can (see Proxy mode).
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

## Proxy mode

A `mode: proxy` agent with grants gets Nandi's AWS endpoint instead of keys (`aws_sigv4_proxy.rs`, `aws_helper::proxy_config_text`). Its SDKs and CLIs call the endpoint; the host checks each call and signs it again.

|                       | Proxy mode (default)                                                                | Keys mode                                                     |
| --------------------- | ----------------------------------------------------------------------------------- | ------------------------------------------------------------- |
| Keys in the container | Placeholders: they only name the agent's proxy token                                | None stored; short-lived scoped keys fetched as the SDK needs |
| Checked per call      | Service, region, action, resources (by the proxy), then the session policy (by AWS) | The session policy only (by AWS)                              |
| Changing actions      | A card per call, run once on approval                                               | Left out of the session policy unless `allow_changes`         |
| Fits                  | SDK scripts, the CLI, a few calls                                                   | Terraform and other tools that make many calls (no cards)     |

| Piece                                     | What it is                                                                                                                                                                                                                                                          |
| ----------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `AWS_CONFIG_FILE=/agent/aws/proxy-config` | `[default]`: `endpoint_url = http://nandi-egress:11435/aws/sigv4`, `retry_mode = standard`, `max_attempts = 10`, checksums `when_required`, and `s3 =` with `addressing_style = path` and `multipart_threshold = 32MB`. In the same read-only folder as keys mode's |
| `AWS_ENDPOINT_URL`                        | The same endpoint (boto3 1.28+, CLI v2.13+, Go SDK v2, Terraform AWS 5.x)                                                                                                                                                                                           |
| `AWS_ACCESS_KEY_ID`                       | `nandi-<sha256(token)[..16]>` (`placeholder_access_key_id`)                                                                                                                                                                                                         |
| `AWS_SECRET_ACCESS_KEY`                   | The agent's proxy token, already in `NANDI_LLM_PROXY_TOKEN`: no new secret                                                                                                                                                                                          |
| `AWS_REGION`, `AWS_DEFAULT_REGION`        | The agent's first `aws.regions` entry, else the key's region in Settings. The config holds none, so one file serves every agent                                                                                                                                     |
| Also                                      | `AWS_SHARED_CREDENTIALS_FILE=/dev/null`, `AWS_EC2_METADATA_DISABLED=true`, `AWS_SDK_LOAD_CONFIG=1`                                                                                                                                                                  |

- **No AWS call at start.** A proxy-mode agent starts signed out (its model tools may not need AWS). Each call through the endpoint says what's missing: "log in again", "pick a role".
- **Each call:** the SigV4 signature is checked with the token (who, and nothing changed), the scope's service must be in the service table (`sts`, `iam`, `kms` never), the region in `aws.regions`, the action granted. The upstream host comes from the table, never from the request.
- **Resources.** Grants with `resources` are checked against every ARN the call names (`aws_sigv4_proxy::JSON_RESOURCE_KEYS`, `EC2_RESOURCE_PARAMS`):

  | Service | Checked                                                                                                                                                                                                                                        |
  | ------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
  | S3      | Bucket and key from the path: `arn:aws:s3:::bucket/key`. A `*` in a key is that character, never a pattern                                                                                                                                     |
  | EC2     | `InstanceId(.N)`, `VolumeId(.N)`, `AllocationId(.N)`, from the query and the body                                                                                                                                                              |
  | Logs    | `logGroupName(s)`, `logGroupIdentifier(s)` (`:*` dropped), `destinationArn`                                                                                                                                                                    |
  | Batch   | `jobQueue(s)`, `jobId`, `jobs`, `arrayJobId`, `multiNodeJobId`, `jobDefinition(s)` (`name:revision`), `computeEnvironment(s)`, each `computeEnvironmentOrder[].computeEnvironment`, `schedulingPolicyArn`, `arns`, the ARN in `/v1/tags/{arn}` |

  Names become ARNs in the account and partition of `aws.role`: queues, jobs, compute environments and EC2 IDs are letters, digits, `-` and `_` only; log groups add `.`, `/` and `#`. **Fails closed:** any other parameter that names a resource (`…Id`, `…Arn`, `…Identifier`, at any depth, or any ARN value), a value that is a number, null or an empty list, a body read as CBOR or with a key twice, or a name without a role makes the call's resource unknown: it matches only grants without resources.

- **Route tables.** S3: `ListBuckets`, `ListObjects(V2)`, `GetBucketLocation`, `HeadBucket`, `GetObject`, `HeadObject`, `PutObject`, `DeleteObject` (no ACLs, policies, copies, batch deletes or multipart uploads). Batch: its describe, list, submit, terminate, cancel, job definition, job queue, compute environment and scheduling policy paths, and tags. Grants may name the API action or the IAM action that authorizes it: `ListBuckets` or `ListAllMyBuckets`, `ListObjectsV2` or `ListBucket`, `HeadBucket` or `ListBucket`, `HeadObject` or `GetObject`. The session policy holds only IAM names (`s3:GetObject`, never `s3:HeadObject`).
- **Changing actions** (`aws_action_kind`) hold the call for a card in the agent's current run (tool `aws_call`): service, action, region, resources, the parameters as a table (secret-looking values hidden), the signed `x-amz-*` headers, and a warning when the run is unattended or the agent has other runs. The SDK's retry joins the same card; an approval runs that call once. No current run: refused.
- **Nothing on the card is cut silently.** The table shows 50 parameters of 300 characters each; a cut value says how many characters it lost, and the table how many rows. **Show full request** has the whole request (method, path, every parameter or the pretty JSON body, secret-looking values still hidden by name, control characters spelled out) up to 64 KB, with the same count past that. An S3 object's bytes are never shown.
- **Size.** One request carries at most 32 MiB (`MAX_REQUEST_BYTES`), and multipart uploads are refused. The generated config sets the CLI's `multipart_threshold = 32MB`; boto3's `upload_file` switches to multipart above 8 MB, so an agent sets `TransferConfig(multipart_threshold=32 * 1024 * 1024)` or uses `put_object`.
- **Path style.** botocore and the CLI read `addressing_style = path` from the config. Other SDKs need it in code: `forcePathStyle: true` (JavaScript v3), `o.UsePathStyle = true` (Go v2), `.forcePathStyle(true)` (Java v2).
- **No way around it.** A proxy-mode agent's `CONNECT` to `*.amazonaws.com`, `*.amazonaws.com.cn` or `*.api.aws` is refused whatever `network.allow` says (`Capabilities::allows_tunnel`), so an SDK that ignores `AWS_ENDPOINT_URL` fails instead of reaching AWS directly.

## Container environment

`runtime::start_container` takes its proxy env from `EgressState::container_env`; harness containers get the same (`egress::proxy_env`, through `runtime_router::plan`):

| Variable                                                 | Value                                     |
| -------------------------------------------------------- | ----------------------------------------- |
| `NANDI_LLM_PROXY`, `NANDI_LLM_PROXY_URL`                 | `http://nandi-egress:11435/llm`           |
| `NANDI_LLM_PROXY_TOKEN`                                  | Per-container proxy token                 |
| `NANDI_AWS_PROXY`                                        | `http://nandi-egress:11435/aws`           |
| `NANDI_FETCH_PROXY`                                      | `http://nandi-egress:11435/fetch`         |
| `HTTPS_PROXY`, `HTTP_PROXY` (and lowercase)              | `http://nandi:<token>@nandi-egress:11435` |
| `NO_PROXY`, `no_proxy`                                   | `nandi-egress,localhost,127.0.0.1`        |
| `PIP_INDEX_URL`, `PIP_TRUSTED_HOST`                      | Only with a pip registry set (below)      |
| `UV_DEFAULT_INDEX`                                       | Only with a pip registry set: uv and uvx  |
| `NPM_CONFIG_REGISTRY`                                    | Only with an npm registry set (below)     |
| `YARN_NPM_REGISTRY_SERVER`, `YARN_UNSAFE_HTTP_WHITELIST` | Only with an npm registry set: yarn 2+    |

## Package registries

This computer's own npm, pip and uv config is the primary source ([Host config](#host-config)). Settings › Package registries (`package_registries:` in settings.yaml) is an override: it names the company's pip index and npm registry, each with a Lock box entry: an API key, a token, or a login set up for HTTP basic (an Artifactory user and token). `egress::registry_proxy` forwards them; the entry never enters a container.

| Step          | What happens                                                                                                                                                                                                                                                                     |
| ------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Container env | `PIP_INDEX_URL=http://pip.nandi.internal/simple/`, `NPM_CONFIG_REGISTRY=http://npm.nandi.internal/`: no credentials                                                                                                                                                              |
| Request       | pip and npm send plain HTTP to `HTTP_PROXY` in absolute form, with the proxy token as `Proxy-Authorization` (407 without it)                                                                                                                                                     |
| Opt-in        | The agent's own `network.allow` names `pip.nandi.internal` or `npm.nandi.internal`, or the public host the registry replaces (`pypi.org`, `files.pythonhosted.org`, `registry.npmjs.org`, `registry.yarnpkg.com`). A `*` rule doesn't count. Connectors always do. 403 otherwise |
| Public hosts  | While a registry is in effect, `CONNECT` to the public hosts it replaces is refused for everyone (`registry_proxy::public_host_refusal`), whatever `network.allow` says. A trailing dot (`pypi.org.`) is the same host                                                           |
| Methods       | GET and HEAD only                                                                                                                                                                                                                                                                |
| Paths         | Package paths only: pip index pages and package files, npm metadata and tarballs. No `..`/`.` segments, no npm `/-/` API, no other registry API                                                                                                                                  |
| Token         | `lock_box::release_for_registry`, judged as `nandi:registries`: sites, allowed agents and lock level apply; Ask is refused at once. https on 443 only                                                                                                                            |
| Kept          | One release per agent and registry for 15 minutes (one decision record per install), dropped when the box locks. Every file is in the egress log                                                                                                                                 |
| Redirects     | Followed on the registry's own host, to a package path only. Another host (a CDN) is refused with the reason                                                                                                                                                                     |
| Replies       | The registry's absolute URLs (npm `dist.tarball`, pip `href`s) point back at the virtual host; every form of the entry is hidden in headers and in every reply that isn't a package file                                                                                         |

- `*.nandi.internal` must never be in `NO_PROXY`.
- The environment is fixed when a container starts: restart an agent after changing the registries.
- pip (`requests`) and npm 10 (`@npmcli/agent`, `http-proxy-agent`) send a proxy URL's user and password as `Proxy-Authorization`, so no `.npmrc` or `pip.conf` is written. If an npm version doesn't, the fallback in the design is a reverse-proxy path `/registry/npm/` with the per-container token from the environment.
- An entry must list "Package registries" (`nandi:registries`) among its agents and be Open or Locked: a download has no run to ask in. Settings checks this on save (`lock_box::check_registry_entry`).
- Docker uses the person's own `docker login` on the host.

### Host config

`egress::host_registries` finds the files and `domain::host_registries` parses them (pure: text and an env map in, values out). First match wins:

| Tool | Environment                                               | User file                                        | Global file                                   |
| ---- | --------------------------------------------------------- | ------------------------------------------------ | --------------------------------------------- |
| npm  | `NPM_CONFIG_REGISTRY` (any case), `NPM_CONFIG_USERCONFIG` | `~/.npmrc`                                       | `<prefix>/etc/npmrc`                          |
| pip  | `PIP_INDEX_URL`, `PIP_CERT`, `PIP_CONFIG_FILE`            | per OS `pip.conf` / `pip.ini` (see `candidates`) | per OS                                        |
| uv   |                                                           | `~/.config/uv/uv.toml`, Windows `%APPDATA%/uv`   | `/etc/uv/uv.toml`, Windows `%PROGRAMDATA%/uv` |

- One Python upstream serves pip and uv: pip's config, else uv's. `extra-index-url` is found and noted in Settings, not used yet.
- npm's global file is found from `NPM_CONFIG_PREFIX`/`PREFIX` or the usual folders: Nandi doesn't run `npm config get globalconfig`.
- A `registry=` or index that is a public default (`registry.npmjs.org`, `pypi.org`) or Nandi's own virtual host is ignored: no company registry.
- Logins found: npm `//host/path/:_authToken`, `_auth`, `username` with `_password` (base64), `${VAR}` from Nandi's own environment only (an unset one drops the setting, with a note); a login in the pip or uv URL (`https://user:pass@host/`); `~/.netrc` for pip. They are `HostSecret`s: never in `Debug`, zeroed on drop.
- A login travels only as `Authorization` from the proxy: `registry_proxy::host_login` sends one only over https and only to the registry it was found for (`host_upstream` compares the URL). A login on an `http` registry is refused with the reason. A registry with no login is used without one. The egress log says `using ~/.npmrc`.
- `ProxyContext::registries` is the effective set: `HostRegistries::effective(override)`. A host upstream is a `RegistryUpstream` with an empty `entry` (`found_on_host`). `ProxyContext::host` holds what the files said, for the logins and scopes.
- The detector keeps its answer until a file's modified time or a watched variable changes, so a rotated token works without restarting an agent.
- `strict-ssl=false` and `trusted-host` are ignored with a note: the proxy always checks TLS. Client certificates, keyring providers and project files aren't read.
- Scoped npm registries (`@scope:registry`, host config only): the proxy routes `/@scope%2fname` and `/@scope/name` to the scope's registry with its own login, and rewrites its tarball URLs to `npm.nandi.internal/.scope/<scope>/...`. An override in Settings is one upstream for every package, so scopes then don't apply.

### Company CA (slice 2.9i)

When the host config names a CA (npm `cafile`, pip `cert`, or `SSL_CERT_FILE` in Nandi's environment, which uv reads), or Settings does (`package_registries.ca_file`, which wins), and a pip or npm registry is in effect, `egress::company_ca` does three things:

| Where                                   | What                                                                                                                                                                                                                                                                                                                                                                                                                 |
| --------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| The registry proxy                      | `company_ca::client` adds the CA to the roots of the client that makes the registry hop (the system roots stay). Rebuilt when the file's bytes change.                                                                                                                                                                                                                                                               |
| Agent, harness and connector containers | The checked certificates, written by Nandi to `~/.nandi/local/company-ca/<sha256 prefix>.pem`, are bound read-only at `/etc/nandi/company-ca.pem`. `proxy_env` sets `NODE_EXTRA_CA_CERTS` to it. Never the person's own file: it can't change between check and mount. A copy is written once and never replaced (Windows refuses to replace a mounted file); older copies are removed when no container holds them. |
| Nandi's images                          | `/opt/nandi/company-ca.sh` (the runtime image's entrypoint, called by the harness entrypoint, or put first by Nandi for a connector) joins the system bundle and the CA into `$HOME/.nandi/ca-bundle.pem` in the home tmpfs. Nandi sets `SSL_CERT_FILE`, `REQUESTS_CA_BUNDLE`, `CURL_CA_BUNDLE`, `PIP_CERT` and `GIT_SSL_CAINFO` to it (`ContainerCa::bundle_env`).                                                  |

- `domain::company_ca::check_pem` runs first: PEM text of `CERTIFICATE` blocks only, at most 1 MB. A `PRIVATE KEY` anywhere, any other block type, a header line, bad base64 or a block that doesn't parse as an X.509 certificate refuses the file. What goes on is a new PEM file of the checked certificates alone: text between the blocks is left out. A refused file is logged and left out; Settings shows why (`HostRegistriesFound.company_ca.problem`), and saving a Settings file that fails is refused (`company_ca::check_settings_file`) with only "couldn't read" or "isn't a certificate file": any path can be named over `/api/rpc`, so the answer says nothing of the file's contents. The details go to the log.
- Nandi sets these variables itself, so `agent::TLS_ENV` still refuses them from an agent.
- A business image (`image:` or `base_image:` on an agent) gets the file and `NODE_EXTRA_CA_CERTS` but not the bundle variables, which point at a file only Nandi's images make: it keeps its own certificate bundle. Another connector image is the same.
- One CA file serves every registry. When npm, pip and uv name different files the first (npm, pip, uv) is used and Settings says so.
- The sandbox suite (`a_company_ca_is_trusted_in_a_container`) runs `curl` and Python against an https server signed by a test CA, with and without the joined bundle.
- Raising `SANDBOX_VERSION` to 7 means the app pulls `sandbox-7` images; the three Dockerfiles carry the label and `company-ca.sh`. CI publishes them (see [images.yml](../../.github/workflows/images.yml)).

### Move to Lock box

Settings › Package registries › "Found on this computer" offers **Move to Lock box** for a registry whose login came from a host file (`registry_settings::move_to_lock_box`, RPC `move_host_registry_to_lock_box(kind)`). The RPC takes `pip` or `npm`, never a token: Nandi reads the login again on the host, makes a Lock box entry (`Token`, or a `Login` for HTTP basic) bound to the registry's host, open to `nandi:registries`, `Open`, and sets Settings' override to the registry's URL and that entry. The host file is not edited. If saving the override fails, the new entry is deleted. The box must be unlocked.

### Build tokens

The host's Claude Agent SDK install (`harness::claude_sdk::install`) is a user too: with an npm registry set it runs the host `npm install` through the proxy (`BuildRegistries::host_npm_env`: `npm_config_registry`, `npm_config_proxy`, `npm_config_https_proxy`, `npm_config_noproxy` in the environment, plus `--@anthropic-ai:registry` on the command line), and fails closed when the proxy isn't running.

A build or tool install gets a temporary proxy token (`build:<purpose>:<id>`, revoked when it ends). It reaches only the pip and npm virtual hosts: every other route (`/llm`, model passthrough, `/aws/*` and SigV4, `/fetch`, CONNECT) answers 403 for it. A step uses only the registry it fetches from (`build_registries::Needs`): the layer build's `pip install` needs the pip registry, the Claude Code install (`npm ci`) the npm one. With pip set and npm not, the tool install runs as before, with no proxy session. If the registry a step needs is set and the proxy isn't running, the step fails instead of using the public registries. Output of a build or install hides the token.

The token is in the `HTTP_PROXY` build argument. bollard sends build arguments in the request's query string, so a Docker daemon with debug logging may log the short-lived token. It is dead once the build ends.

## Testing

Handlers take injectable dependencies (capability loader, AWS executor, STS issuer), so `cargo test` covers authentication, allow/deny decisions, STS caching and expiry, redaction, and a real `CONNECT` tunnel through the server, all without AWS or Docker.
