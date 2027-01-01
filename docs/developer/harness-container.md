# Harness Container

Agents with a harness `runtime:` run their CLI in `ghcr.io/vaultdbai/nandi-harness:sandbox-7`
(`runtimes/nandi-harness/`). It is Node plus the pinned harness CLIs, and
nothing of Nandi's own: no tool server. The CLI's model writes files and
runs commands with the CLI's built-in tools, and they execute in this
container against the agent's workdir.

Native agents keep using `ghcr.io/vaultdbai/nandi-runtime:sandbox-7` (the MCP tool server). The
two images are independent.

## Get the images (pull only)

Users never build an image. Both images are public on GitHub's container registry, published by `.github/workflows/images.yml`, and the app pulls what an agent needs the first time it needs it (`services/images/`).

| Tag           | When it's pushed                               | Who uses it                      |
| ------------- | ---------------------------------------------- | -------------------------------- |
| `sandbox-<N>` | Every publish; `<N>` is the Dockerfile's label | The app (pinned, never `latest`) |
| `main`        | Pushes to main that touch `runtimes/`          | Trying an unreleased image       |
| `<X.Y.Z>`     | A `v*` tag (the app version)                   | Pinning a release                |
| `latest`      | A `v*` tag                                     | People, not the app              |

- **One image service:** `images::ensure(SandboxImage)` is the only way the app gets one of its images: here and labelled for this sandbox, else pull the pinned tag (size and progress on `images://pull`), then check `org.nandi.sandbox` again. `runtime::start_container`, `runtime_router` (harness runs), the harness Test button and the connectors' containers all call it. A new image (say `nandi-connectors`) is a new `SandboxImage` variant (its tag and build context) and nothing else.
- **Size first:** `images::registry::download_size` reads the image's compressed size for this platform from the registry (an anonymous token from its `WWW-Authenticate` challenge) before the pull, so the UI says "Download now (450 MB)". Offline it's `None`, and the progress counts the layers seen.
- **Progress:** `images://pull` carries `{ image, build, line, progress: { doneBytes, totalBytes }, finished, error }`, progress at most every 250 ms. Settings › Models & runtimes shows it, and `SandboxProgressToasts` shows one toast per job, whichever view is open.
- **Every pull is the host's `docker pull`** (`images/pull.rs`): the person's `~/.docker/config.json` logins and credential helpers, the daemon's proxy and CA apply, and Nandi reads none of them. The reference is pulled exactly as written, never rewritten to a company registry: the company's Docker setup redirects it. Layers, `image:` and `base_image:`, connector images, the LiteLLM gateway and the headless browser all use `pull::pull`. `daemon.json` `registry-mirrors` covers only `docker.io`, so a blocked `ghcr.io` needs IT (the error says so).
- **Failure:** `pull::classify` is the one classifier. Each message names the image and one next step: `docker login <host>`, the VPN, the company root certificate for Docker, or "Your company's Docker setup doesn't reach ghcr.io. Ask IT to allow ghcr.io/vaultdbai or route it through the company registry." (Try again in the panel and the toast). It never falls back to a build.
- **Pulled when missing:** `egress::relay::ensure_ready` first calls `images::ensure` for the relay's own image (a reset or a pilot start with no runtime image still comes back). The gateway's LiteLLM image and the headless browser's image are pulled at launch; the pilot's Install calls `browser::install_image`, never a shell command. A third-party image (a connector's `image:`, LiteLLM) is present when `pull::is_here` says so: it has no Nandi label.
- **Names in one place:** `runtime::DEFAULT_RUNTIME_IMAGE` and `runtime::HARNESS_IMAGE` (`ghcr.io/vaultdbai/<name>:sandbox-<SANDBOX_VERSION>`). Raise `SANDBOX_VERSION` and the Dockerfiles' `LABEL org.nandi.sandbox` together; a test checks they match. Sandbox 7: the images join a company CA into the home tmpfs (`company-ca.sh`). Sandbox 6: the harness image lost Claude Code and gained the tools volume below.
- **Build here (advanced, optional):** Settings › Models & runtimes › Advanced › "Build the sandboxes on this computer". The contexts are compiled into the app, and the build tags the same name, so the rest of the app doesn't care which. Nothing requires it.
- **Labels:** `org.opencontainers.image.source`, `title`, `description`, `licenses` (`Apache-2.0`; the CLIs in the harness image keep their own Apache-2.0 licences), `vendor=VaultDB.ai`, and `org.nandi.built-by` (the app version).
- **Platforms:** `linux/amd64` for now. Nandi Cloud (v2) needs arm64 too: add it when a native arm64 runner is available (QEMU makes the harness build slow).
- **Signing:** neither image is signed yet. Cosign verification and digest pinning are planned in the workspace task `task-x-v1-sandbox-images.md`.
- A business's own image needs no Dockerfile: the person chooses it as the agent's `base_image:` and Nandi adds its layer on top. See [An agent's own image](#an-agents-own-image).

## An agent's own image

An agent's tools run in Nandi's runtime image unless its agent.md says otherwise. The person chooses in **Settings › Image** or in **New agent** (`AgentImageChooser`, `agent-image-model.ts`).

| agent.md            | Who sets it              | What Nandi does at container start                                                    |
| ------------------- | ------------------------ | ------------------------------------------------------------------------------------- |
| neither             | the default              | `images::ensure(SandboxImage::Runtime)`                                               |
| `image: <ref>`      | a pack, or a ready image | Pulls it when missing, checks `org.nandi.sandbox`. Never builds it                    |
| `base_image: <ref>` | the person's own image   | Pulls it when missing, then builds Nandi's layer on top as `nandi-agent-image:<hash>` |

- **One entry point:** `runtime::agent_image` calls `images::layer::ensure_for_agent`, which runs `resolve_ready` or `resolve_base` against `ImageService` (Docker; a fake in the tests). The two keys exclude each other (`domain::agent::ContainerSpec`), and `domain::agent::image_ref` checks a reference before it reaches Docker.
- **The layer** (`layer::DOCKERFILE`) builds `FROM` the base's image ID. It adds the tool server (`/opt/nandi/app.py`, `mcp`), `python` on the `PATH`, uid 1000, `/agent/skill` and `/agent/workdir`, git, curl and jq when the package manager can, the sandbox label and the manifest `/etc/nandi/image.yaml`. It sets Nandi's own `ENTRYPOINT ["sleep", "infinity"]` and clears `CMD`, so the base's start never runs. The manifest records the base's `entrypoint` and `cmd` for reference only.
- **Rebuilt only when needed:** the tag hashes the base's image ID, `LAYER_VERSION`, `SANDBOX_VERSION` and the files the layer copies. A new base (pulled again) or a Nandi update with a new layer is a new tag. A base that already carries the sandbox label runs as it is.
- **Trust:** pulls run the host's `docker pull -- <ref>`, so a private registry uses the person's own `docker login` and Nandi keeps no secret. The build gets only the proxy variables. No Docker socket, no credentials, no tenant data in the image. The build is for this machine's architecture: a base for another OS or CPU is refused before the build.
- **Problems:** each failure is a `ProblemCode::AgentImageFailed` in Inbox (source `agent-image:<agent>`) with what to do: not found, not signed in to the registry, wrong platform, no shell, no Python 3.10 with pip, the build failed, or an `image:` without the sandbox. Progress and the end stream as `images://agent` (`{reference, line, finished, error}`), shown as a toast.
- **The list:** `list_local_images` returns the tagged images on this machine, newest first, without Nandi's own layered tags, each with `nandiReady`.
- CLI runtimes (`claude-code`, `codex`, `gemini-cli`) still run in the harness image; the chooser says so.

## Ports an agent opens

`ports: [3000]` in agent.md (at most 5, each 1 to 65535, no duplicates: `domain::agent::container_ports`) opens container ports on this computer, for a dev server or a preview. The person sets them under **Settings › Image** or in **New agent** (`AgentPortsField`, `agent-ports-model.ts`).

- The agent container is only on the internal `nandi-agents` network, so Docker can't publish its ports. `services::agent_ports::open_for` starts one relay container per port (`relay.py` from `nandi-runtime`, named `<agent container>-port-<port>`) on the default bridge and the agent's network. It publishes **127.0.0.1 only** (`BIND_ADDRESS`, `SandboxSpec::loopback_port`), never 0.0.0.0, and forwards in to the agent's port. The agent gains no way out.
- The host port is the container port when it's free on 127.0.0.1, else one the OS picks (`choose_host_port`). The mappings live in memory; `get_agent_ports` returns them (`{containerPort, hostPort, url}`), and the Settings field shows "Container 3000 → http://127.0.0.1:53124".
- A port that can't open is logged and left out; it never fails the run. `runtime::stop_container` removes the relays (`close_for`, by the label `org.nandi.port-for`).

## Agent pages

An agent shows its results as web pages it writes into `pages/` in its work folder (`/agent/workdir/pages` in the container, created at container start). `services::agent_pages` serves them read-only from Nandi's web server:

```text
http://127.0.0.1:<web port>/pages/<agent>/<page token>/<path>
```

| Rule                | How                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| ------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Token-gated         | `page_token`: SHA-256 over the web token and the agent ID (32 hex). The route skips the web token (`http/auth.rs`, `is_agent_page`) and checks this one instead, in constant time                                                                                                                                                                                                                                                       |
| Its own folder only | `resolve`: plain names only (no `..`, drive, backslash or NUL, after `%`-decoding). The real path, symlinks and junctions followed, must stay inside `pages/`                                                                                                                                                                                                                                                                           |
| Read-only           | `GET` and `HEAD`; a folder means its `index.html`; 20 MB at most                                                                                                                                                                                                                                                                                                                                                                        |
| Nothing reaches out | `CSP`: `sandbox allow-scripts` (an opaque origin: no cookies, no Nandi storage), `default-src 'none'`, scripts, styles and images from the page only, `connect-src 'none'`, no forms, frames or plugins. Plus `nosniff`, `no-referrer`, `no-store`                                                                                                                                                                                      |
| Nowhere to go       | No popups. A tab that opens an HTML or SVG page gets Nandi's `wrapper` (`WRAPPER_CSP`: no script, `frame-src 'self'`), which frames the page in `<iframe sandbox="allow-scripts">` at `?nandi-frame`. The frame gets the page with `FRAMED_CSP` (framed by this server only). So the page can't move the tab, open a popup or navigate its frame to another site. `Load::of` picks the answer from `Sec-Fetch-Dest` and the frame query |

- **`show_page { path }`** (host tool, offered to every agent that has `write_file`): checks the page exists and returns its address. Its description is the one place the agent learns where pages go. With a browser pilot the answer says to open it with `browser_navigate`; otherwise to give the person the link.
- **The agent's own browser** may open its own pages and nothing else on the computer: `browser::call` skips the allowed-sites check only when `agent_pages::own_page` matches (127.0.0.1 or localhost, the web port, this agent's prefix and token). The browser sends loopback through the egress proxy (`<-loopback>`), and the proxy answers those requests itself (`egress::agent_page`), only for the requesting identity's own pages. Another agent's pages, Nandi's API and any other local port stay refused. The same holds for the agent's own open ports (`agent_ports::own_port`, host port on 127.0.0.1): the proxy forwards them itself (`egress/own_port.rs`): any method with a body up to 20 MB (a Dash callback is a `POST`), headers without hop-by-hop ones and `Cookie`, a streamed reply capped at 20 MB (an event stream uncapped) without `Set-Cookie` and with `nosniff`, no referrer and `X-Frame-Options: DENY`, and `CONNECT` to the own port as a byte tunnel for WebSockets (Streamlit, Gradio, Jupyter). Only this agent's own ports; what the page loads from elsewhere goes through the agent's allowed sites and cards.
- **A run's own files:** `runs/<run id>/` next to `pages/` (`services/run_outputs.rs`), created at run start; the run prompt names it and the link form `nandi://run/<id>/files/<name>` (the chat renders a `RunFileChip`). `respond` serves `_runs/<id>/...` from that folder (its own prefix, so an agent's `pages/runs/` stays a page folder) with the same CSP and the same containment (`resolve`), so a page opens through `open_agent_page` in the agent's browser. `list_run_files` skips symlinks and anything whose real path leaves the folder.
- **The app:** `get_agent_pages_url` returns the index address once `pages/index.html` exists; Settings › Image shows **Open its pages** (`AgentPagesLink`). **Open** on a page or a port goes to `open_agent_page` (`pilots::tools::open_page`): the agent's visible `browser` pilot navigates to it, never the system browser (an agent's output must not reach out unproxied). If the pilot isn't listed, installed or allowed the error says so and the UI offers **Allow its browser** (`useOpenAgentPage`).

## What's in the harness image

| Package                     | Version | Licence    | ACP command             |
| --------------------------- | ------- | ---------- | ----------------------- |
| `@openai/codex`             | 0.163.0 | Apache-2.0 | (driven by `codex-acp`) |
| `@zed-industries/codex-acp` | 0.16.0  | Apache-2.0 | `codex-acp`             |
| `@google/gemini-cli`        | 0.64.0  | Apache-2.0 | `gemini --acp`          |

Plus git, ripgrep, Python 3 and uv (for connectors' `uvx` servers). Keep the versions in the Dockerfile and in `services/harness/*.rs` in step.

```bash
docker build -t ghcr.io/vaultdbai/nandi-harness:sandbox-7 runtimes/nandi-harness
docker run --rm ghcr.io/vaultdbai/nandi-harness:sandbox-7 codex --version
docker run --rm ghcr.io/vaultdbai/nandi-harness:sandbox-7 gemini --version
# No Claude Code in the image:
docker run --rm ghcr.io/vaultdbai/nandi-harness:sandbox-7 sh -c 'ls /usr/local/lib/node_modules'
```

## Claude Code: the tools volume

Claude Code is **not** in the image. Anthropic's licence (`SEE LICENSE IN README.md`, its Commercial Terms) doesn't clearly allow redistributing it. The same goes for the Claude Agent SDK (`@anthropic-ai/claude-agent-sdk`, same terms), which the Apache-2.0 ACP adapter `@agentclientprotocol/claude-agent-acp` depends on: the SDK ships the Claude Code binary. So the adapter stays out too. The image ships only their lockfile, `runtimes/nandi-harness/claude-code/package-lock.json`, and the user's computer fetches them from npm on first use (`services/images/tools.rs`):

| Step      | What happens                                                                                                                                                                                                                                               |
| --------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| First use | A one-off harness container (as `node`, read-only root, `--cap-drop=ALL`, Docker's default network, the host's proxy variables by name) runs `install-tools.sh claude-code`: `npm ci` from the lockfile into the volume `nandi-tools-claude-code-<12 hex>` |
| Integrity | `npm ci` checks every package against the lockfile's `sha512` hashes. The script then writes the lockfile's sha256 to `.nandi-ready`                                                                                                                       |
| Check     | Once per app session, a `--network=none` container reads `.nandi-ready` and compares it with the app's embedded lockfile                                                                                                                                   |
| Runs      | `--mount type=volume,source=nandi-tools-claude-code-<hex>,target=/opt/nandi-tools/claude-code,readonly` (`adapter::Placement.tools`). The image's `PATH` starts with its `node_modules/.bin`. The root filesystem stays read-only                          |
| Update    | A new lockfile is a new volume name (its hash). After an install, the bundle's other volumes (label `org.nandi.tools=claude-code`) are removed; one still in use stays                                                                                     |

- The adapter runs the SDK's bundled Claude Code (`@anthropic-ai/claude-agent-sdk-linux-<arch>`), never a separate `@anthropic-ai/claude-code` package. So the lockfile pins `claude-agent-acp@0.93.0` and, through it, SDK 0.3.300 (Claude Code 2.1.300). The script removes the musl build npm also installs (the image is glibc).
- `images::tools::ensure` is called by `runtime_router::sandbox_ready` for `runtime: claude-code` (the run waits; progress on `images://tools`), by the harness Test button, and by Settings' **Get it now** / **Try again** (`install_tools`).
- The user accepts Anthropic's terms when they sign in to Claude Code, as before.
- To bump: change `ACP_VERSION` in the `services/images/tools.rs` tests and `claude-code/package.json`, then regenerate the lockfile in a container (`npm install --package-lock-only` in `node:22.20.0-bookworm-slim` with the folder mounted). A test checks the three agree and that every entry has an integrity hash.

## How a session runs

```text
docker run -i --rm --init --name nandi-harness-<tag>-<agent>
  --cap-drop=ALL --security-opt=no-new-privileges --pids-limit=512
  --user=<agent user> --read-only --tmpfs=/tmp:… --tmpfs=/home/node:…,uid=…,gid=…
  -e HOME=/home/node -e USER=node
  -w /agent/workdir -v <workdir>:/agent/workdir
  [-v nandi-tools-claude-code-<hex>:/opt/nandi-tools/claude-code:ro]
  --network=nandi-agents -e NAME ... ghcr.io/vaultdbai/nandi-harness:sandbox-7 <acp command>
```

- stdin/stdout carry ACP (JSON-RPC, one message per line); stderr is kept
  (last 20 lines, never logged) to explain failures.
- Credentials are passed as `-e NAME` with no value. Docker reads the value
  from the `docker` process's own environment, so secrets never appear in a
  command line, a file, or a log.
- `--rm`: the CLI's home directory (sessions, caches) dies with the
  container.
- The root filesystem is read-only. `/tmp` and the home directory are
  tmpfs, so only the workdir and shared folders outlive the container.
- Codex's own OS sandbox can't nandi in Docker, so `codex-config.toml` sets
  `sandbox_mode = "danger-full-access"`. The container is the sandbox. The
  file sits in `/opt/nandi`; `entrypoint.sh` copies it into the home tmpfs
  on each start.
- The image carries `LABEL org.nandi.sandbox`. An image below
  `runtime::SANDBOX_VERSION` is pulled again before use (Settings › Models
  & runtimes shows "From an older Nandi").
- Agents never run on the host: `placement: host` in older files is
  ignored (`runtime_router::plan`) and rewritten to `container` on save.
- A harness session has no host placement and no default one:
  `adapter::Placement` is the container (image, name, network, limits),
  and every `HarnessConfig` names it. Only Nandi's own tool-less Claude SDK
  bridge runs a process on the host (`claude_sdk`, `adapter::spawn_piped`),
  and only for a Claude subscription sign-in or Vertex: other sign-ins go
  over direct HTTP (`llm::claude_route`, see `sign-in.md`).

## Credentials stay on the host

The container has no `~/.aws`, `~/.claude`, `~/.codex`, or `~/.gemini`,
and no provider key in its env. It gets the session's proxy token, and its
CLI calls its model through the egress proxy, which adds the real
credential on the host ("Model passthrough" in `egress.md`). What the
host signs with, in order:

- **Bedrock**: the user's AWS identity from their AWS config (SSO, static
  keys, assume-role, credential_process), signing each call with SigV4,
  else `AWS_BEARER_TOKEN_BEDROCK`.
- **Claude Code's own setup**: Foundry, a gateway token or key in its
  settings, else a subscription: `CLAUDE_CODE_OAUTH_TOKEN` (from
  `claude setup-token`), else the access token of the host's sign-in
  (`~/.claude/.credentials.json`, or the macOS keychain item
  `Claude Code-credentials`) while it has 15+ minutes left. The refresh
  token never leaves the host.
- **Anthropic and OpenAI keys, last**: Nandi's Anthropic key only when
  Claude Code has nothing of its own; for Codex, Nandi's OpenAI key, else
  `CODEX_API_KEY` or `OPENAI_API_KEY` from Nandi's environment.
  With nothing to sign in with, a container run is refused before it
  starts.
- **Not supported in the container**: Gemini CLI, a ChatGPT login and
  Azure OpenAI for Codex, Vertex for Claude Code.

The order and the reasons (no mounts of `~/.claude` or `~/.aws`) are in
`sign-in.md`. `HarnessHealth.auth` names the sign-in, and
`containerAuthenticated` says whether it reaches the container. Settings ›
Runtimes shows both, and Ready means the container can run and sign in.

**`max_turns`.** ACP has no turn limit, and a harness run is one ACP prompt
however many steps the CLI takes. `execute_harness_run` counts tool calls
(each is another model request) against `runtime_config.max_turns`, else
agent.md `max_turns` (default 50), and sends `session/cancel` and fails
the run when it goes over.

## LiteLLM gateway (third-party Bedrock models)

Claude Code speaks Anthropic Messages. For Llama, Mistral, DeepSeek, Nova,
and others on Bedrock, Nandi runs the official LiteLLM image
(`ghcr.io/berriai/litellm:v1.102.0`, `services/harness/gateway.rs`):

- Container `nandi-litellm` on the `nandi-harness` network, published on
  `127.0.0.1:4000`. Another `NANDI_HOME` gets its own: `nandi-litellm-<instance tag>`
  on a free loopback port (`GatewayHome`), its config under its own home, its
  own master key and AWS identity. A home only ever removes its own gateway.
  The `nandi-harness` network stays shared (created if missing)
- Config rendered from `litellm-config-template.yaml`. Model aliases
  `nandi-bedrock` and `nandi-bedrock-small` map to `bedrock/<model>`, and the
  file holds no secrets.
- AWS credentials (`GatewayAwsKeys`) and a per-start master key go into
  the gateway container's environment, never an agent's. The gateway is not
  on `nandi-agents`: Claude Code reaches it through the proxy's
  `/anthropic` route with its proxy token, and the host adds the master
  key (`GatewayService::session_upstream`).

The app pulls it when missing (`images::pull`, the host's `docker pull`). To get it ahead of time:

```bash
docker pull ghcr.io/berriai/litellm:v1.102.0
```
