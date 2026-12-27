# Sign-in: Company Identity First, Keys Last

Nandi is for teams. Model calls and coding agents sign in with what the
user already has from their company: a Claude account login (Team or
Enterprise) or AWS (SSO, SAML, assume-role). A pasted API key is the last
resort.

Two rules shape this:

- **Agents' code runs only in the sandbox container.** A
  `runtime: claude-code` agent runs Claude Code inside `nandi-harness`, not
  on this computer. Only connectors and pilots reach outside, through
  Nandi.
- **No host config folder is mounted into the container.** `~/.claude`
  and `~/.aws` stay on the host. The container gets only what one session
  needs to sign in, through its environment.

## Coding agents in the container

What the host signs a Claude Code session's model calls with
(`runtime_router::claude_code_access`, `bedrock_access`), in order. None
of it enters the container: the CLI calls the egress proxy with its
session's proxy token, and the proxy adds the credential ("Model
passthrough" in `egress.md`).

1. **The team's or agent's Bedrock choice** (`.nandi/llm.yaml`
   `provider: bedrock`, or `runtime_config.provider: bedrock`). The host
   resolves the AWS profile with the AWS SDK's own chain (SSO cache, SAML
   or `credential_process` helpers, assume-role, keys) and signs each call
   with SigV4 (`aws_auth::bedrock_upstream`). The container gets only
   `CLAUDE_CODE_USE_BEDROCK=1`, `CLAUDE_CODE_SKIP_BEDROCK_AUTH=1`,
   `AWS_REGION` and the proxy URL. An expired SSO session fails the run
   with `aws sso login --profile <p>`.
2. **Claude Code's own setup** (`claude_code::host_upstream`): Foundry, a
   gateway token or key in its settings, else the host login's access
   token. The token comes from `CLAUDE_CODE_OAUTH_TOKEN`, else
   `~/.claude/.credentials.json`, or on macOS the `Claude
Code-credentials` keychain item. It must have 15+ minutes left. The
   refresh token never leaves the host.
3. **Nandi's Anthropic key**, only when 2 found nothing.

Why not mount `~/.claude` or `~/.aws` read-only: Claude Code writes to its
folder and refreshes its login there, so a read-only mount breaks it on
the first refresh. A writable one lets the container rotate the host's
refresh token and sign the host out. It would also expose every
transcript and project in it. SAML and `credential_process` helpers
aren't in the image, and the SSO cache can't refresh read-only.

## Nandi's own model calls

Studio, chat, compaction, and native agents' turns go through `llm`. A
`claude:` model goes through Claude Code's sign-in when it can sign in
(`llm::claude_route::sign_in`), else the Anthropic key. With nothing else
set up, every call uses Claude Code's sign-in (`llm_keys::usable_model`).

Only the CLI route needs Claude Code and Node installed
(`harness::claude_sdk::usable`). A direct route works with neither on the
machine, and with no `~/.claude` folder (a key in the environment counts).
`llm_keys::has_access` (model picker, fallback, Studio) and
`claude_sign_in` (the Settings line, onboarding) ask `sign_in` too, so a
Claude model is offered exactly when a call can go. A subscription with
no Claude Code installed is not offered, and the no-model message says
to add a key or install Claude Code and sign in.

`llm::claude_route::choose` (pure) picks the way, in one place:

| Claude Code is set up with                                    | Route                                                  |
| ------------------------------------------------------------- | ------------------------------------------------------ |
| The team's Bedrock choice (`.nandi/llm.yaml`), or its Bedrock | Direct HTTP to Bedrock `invoke`, SigV4 on the host     |
| Foundry, a gateway token (`ANTHROPIC_AUTH_TOKEN`) or a key    | Direct HTTP to the Messages API with that credential   |
| A Claude subscription sign-in, or Vertex                      | The `claude` CLI through the Agent SDK bridge (below)  |

- The direct route (`llm::claude_http`) starts no process, sends Nandi's
  tools as real `tools` and reads `tool_use` blocks back, with real token
  counts. The credential is added on the host by
  `ModelUpstream::signed_post`, the same signing the egress model proxy
  uses (`claude_code::configured_upstream`, `aws_auth::bedrock_upstream`).
  It reaches no container. The text arrives in one piece, not streamed.
- Nandi never sends a subscription token itself (owner, 2026-12-27):
  `claude_http` refuses one, also one pasted into Claude Code's settings
  as a key or gateway token (`sk-ant-oat…`); `choose` keeps the CLI for it.
- Network: the system's proxy and trust store (reqwest), plus the
  `HTTPS_PROXY`, `NO_PROXY` and `NODE_EXTRA_CA_CERTS` in Claude Code's
  settings, as the CLI would follow them (`claude_http::NetSettings`).
  Connect bound 15 s, whole call 300 s, no redirects. A stopped turn drops
  the request.
- The LLM audit entry records `route: "http"` or `"cli"`
  (`host_load::note_route`).
- Model names: Claude Code's `ANTHROPIC_DEFAULT_{OPUS,SONNET,HAIKU}_MODEL`
  when set. Bedrock needs an ID: the model when it is one, else that
  default, else the team's `model` or `ANTHROPIC_MODEL`. With none, the
  call keeps the CLI, which resolves its own aliases.
- Errors read like the CLI's (`Claude Code: …`). A 401 or 403 says
  "authentication failed", so a run's blocker reads it as a sign-in
  problem.
- Tests: `claude_route` (route per sign-in kind), `claude_http` (a fake
  provider on loopback: tool round trip, Bedrock SigV4, errors) and
  `llm::tests` (dispatch with a fake host).

The CLI route:

- `claude_sdk::complete` runs `runtimes/claude-sdk/bridge.mjs` under the
  user's Node. It uses the Claude Agent SDK
  (`@anthropic-ai/claude-agent-sdk`, pinned) with the user's own `claude`
  executable. The SDK is installed on first use into
  `~/.nandi/local/runtimes/claude-sdk` with `npm install --omit=optional`,
  without its bundled CLI.
- A call is a plain completion: `tools: []`, `mcpServers: {}` with
  `strictMcpConfig`, `settingSources: []` (no hooks, no project files),
  one turn, in an empty folder. Nothing an agent wrote runs on the host.
- Sign-in follows the same order: the team's Bedrock choice passes
  `CLAUDE_CODE_USE_BEDROCK=1`, `AWS_PROFILE`, and `AWS_REGION`, and Claude
  Code resolves the profile from `~/.aws` itself. Otherwise Claude Code
  signs in its own way.
- Nandi's tools are described in the system prompt, and the model calls
  them with `<tool_call>{"name", "arguments"}</tool_call>` blocks
  (`llm::claude_code`). Nandi runs them as it does for every provider.
- Model names map to Claude Code aliases (`claude-opus-5` → `opus`), which
  resolve to what the user's plan or Bedrock offers.

### Host load (corporate laptops)

Endpoint security scans every process a laptop starts, so launches cost more than their size. `services/host_load.rs` measures them:

- Each LLM audit entry (`llm` log) carries `route` (`cli` for the Claude Code bridge, `http` for a direct request) and, on `cli`, `spawn_ms` (time until the bridge is ready).
- Detection (`harness::detection::VersionCache`) asks a CLI for `--version` only when its file's size or modified time changed, after 6 hours, or from the Detect button (`HarnessService::detect_now`). It runs at startup, every 30 minutes and on window focus (`health_monitor::window_focused`, at most once a minute).
- Model calls through the bridge run at most 2 at a time (`claude_sdk::MAX_CONCURRENT_CALLS`); extra calls wait in order. The bridge's environment carries `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1` and `DISABLE_AUTOUPDATER=1` (`claude_sdk::QUIET_ENV`).
- The machine checklist polls every 30 s while open and the window is in front (`useWindowActive`).
- `record_launch(kind)` counts host process launches (`llm-bridge`, `harness-version`, `machine-probe`) and logs the counts once an hour at info level ("Host process launches in the last N min").

## The free tokens (trial)

A new user can try Nandi before setting up a model: Nandi's trial
gateway (private repo `nandi-cloud/trial-gateway`) holds the DeepSeek key and counts tokens
(`services::llm_trial`). **The app holds no key**: nothing is baked into
builds, no CI secret, no fallback.

- **Allowance:** 100,000 tokens (input + output) per computer on
  `deepseek:deepseek-flash` only, shared by the Nandis on it (the machine
  hash, `identity::machine_id`). Once linked to the person's connected
  email, all their computers share one 100,000. The gateway is the only
  counter: the app keeps none, and Settings shows what `GET /v1/trial`
  says (`get_free_trial_account`).
- **Last resort:** `llm_keys::usable_model` tries the user's own keys and
  sign-ins first. The trial runs only when nothing else works, only on
  the host, never in a container.
- **Off once the user has their own model:** the first time a key, a
  Claude Code sign-in, or Ollama as the default works, the trial turns
  off for good (`nandi.trial.deepseek.mode = off`). Saving a key turns it
  off even after the user turned it back on.
- **Back on by choice:** Settings › Models › Free tokens › **Use free
  tokens** (`set_free_trial`) works unless the gateway said the tokens are
  used up. It leaves the default model alone and stays the last resort:
  the user's own key or sign-in still wins (owner decision 8, 2026-11-14).
- **Only in a build that has it:** there is no gateway URL in code.
  `NANDI_TRIAL_GATEWAY_URL` at build time (the release workflow's
  repository variable, `releases.md` "Features a build turns on") or at
  run time (staging, a local gateway) turns the trial on
  (`llm_trial::gateway::configured_url`). Without it `llm_trial::init`
  sets up nothing and `llm_trial::offered()` is false: `DefaultModelStatus.trial`
  is `null`, so onboarding and Settings › Models show no free tokens, the
  model never falls back to the trial, and the help guide hides its topic
  (`"needs": "freeTrial"` in `help/guide.json`). A trial switch an earlier
  version left in the keychain changes nothing. With a URL the trial is
  set up at start with the instance ID.
  Tests never reach it: they see only a trial they set on their thread
  (`llm_trial::use_test_trial`, usually a fake axum gateway).

### Signing

Each request carries `X-Nandi-Instance` (the instance ID),
`X-Nandi-Key` (the device's Ed25519 public key, `relay::device_keys`, made
on first use and pinned by the gateway like the relay pins it),
`X-Nandi-Machine` (this computer's salted hash, `identity::machine_id`,
the trial's salt; pinned with the key), `X-Nandi-Time` (epoch ms) and
`X-Nandi-Signature` (`DeviceKeys::sign`) over:

```text
nandi-trial-v2\n<METHOD>\n<path>\n<instance>\n<machine>\n<time>\n<hex sha256(body)>
```

The body is serialized once and those bytes are hashed, signed and sent.
Signed times always go up (the gateway refuses replays).
`gateway_tests::the_signing_string_matches_the_gateway` pins the
gateway's own golden string.

### Calls and errors

- `POST /v1/chat/completions`: `deepseek::request_body` on the trial
  model, no bearer key; the answer is DeepSeek's stream, read by
  `deepseek::read_stream`.
- The trial path doesn't use the DeepSeek adapter's retries. A
  `Retry-After` of 10 s or less on `trial_busy`, `rate_limited` or
  `upstream_busy` is waited out once; longer ones are reported.
  `stale_time` adjusts the clock by `serverTime` and signs again once.
- `GatewayError::user_message` turns each code into a sentence with what
  to do (used up, not enough left, paused until about when, rate limited,
  too many devices, clock, key or machine mismatch, model busy or
  refused, linking).
- What the gateway last said is kept in memory (`Trial::note`): used up,
  paused until `Retry-After`, unreachable for a minute. While any holds
  the trial isn't offered, `effectiveModel` is `null`, and the Ask box
  answers from the help guide (`machine-readiness.md`) without waiting on
  a timeout.

### Linking computers (no sign-in)

There is no sign-in button. When a mailbox connects, the free trial
links to the person in the background (`llm_trial::link_soon`), and
`get_free_trial_account` links first whenever it finds the computer
unlinked while an email is connected. Linking is `POST /v1/link
{idToken}` with a fresh ID token of the identity's mailbox
(`identity::fresh_id_token`); the gateway checks it and moves the
computer's usage to the person once. Settings shows "Linked to <email>",
or that the tokens count for this computer until an email is connected.

## This Nandi's identity (the connected email)

`services::identity` (no sign-in screens anywhere):

- **Captured at connect:** the mail sign-in asks for `openid email
profile`, so its token endpoint returns an ID token, kept with the
  sign-in in the keychain (`oauth::StoredToken.id_token`; a refresh
  replaces it). `email::connect` calls `identity::lock_from_mail`: the
  verified email (Gmail: `email` with `email_verified`; Outlook:
  `preferred_username`, the UPN or personal sign-in address, never
  Microsoft's settable `email` claim) and the name.
- **Locked:** the first one stays in `config.json` `identity`
  (`VerifiedIdentity {provider, email, name, lockedAt}`); connecting
  another mailbox later doesn't change it. Settings › Account shows it
  read-only (`get_verified_identity`).
- **Proved once per service:** the public relay's join and the trial's
  link send `identity::fresh_id_token` (the kept ID token while it has 5
  minutes left, else one from renewing the mail sign-in; it must still
  name the locked email). The service checks it against the provider's
  keys, audience = the build's mail client ID, and pins the device key
  to the email; after that the key alone proves the person.
- **Machine ID** (`identity::machine_id`): Windows `MachineGuid`, macOS
  `IOPlatformUUID`, Linux `/etc/machine-id` (or `/var/lib/dbus/
machine-id`), sent only as `hex(SHA-256("nandi-machine-v1\n<salt>\n<id>"))`
  with salt `nandi-relay` or `nandi-trial`, so the two services' hashes
  of one computer can't be matched. The relay caps Nandis and accounts
  per computer with it; the gateway counts free tokens per computer.
  Both keep it only as an HMAC under a key of their own.

## What the UI shows

`HarnessHealth.auth` (`detection::auth_of`) names the sign-in without
secrets: `subscription` (with plan and organization), `bedrock` (with
profile and region), `vertex`, `azure`, `gateway`, or `apiKey`.

- **Settings › Runtimes**: per card, whether it runs in the sandbox (image
  built), what it signs in with, and whether that reaches the sandbox.
  Ready means both. An expired SSO session shows the `aws sso login`
  command, and Re-check sign-in detects again. A key is only offered as
  "Use an API key instead".
- **Settings › Cloud credentials › Sign-in**: the profile picker, and
  the sign-in each profile has: **Log in** (`aws sso login`, or `aws login`
  for a `login_session` profile where the CLI has it), **Replace keys** for
  an access-key profile. **Add SSO profile** and **Add access keys** set
  up new ones (below).
- **Settings › Models**: `DefaultModelStatus.claudeSignIn` says which
  sign-in Claude calls use. With one, the Anthropic key form waits behind
  "Use an API key instead".

## Setting up AWS profiles

`aws_auth::setup`. Nandi still writes no AWS file itself: the AWS CLI
does, on whatever files it uses (`AWS_CONFIG_FILE`, `~/.aws`).

- **Access keys**: `aws configure --profile <name>` with the four answers
  on stdin (key ID, secret, region, output). The secret is never on a
  command line, in a log, or in `Debug` (`KeyProfileInput`). A blank
  region keeps the profile's.
- **SSO** (IAM Identity Center), three steps:
  1. `start_aws_sso_setup`: SSO OIDC `RegisterClient` (public client
     "Nandi") and `StartDeviceAuthorization` for the start URL. The UI
     opens the verification page with the code filled in.
  2. `poll_aws_sso_setup`: `CreateToken` at the interval AWS asked for
     (+5s after a SlowDown). Once approved, the SSO portal API lists the
     accounts and roles (first 100 accounts). The token lives only in
     memory and is dropped then.
  3. `finish_aws_sso_setup`: only an account and role from that list.
     `aws configure set` writes `sso_start_url`, `sso_region`,
     `sso_account_id`, `sso_role_name`, `region`, `output`. Then the UI
     runs `aws sso login` for the profile (a second, one-click approval),
     because the SDK reads the sign-in from the CLI's cache.
- `aws configure set` can't write `sso-session` sections (it writes the
  value into `[default]`), so new profiles use the profile's own `sso_*`
  keys. The CLI and the SDK both read them; they don't refresh the token
  on their own, so the user logs in again when it expires.
- **`aws login`** (console sign-in): profiles with `login_session` are
  `consoleLogin`. `AwsCliInfo.supportsLogin` asks the CLI (`aws login
help`), not its version. The SDK resolves them with aws-config's
  `credentials-login` feature.
