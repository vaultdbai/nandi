# Runtimes, sandbox, models and egress

What runs an agent's turns (Nandi's own loop, or a coding-agent CLI in the `nandi-harness` container), the sandbox images and containers, the LLM providers and keys, the free trial, and the egress proxy and container guard rails. Settings pages in this area: **Settings → Models & runtimes** (id `models`; `focus: runtimes` scrolls to Coding agents), **Settings → Cloud credentials** (`cloud`), **Settings → Internet access** (`internet`). Code roots: `src-tauri/src/runtime.rs`, `src-tauri/src/services/images/`, `src-tauri/src/services/{runtimes,llm_keys,llm_trial,secrets}.rs`, `src-tauri/src/services/harness/`, `src-tauri/src/services/egress/` (`relay.rs` for the agents' network), `src-tauri/src/mcp_client.rs`, `src-tauri/src/llm/`, `runtimes/`, `src/components/{harness,models,preferences}/`, `src/components/settings/sections/{ModelsSection,RuntimesSection,CloudCredentialsSection,InternetAccessSection}.tsx` (`RuntimesSection.tsx` exports `RuntimesPanel`).

## Sandbox images

### RT-01 — Sandbox image status panels

- **What:** Two panels show whether each sandbox image is here, outdated, missing (with its download size) or downloading (bytes and a progress bar), or whether Docker is not running: "Tool sandbox" (`ghcr.io/vaultdbai/nandi-runtime:sandbox-7`, Nandi's own agents' tools) and "Coding agents' sandbox" (`ghcr.io/vaultdbai/nandi-harness:sandbox-7`, Codex / Gemini CLI / Claude Code). Nothing has to be done here first: Nandi downloads an image the first time an agent needs it (RT-18). **Download now** is only for getting it ahead of time, or trying again.
- **Where:** Settings → Models & runtimes → "Nandi (built in)" group (Tool sandbox) and "Coding agents" group (Coding agents' sandbox). `src/components/harness/SandboxImagePanel.tsx` (`SandboxImagePanel`), `src/components/harness/image-progress.ts`, `src/hooks/useImages.ts`, `src-tauri/src/rpc/images.rs` (`get_image_status`), `src-tauri/src/services/images/mod.rs` (`image_status`), `services/images/registry.rs` (`download_size`). HTTP `POST /api/rpc/get_image_status` (`harness` | `runtime`).
- **Preconditions:** None (Docker optional for the negative states).
- **Steps:** 1. Stop Docker Desktop, open the page. 2. Start Docker, image not on this computer. 3. Download it (RT-18). 4. Tag an image built before `org.nandi.sandbox=7` as `ghcr.io/vaultdbai/nandi-runtime:sandbox-7` (`docs/developer/sandbox-test-checklist.md` 1.1).
- **Expected:** 1. "Docker isn't running. Start Docker Desktop, and Nandi downloads what agents need." and the button disabled. 2. "Not on this computer yet. Nandi downloads it (<size>) the first time an agent needs it." with **Download now (<size>)** (no size when the registry can't be reached: "Download now"). No build button anywhere in the panel. 3. "Ready (ghcr.io/vaultdbai/nandi-runtime:sandbox-7)." and no button (a local build adds "built here by Nandi <version>"). 4. "From an older Nandi (...). Nandi downloads the current one the next time an agent needs it." and **Download now**.
- **Edge / negative cases:** Docker socket unreachable vs ping failing; page opened mid-download shows that state, its progress and log, including a download a run started (RT-18).
- **Automation:** Covered by: `src/components/harness/SandboxImagePanel.test.tsx`, `image-progress.test.ts`, Rust tests in `src-tauri/src/services/images/` (`mod.rs`, `registry.rs`) | Layer: api (`POST /api/rpc/get_image_status`) + unit | Gap: no test with a real Docker daemon.
- **Needs relay:** no
- **Status:** Shipped

### RT-02 — Build the sandbox images here (advanced, optional)

- **What:** An advanced option nothing requires: build a sandbox image on this computer from the build contexts compiled into the app (`runtimes/nandi-harness`, `runtimes/nandi-runtime`) instead of downloading it. Same name and labels as the published image. Streams output live into the image's panel (RT-01), keeps the last 300 lines, and refuses a second job of the same image while one runs.
- **Where:** Settings → Models & runtimes → Advanced → "Build the sandboxes on this computer (optional)" → **Build Tool sandbox here** / **Build Coding agents' sandbox here**. `src/components/harness/SandboxImagePanel.tsx` (`SandboxBuildPanel`), `src-tauri/src/rpc/images.rs` (`build_image`), `src-tauri/src/services/images/mod.rs` (`start_build`, `context_tar`, `proxy_env`). HTTP `POST /api/rpc/build_image`. Event `images://pull` with `build: true`.
- **Preconditions:** Docker running; network access to Docker Hub / npm / PyPI (or a corporate proxy in `HTTP(S)_PROXY`).
- **Steps:** 1. Open Advanced, click **Build Coding agents' sandbox here**. 2. Leave the page and come back. 3. Start the same build again while it runs (via API). 4. Wait for the end.
- **Expected:** The button shows "Building…"; the image's panel shows "Building. This takes a few minutes the first time; you can leave this page." and its output opens. No toast (builds report in Settings only). A second job returns "ghcr.io/vaultdbai/nandi-harness:sandbox-7 is already being downloaded or built". On success the panel shows "Ready (..., built here by Nandi x.y.z)"; `docker image inspect` shows `org.nandi.sandbox=7` and `org.nandi.built-by`. The harness image built here has no Claude Code either (RT-29).
- **Edge / negative cases:** build failure shows "The last try didn't work: <error>"; `HTTP_PROXY`/`HTTPS_PROXY`/`NO_PROXY` in the app's environment are passed as build args; no cancel button. Onboarding, runs and the runtime cards never ask for a build.
- **Automation:** Covered by: `SandboxImagePanel.test.tsx` (`SandboxBuildPanel`), `services/images/mod.rs` tests (context tar covers every COPY, no Anthropic package in the harness Dockerfile, log ring) | Layer: manual (needs Docker and internet) | Gap: no integration test that runs a build.
- **Needs relay:** no
- **Status:** Shipped

### RT-03 — Missing or outdated image pulled at container start

- **What:** Every container start goes through one image service, `images::ensure`: the image must be here with the label `org.nandi.sandbox` at `runtime::SANDBOX_VERSION` (7: the images join the company CA for package registries; 6: the harness image without Claude Code and with the tools volume). Missing or older, it is downloaded (RT-18) and the label checked again; the run waits. An agent's own `image:` or `base_image:` goes through RT-32 instead.
- **Where:** `src-tauri/src/services/images/mod.rs` (`ensure`), `src-tauri/src/runtime.rs` (`start_container`, `image_is_current`), `services/orchestrator/runtime_router.rs` (`sandbox_ready`), `services/connectors/mcp.rs` (`spawn_in_container`), `services/harness/mod.rs` (`test_config`).
- **Preconditions:** Docker running; an agent that uses `shell`/file tools (native) or a CLI runtime.
- **Steps:** 1. `docker rmi ghcr.io/vaultdbai/nandi-runtime:sandbox-7`, run a native agent that calls `shell`. 2. Tag an image without the label as `ghcr.io/vaultdbai/nandi-runtime:sandbox-7`, run again. 3. Set `image: foo:latest` (not on any registry) in agent.md. 4. Offline, remove the harness image and run a Codex agent.
- **Expected:** 1. The run waits while Nandi downloads the image (a toast and Settings show the progress), then runs. 2. Nandi downloads the published image over it, then runs. 3. A problem on Inbox: "Couldn't download foo:latest (...). Check the name and tag ..." (RT-32). 4. The run fails with a message naming ghcr.io/vaultdbai/nandi-harness:sandbox-7 and one next step (`docker login ghcr.io`, the VPN, the company root certificate for Docker, or "Your company's Docker setup doesn't reach ghcr.io. Ask IT to allow ghcr.io/vaultdbai or route it through the company registry.") and the toast offers **Try again**. Never a hint to build. The image reference is never rewritten.
- **Edge / negative cases:** a CLI agent with `runtime_config.fallback: native` runs natively when the download fails; a downloaded image whose label is still older says "Downloaded ..., but it isn't built for this Nandi (sandbox 7)".
- **Automation:** Covered by: `runtime.rs` tests (`image_is_current`), `runtime_router.rs` (`an_unavailable_harness_falls_back_only_when_asked`), live `first_use_claude_code_live`, `codex_runs_with_no_extra_step_live` (ignored) | Layer: unit + manual | Gap: the pull path isn't tested without Docker.
- **Needs relay:** no
- **Status:** Shipped

### RT-32 — Choose the image an agent runs in (Nandi's, one on this computer, or your own with Nandi's layer)

- **What:** In an agent's Settings and in New agent, Nandi asks which image the agent runs in: **Nandi's image** (the default), **An image on this computer** (listed from Docker, newest first, "ready for Nandi" when it already has the sandbox), or **Your own image** by reference (`registry/name:tag` or `name@sha256:...`), confirmed before it is used ("Download this image?"). A ready image is saved as `image:`; any other as `base_image:`. At the first container start Nandi pulls a missing image with the host's Docker sign-in, then builds its layer on top (`nandi-agent-image:<hash>`) and reuses it until the base or the layer changes. The layer sets Nandi's own entrypoint; the base's entrypoint and command are only recorded in `/etc/nandi/image.yaml`. Packs that declare `image:` are pulled, never built. CLI-runtime agents show that they run in the coding sandbox.
- **Where:** Agent › Settings › Image; Agents › New agent. `src/components/agents/AgentImageChooser.tsx`, `agent-image-model.ts`, `src/hooks/useImages.ts` (`useLocalImages`), `SandboxProgressToasts.tsx` (`images://agent`). `src-tauri/src/services/images/layer.rs` (`ensure_for_agent`, `resolve_base`, `resolve_ready`, `layered_tag`, `DOCKERFILE`, `image_manifest`, `local_images`), `runtime.rs` (`agent_image`), `services/domain/agent.rs` (`ContainerSpec`, `image_ref`), `rpc/images.rs` (`list_local_images`), HTTP `POST /api/rpc/list_local_images`.
- **Preconditions:** Docker running. A base with Python 3.10+ (`python:3.12-slim`), one without (`debian:bookworm-slim`), a distroless image, and a private registry you are signed in to (or not).
- **Steps:** 1. New agent, choose **Your own image**, type `python:3.12-slim`, **Use this image**, confirm, create, run it with a `shell` call. 2. Run it again. 3. `docker pull python:3.12-slim` after an upstream update, run again. 4. Choose `debian:bookworm-slim` from **An image on this computer**, run. 5. A distroless image. 6. A private image without `docker login`, then after it. 7. An image for another architecture. 8. Stop Docker and open the chooser.
- **Expected:** 1. agent.md has `base_image: python:3.12-slim`; a toast "Getting python:3.12-slim ready for an agent…", then the run works; `docker image inspect nandi-agent-image:<hash>` shows `org.nandi.sandbox`, `org.nandi.layer`, `org.nandi.base` and Entrypoint `["sleep","infinity"]`; `cat /etc/nandi/image.yaml` in the container shows the base's own entrypoint and cmd. 2. No build, no toast. 3. A new tag is built once. 4. A problem: "... has no Python 3.10 or later with pip ...". 5. "... has no shell (/bin/sh) ...". 6. "The registry refused ... `docker login <registry>` ..."; after signing in it works. 7. "... is built for linux/arm64, and this computer runs linux/amd64 images ...", no build. 8. "Docker isn't running, so Nandi can't list your images ...".
- **Edge / negative cases:** Choosing **An image on this computer** without picking one, or typing **Your own image** without **Use this image**, keeps Create (New agent) and Save (Settings) off; `image:` and `base_image:` together refuse to load; a reference with spaces, capitals in the name, `--privileged` or a bad digest is refused in the form and by the domain; an `image:` without the sandbox says to choose it as your own image; Nandi's own layered tags are not listed.
- **Automation:** Covered by: `services/images/layer.rs` tests (fake `ImageService`: layered once, rebuilt for a new base, pulled then layered, ready base as it is, pull and build failures with their fixes, wrong platform before the build, ready images never built, entrypoint and manifest, no secrets in the layer, the list), `services/domain/agent.rs` tests (`base_image_round_trips_and_excludes_image`, `image_references_are_checked`), `agent-image-model.test.ts` (`choiceIncomplete`), `AgentImageChooser.test.tsx` | Layer: unit | Gap: no test builds a layer against real Docker.
- **Needs relay:** no
- **Status:** Shipped (0.3.6)

### RT-33 — Open an agent's container ports on 127.0.0.1

- **What:** An agent can open up to 5 container ports on this computer (`ports:` in agent.md), for example a dev server on 3000. The person types them in Settings › Image or New agent ("3000, 8080"). Each opens on 127.0.0.1 only, on the same port when free, else on a free one, through a small relay container. Settings shows each open port: "Container 3000 → http://127.0.0.1:53124" with **Open**. Open shows the page in THAT agent's visible `browser` pilot window (its allowed sites and cards apply), never the system browser. Without the pilot installed or allowed, a plain message with **Allow its browser** shows.
- **Where:** Agent › Settings › Image › Ports to open; Agents › New agent. `src/components/agents/AgentPortsField.tsx`, `agent-ports-model.ts`, `src/hooks/useAgentEditor.ts` (`ports`). `src-tauri/src/services/agent_ports.rs` (`open_for`, `close_for`, `choose_host_port`, `relay_config`, `mappings`, `own_port`), `services/pilots/tools.rs` (`open_page`), `services/egress/mod.rs` (`agent_page`), `services/egress/own_port.rs` (`forward`, `plain`, `connect`: every method, WebSocket tunnel, the agent's own port only; tests: POST body, cookies, 502), `src/components/agents/useOpenAgentPage.tsx`, `runtime.rs` (`create_container`, `stop_container`), `services/domain/agent.rs` (`container_ports`, `MAX_PORTS`), `rpc/agents.rs` (`get_agent_ports`), `rpc/pilots.rs` (`open_agent_page`), HTTP `POST /api/rpc/get_agent_ports`.
- **Preconditions:** Docker running; an agent that runs `python -m http.server 3000` with `shell`.
- **Steps:** 1. Set the ports to `3000`, save, run the agent and start the server. 2. Open the link (it opens in the agent's browser window). 3. With something else on 127.0.0.1:3000, restart the agent. 4. Type `0`, `70000`, `3000, 3000` or six ports. 5. `docker ps` and `netstat -an`. 6. Stop the agent.
- **Expected:** 1. agent.md has `ports: [3000]`; Settings shows "Container 3000 → http://127.0.0.1:3000". 2. The page loads in the agent's browser; a CDN the page asks for raises the normal site card. With no browser pilot, the message and **Allow its browser**. 3. Another host port, shown in the mapping. 4. The field says what is wrong and Save stays off. 5. The relay `nandi-agent-...-port-3000` publishes `127.0.0.1:<port>` only, never `0.0.0.0`. 6. The relay goes and the mapping disappears.
- **Edge / negative cases:** a port that can't open is logged and the run goes on; the agent still has no direct way out (RT-05).
- **Automation:** Covered by: `services/agent_ports.rs` tests (`only_the_agent_s_own_ports_count_as_its_own`, the wanted port kept when free, a free one otherwise and never one given out, 127.0.0.1 only, the relay's command and label, a real free port binds), `services/domain/agent.rs` (`ports_are_checked_and_kept`), `agent-ports-model.test.ts` | Layer: unit | Gap: no test opens a port through real Docker.
- **Needs relay:** no
- **Status:** Shipped (0.3.6)

### RT-34 — Show results as a web page (agent pages)

- **What:** An agent writes pages into `pages/` in its work folder and calls `show_page`. Nandi serves them read-only at `http://127.0.0.1:<web port>/pages/<agent>/<page token>/...`. The agent's browser pilot may open its own pages; nothing else on the computer. The `show_page` description tells the agent to embed libraries (Plotly `include_plotlyjs=True`) instead of CDN links, as pages can't load other sites. The agent's Settings › Image has **Open its pages** once `pages/index.html` exists; it opens in the agent's browser pilot, never the system browser.
- **Where:** `src-tauri/src/services/agent_pages.rs` (`page_token`, `resolve`, `respond`, `CSP`, `own_page`, `show`, `index_url`), `http/mod.rs` (`/pages/{*rest}`), `http/auth.rs` (`is_agent_page`), `services/egress/mod.rs` (`agent_page`), `services/pilots/browser.rs` (`call`), `services/orchestrator/{llm_step,tool_calls}.rs` (`show_page`), `runtime.rs` (the folder), `rpc/agents.rs` (`get_agent_pages_url`), `src/components/agents/AgentPagesLink.tsx`, `useOpenAgentPage.tsx`, `services/pilots/tools.rs` (`open_page`).
- **Preconditions:** Docker running; a native agent with `write_file`, and one with the `browser` pilot.
- **Steps:** 1. Ask the agent to "show the results as a web page". 2. Open the link. 3. Change one letter of the token. 4. Put `../`, `%2e%2e/` or a symlink to a file outside in the path. 5. In the page, add `<script>fetch('https://example.com')</script>` and `<img src="https://example.com/x.png">`. 6. With the browser pilot, ask it to open its page, then to open another agent's page URL and `http://127.0.0.1:<web port>/`. 7. Settings › Image › **Open its pages**.
- **Expected:** 1. It writes `pages/index.html` and calls `show_page`, which returns the address. 2. The page loads. 3. "No such page" (404). 4. 403 or 404, never the file. 5. The browser console shows both blocked by the CSP. 6. Its own page opens with no question; the others are refused. 7. The page opens in the system browser.
- **Edge / negative cases:** `POST` is refused (405); a file over 20 MB is refused; an unknown file type downloads as `application/octet-stream`; with the web server off, `show_page` says pages can't be shown right now.
- **Automation:** Covered by: `services/agent_pages.rs` tests (own pages and their types, traversal and encoded traversal refused, a symlink or junction out refused, a wrong token and another agent's token open nothing, read-only, the strict policy on every answer, only the agent's own URLs count, `show_page` answers, a tab gets the no-popup wrapper and its frame the page: `a_tab_gets_the_wrapper_and_its_frame_gets_the_page`), `http/mod.rs` (`agent_pages_answer_by_their_own_token_with_the_strict_policy`) | Layer: unit + api | Gap: no test opens a page in a real browser.
- **Needs relay:** no
- **Status:** Shipped (0.3.6)

### RT-35 — Build and test an agent's image from Settings

- **What:** Agent › Settings › Image › **Build and test** gets the chosen image ready now, without a run: the same pull and layer build as a container start (`image_for_agent`, progress toasts on `images://agent`), then a quick test in it as the agent's user: `docker run --rm --network none`, 512 MB, 1 CPU, 128 pids, `sh -c`, never the image's own start, no mounts, at most a minute. It fails only on what the tool server needs (python, the `mcp` package, `/opt/nandi/app.py`) and prints the Python version, the system, the user and tools found (git, curl, jq, node, npm, java, go, psql). It checks the unsaved choice. A failure to get the image ready also shows on Inbox, as a run's would.
- **Where:** Agent › Settings › Image. `src/components/agents/AgentImageCheck.tsx`, `src/hooks/useImages.ts` (`useCheckAgentImage`). `src-tauri/src/rpc/images.rs` (`check_agent_image`), `runtime.rs` (`image_for_agent`), `services/images/layer.rs` (`quick_test`, `quick_test_args`, `QUICK_TEST`), HTTP `POST /api/rpc/check_agent_image`.
- **Preconditions:** Docker running. `python:3.12-slim`, `debian:bookworm-slim`, and an image built from your own Dockerfile.
- **Steps:** 1. Choose `python:3.12-slim` as your own image, don't save, click **Build and test**. 2. Click it again. 3. Choose `debian:bookworm-slim`. 4. Choose Nandi's image. 5. `docker build -t my-tools:1 .`, choose it under **An image on this computer**, **Build and test**.
- **Expected:** 1. The toasts, then "… works: Nandi's tools can run in it." with Python 3.12, the system and the tools found; agent.md is unchanged. 2. No build, only the test, in seconds. 3. An error under the button: "… has no Python 3.10 or later with pip …", also on Inbox. 4. Nandi's runtime image passes. 5. It passes and lists your image's tools.
- **Edge / negative cases:** The button is off while the choice is unfinished and while a check runs; a bad reference is refused by `image_ref` before Docker is called; coding agents don't show it; the test container has no network and is removed.
- **Automation:** Covered by: `services/images/layer.rs` tests (`the_quick_test_runs_offline_and_leaves_nothing_behind`, `the_quick_test_fails_only_on_what_the_tool_server_needs`), `AgentImageCheck.test.tsx` | Layer: unit | Gap: no test runs the quick test against real Docker.
- **Needs relay:** no
- **Status:** Shipped (unreleased)

### RT-36 — Set an agent's environment variables

- **What:** An agent can carry plain environment variables for its container (`env:` in agent.md), for example `DEVELOPMENT=true`. Agent › Settings › Image › **Environment variables** has name and value rows with **Add a variable** and a remove button; a problem shows under its row. Names are capitals, digits and `_`; up to 32 variables, values up to 1024 characters. The backend refuses anything that looks like a key, token or password (by name, or by a value such as `sk-...`, `ghp_...`, `AKIA...` or a URL with a password) and points to the Lock box. It also refuses what Nandi sets itself (`NANDI_*`, `AWS_*`, `AZURE_*`, model-provider names, `HOME`, `USER`, the proxy variables) and the TLS settings that break the egress proxy (`SSL_CERT_FILE`, `NODE_EXTRA_CA_CERTS`, ...). The editor only checks the shape of a name; the backend's message shows when saving. The native container and coding-agent sessions (Claude Code, Codex, Gemini CLI) both get these; in a coding-agent container Nandi's and the CLI's own variables win a name clash.
- **Where:** Agent › Settings › Image. `src/components/agents/AgentEnvField.tsx`, `agent-env-model.ts`, `src/hooks/useAgentEditor.ts` (`env`). `src-tauri/src/services/domain/agent.rs` (`container_env`), `services/repo_service.rs` (`put("env")`), `services/agents.rs` (`SkillConfig.env`), `runtime.rs` (`container_config`).
- **Preconditions:** Docker running.
- **Steps:** 1. Add `DEVELOPMENT` = `true`, save, run the agent and ask it to run `env`. 2. Add `API_KEY`, then `TARGET` = `ghp_abc...`, and save each. 3. Add `HTTPS_PROXY`, then `AWS_REGION`, then `SSL_CERT_FILE`, and save each. 4. Add `lower`, then the same name twice. 5. Remove the row and save.
- **Expected:** 1. agent.md has `env:` with `DEVELOPMENT: 'true'`; the output lists `DEVELOPMENT=true` and Nandi's own `NANDI_AGENT_ID`, `HOME` and proxy variables. 2. Save fails with "... looks like a secret ... Put it in the Lock box instead" (the value one says "the value of TARGET looks like a key, token or password"). 3. Save fails with "... is set by Nandi ... Keys and tokens belong in the Lock box"; for `SSL_CERT_FILE`, "... would break its HTTPS calls through Nandi's egress proxy". 4. The row says what is wrong and Save stays off. 5. agent.md has no `env:` and the next run has no `DEVELOPMENT`.
- **Edge / negative cases:** A hand-edited agent.md with `env: {API_KEY: x}` doesn't load (the last good version keeps running); values are visible in `docker inspect`, so the hint says secrets don't belong here.
- **Automation:** Covered by: `services/domain/agent.rs` (`env_round_trips_through_agent_md`, `env_refuses_secrets_and_what_nandi_sets`, `env_checks_names_values_and_count`, `env_catches_secrets_by_name_and_by_value`, `env_refuses_tls_settings_with_the_reason`), `runtime.rs` (`agent_env_reaches_the_container_beside_nandis_own`, `no_agent_env_adds_nothing_to_the_container`, `a_secret_or_nandi_variable_never_reaches_the_container_spec`), `services/harness/adapter.rs` (`the_agents_env_is_a_container_argument_never_the_host_process_env`), `orchestrator/runtime_router.rs` (`the_agents_env_reaches_the_harness_container_not_the_host_process`, `agent.rs` `env_refuses_what_decides_which_programs_run`), `services/repo_service.rs` (`env_is_saved_checked_and_cleared_by_the_editor`), `agent-env-model.test.ts`, `useAgentEditor.test.ts` | Layer: unit | Gap: no test starts a real container with the variable.
- **Needs relay:** no
- **Status:** Shipped (unreleased)

### RT-18 — Download the pinned sandbox image from GitHub's container registry

- **What:** Both of Nandi's sandbox images are published to `ghcr.io/vaultdbai/nandi-runtime` and `ghcr.io/vaultdbai/nandi-harness` by `.github/workflows/images.yml`. The app pulls the tag pinned to its sandbox version (`sandbox-7`, from `runtime::SANDBOX_VERSION`), never `latest`. A run, a connector or the harness Test button that needs a missing image starts the download by itself and waits; **Download now** starts it ahead of time. Every pull is the host's `docker pull` (the person's own Docker login, proxy and CA apply; Nandi reads none of it). The size comes from the registry before the pull; the bar is the share of layers finished, of that size (the CLI prints no byte counters off a terminal).
- **Where:** Settings → Models & runtimes → Download now; a toast whichever view is open (`src/components/harness/SandboxProgressToasts.tsx`, mounted in `App.tsx`). `runtime.rs` (`DEFAULT_RUNTIME_IMAGE`, `HARNESS_IMAGE`: the one place the names live), `services/images/mod.rs` (`ensure`, `start_download`, `download`, `images/pull.rs`: `pull`, `classify`, `LayerTally`), `services/images/registry.rs` (`download_size`), `rpc/images.rs` (`pull_image`), HTTP `POST /api/rpc/pull_image`, event `images://pull` (`{image, build, line, progress: {doneBytes, totalBytes}, finished, error}`). Workflow tags: `sandbox-<N>` on every publish, `main` on pushes to main touching `runtimes/`, `<X.Y.Z>` and `latest` on a `v*` tag.
- **Preconditions:** Docker running; the images published and public (or a registry mirror). For the negative case, no network.
- **Steps:** 1. `docker rmi` both images, open the page, click **Download now (<size>)** on "Tool sandbox". 2. Leave and come back. 3. Remove it again and run a native agent that calls `shell` from the agent page. 4. Remove the harness image and run a Codex agent. 5. Offline, click Download now.
- **Expected:** 1. "Downloading…", a progress bar, "Downloading: <done> of <total> (<n>%). You can leave this page.", the output shows one line per line the Docker CLI prints (`<layer>: Pull complete`, no byte counters), then "Ready (ghcr.io/vaultdbai/nandi-runtime:sandbox-7)." 2. Same state, progress and log. 3. A toast "Downloading: Tool sandbox (<n>% of <total>)…" updates in place and ends "Ready: Tool sandbox"; the run then runs. 4. Same with "Coding agents' sandbox". 5. "The last try didn't work: Couldn't download ..." with the one next step above and **Try again**; a run that needed it shows the toast "Couldn't download: ..." with **Try again**.
- **Edge / negative cases:** a download while a build runs (or the reverse) is refused; `docker image inspect` of a pulled image shows `org.nandi.sandbox=7`, `org.opencontainers.image.vendor=VaultDB.ai` and the licence label; a registry that wants a login gives no size (button "Download now"), the pull goes through the host's Docker login.
- **Automation:** Covered by: `services/images/mod.rs` tests (`the_images_are_pinned_to_this_app_s_sandbox_version`), `services/images/pull.rs` tests (the classifier names the image and one step for each failure, the blocked-ghcr.io message, CLI lines into layer progress, a present third-party image isn't pulled again), `registry.rs` tests (reference, challenge, platform, sizes), `SandboxImagePanel.test.tsx`, `SandboxProgressToasts.test.tsx` | Layer: unit | Gap: no test pulls from a registry (no network in tests).
- **Needs relay:** no
- **Status:** Shipped (needs the `images.yml` run that publishes `nandi-harness:sandbox-7` and `nandi-runtime:sandbox-7` before a fresh install can download)

### RT-29 — Claude Code fetched on first use into a tools volume

- **What:** The harness image has no Claude Code: Anthropic's licence doesn't clearly allow redistributing it (nor the Claude Agent SDK its ACP adapter needs). The first time a `runtime: claude-code` agent runs (or Test connection, or **Get it now**), Nandi runs a one-off harness container that installs the adapter and SDK with `npm ci` from the lockfile shipped in the image (integrity-checked) into the Docker volume `nandi-tools-claude-code-<hash>`. Later runs mount it read-only at `/opt/nandi-tools/claude-code` with no wait. A new lockfile in a Nandi update uses a new volume and removes the old one. The user accepts Anthropic's terms by signing in to Claude Code.
- **Where:** Settings → Models & runtimes → Coding agents → "Claude Code" panel (`src/components/harness/ClaudeCodeToolsPanel.tsx`); the toast "Getting Claude Code (one time, about <size>)…" (`SandboxProgressToasts.tsx`). `services/images/tools.rs` (`ToolBundle`, `ensure`, `start_install`, `status`, `install_args`, `marker_args`, `remove_old_volumes`), `runtimes/nandi-harness/install-tools.sh`, `runtimes/nandi-harness/claude-code/package-lock.json`, `rpc/images.rs` (`get_tools_status`, `install_tools`), HTTP `POST /api/rpc/get_tools_status`, `POST /api/rpc/install_tools`, event `images://tools` (`{bundle, downloadBytes, line, finished, error}`).
- **Preconditions:** Docker running; the harness image (pulled by itself); npm reachable (`registry.npmjs.org`, or the proxy in `HTTP(S)_PROXY`).
- **Steps:** 1. `docker volume rm` every `nandi-tools-claude-code-*` volume, open the page. 2. Run a Claude Code agent. 3. Quit and restart Nandi, run it again. 4. `docker run --rm ghcr.io/vaultdbai/nandi-harness:sandbox-7 sh -c 'ls /usr/local/lib/node_modules'`. 5. Offline, remove the volume and click **Get it now**.
- **Expected:** 1. "Fetched the first time an agent uses it (one time, about 237 MB)." and **Get it now**. 2. The toast "Getting Claude Code (one time, about 237 MB)…", the panel's output shows npm's lines, then "Claude Code is ready." and the run starts (it then needs the Claude sign-in as before, RT-09). `docker volume ls` shows one `nandi-tools-claude-code-<hash>`. 3. No toast, no install: the run starts at once (the check takes about a second). 4. `@google`, `@openai`, `@zed-industries`, `corepack`, `npm`: no `@anthropic-ai` and no `@agentclientprotocol`. 5. "The last try didn't work: Couldn't get Claude Code (...). Check that this computer is online and can reach registry.npmjs.org, then try again." and **Try again**.
- **Edge / negative cases:** a second install while one runs waits for it (a run) or is refused (the button); a half-finished volume (app killed mid-install) fails the check and is installed again; Codex and Gemini CLI never install anything; the run's container mounts the volume `:ro` and keeps `--read-only`.
- **Automation:** Covered by: `services/images/tools.rs` tests (volume named by the lockfile, lockfile pins `ACP_VERSION` with integrity, hardened install args, read-only marker check), `adapter.rs` (`docker_run_names_variables_but_never_their_values`: the `:ro` mount), `ClaudeCodeToolsPanel.test.tsx`, `SandboxProgressToasts.test.tsx`; live `runtime_router::tests::first_use_claude_code_live` (ignored: Docker and npm) | Layer: unit + live | Gap: the live test isn't in CI.
- **Needs relay:** no
- **Status:** Shipped

## Native agent tool containers

### RT-04 — Agent tool container lifecycle (start, stop, restart, reconcile)

- **What:** Each native agent gets its own `nandi-runtime` container, started on first tool use or from the agent page, stopped/restarted from the agent page's menu; a reconciler notices containers stopped outside Nandi every 15 s.
- **Where:** Agent page → "⋯" menu → Start container / Stop container / Restart container (restart asks "Restart the container?": "The current turn will stop."). `src/components/views/AgentView.tsx`, `src/lib/agent-actions.ts` (`controlContainer`), `src-tauri/src/rpc/agents.rs` (`start_agent`, `stop_agent`, `restart_agent`), `src-tauri/src/services/runtimes.rs` (`AgentRuntimes::get_or_start`, `restart`, `stop`, `reconcile`), `src-tauri/src/runtime.rs` (`start_container`, `stop_container`, `container_running`). Event `agent://agents_changed`; warning banner after `agent://warning` (`src/components/agent-console/ContainerControls.tsx`).
- **Preconditions:** Docker running, `ghcr.io/vaultdbai/nandi-runtime:sandbox-7` built.
- **Steps:** 1. Start the agent's container. 2. `docker ps` . 3. `docker stop nandi-agent-<tag>-<id>` from a terminal, wait 15 s. 4. Restart from the menu.
- **Expected:** Container named `nandi-agent-<tag>-<id>` (`runtime::container_name`; `<tag>` is `nandi_config::instance_tag`, eight hex characters from this Nandi's folder) is running with labels carrying the agent id and the instance tag; the agent overview shows the state; after the external stop the state returns to Idle; Restart replaces the container (proxy token re-issued) and opens a new tool-server session over `docker exec` (RT-06). A failed start shows "Container: couldn't start" on the agent page menu and the Overview health card, and an error toast.
- **Edge / negative cases:** Two Nandis on one machine (separate `NANDI_HOME`s) running the same agent: each gets its own container (`nandi-agent-`, `nandi-harness-` and `nandi-connector-` names all carry the tag), starting one doesn't remove the other, and each agent page shows only its own container as running (filter on label `nandi.instance`); Docker stopped mid-session; agent that only chats needs no container; the agents' network or the egress relay can't be set up (SB-13, SB-14): nothing starts; tool server doesn't answer within 30 s ("The agent's tool server did not answer").
- **Automation:** Covered by: `services/runtimes.rs` tests, `runtime.rs` tests | Layer: api (`start_agent` etc. via HTTP agent routes) + manual (Docker) | Gap: no Docker-backed integration test.
- **Needs relay:** no
- **Status:** Shipped

### RT-05 — Native container configuration (mounts, resources, no published ports)

- **What:** The tool container mounts the agent folder read-only at `/agent/skill`, a per-agent workdir `~/.nandi/local/work/<agent>` at `/agent/workdir`, and its shared folders at `/agent/folders/<id>` (read-only unless granted write); memory default 1024 MB, 1 CPU (overridable in agent.md). agent.md `shell_timeout_s` reaches the container as `NANDI_SHELL_TIMEOUT_SECONDS` (absent when unset). Since #9 it joins only the internal `nandi-agents` network (SB-13), publishes no ports, has no `host.docker.internal` mapping, and runs with `init` so the shell tool's leftovers are reaped.
- **Where:** `src-tauri/src/runtime.rs` (`container_config`, `folder_mounts`; `relay::ensure_ready` before create), `src-tauri/src/sandbox.rs` (`SandboxSpec`, its limits and hardening).
- **Preconditions:** Docker, `nandi-runtime` built, an agent with tools (and optionally a shared folder).
- **Steps:** 1. Start the agent. 2. `docker inspect` the container; `docker port nandi-agent-<tag>-<id>` (`docs/developer/sandbox-test-checklist.md` 4.5). 3. From a tool call, write to `/agent/skill` and to a read-only shared folder.
- **Expected:** Mounts as above; `HostConfig.NetworkMode` = `nandi-agents`, `Init: true`, no `PortBindings`, no `ExposedPorts`, no `ExtraHosts`; `docker port` prints nothing; env `NANDI_AGENT_ID` plus the egress variables (SB-11), no MCP token and no `NANDI_*` names; writes to read-only mounts fail.
- **Edge / negative cases:** agent.md `memory_mb` / `cpu` overrides; workdir is created if missing; only the relay (SB-14) carries the `host.docker.internal:host-gateway` mapping.
- **Automation:** Covered by: `runtime.rs` tests (folder mounts; the config test asserts `network_mode` `nandi-agents`, no port bindings or extra hosts, no `MCP_TOKEN` or `API_KEY` in env); `sandbox_suite.rs` (`pnpm run test:sandbox`, the CI job `sandbox` on a Linux runner with Docker and the published images) `the_native_container_is_locked_down` inspects the started container: exactly the agent folder (read-only), the workdir (writable) and a read-only shared folder mounted, 1024 MB, 1 CPU, `nandi-agents` only, `Init`, no port bindings, exposed ports or extra hosts, env `NANDI_AGENT_ID` plus the proxy variables and no key; writes to the read-only mounts fail | Layer: api (Docker) | Gap: none.
- **Needs relay:** no
- **Status:** Shipped

### RT-06 — Tool server in the container (shell, read_file, write_file, list_dir)

- **What:** `nandi-runtime` is a Python MCP server exposing `shell` (30 s timeout, or agent.md `shell_timeout_s` up to 3600 s), `read_file`, `write_file`, `list_dir`. The file tools take a path relative to `/agent/workdir` or inside a shared folder at `/agent/folders/<id>` (each mount's own read-only flag holds; `..` and symlinks can't leave it); anything else is refused with a message naming both roots and the mounted folders. Since #9 it speaks MCP over stdio: the host runs `docker exec -i <container> python /opt/nandi/app.py --stdio` for each session (no port, no bearer token). The host gives it 30 s to answer `initialize`, times calls out 30 s after the shell timeout (60 s by default, `mcp_client::call_timeout`), and truncates results over 100,000 characters.
- **Where:** `runtimes/nandi-runtime/app.py`, `src-tauri/src/mcp_client.rs` (`McpSession::connect(container_id, call_timeout)`, `TokioChildProcess`), used by `services/runtimes.rs` and the orchestrator.
- **Preconditions:** Docker, `nandi-runtime` built, a native agent with `allowed-tools` including these tools and a working model.
- **Steps:** 1. Ask the agent to run `echo hi`, write `a.txt`, list the folder, read it back. 2. Ask it to `sleep 40`; then set `shell_timeout_s: 120` and ask again. 3. Ask it to read `../../etc/passwd`.
- **Expected:** Results appear as tool steps in the run; `a.txt` exists in `~/.nandi/local/work/<agent>/`; the first sleep fails with a timeout reported by the server, the second finishes; paths outside the workdir and the shared folders are refused, with the allowed roots in the message. A write to a read-only shared folder says "<id> is shared read-only with this agent". Every failure shows its reason on the tool card without opening it, and the model gets the same text as an error result (a failure to run the tool at all, such as a runtime that didn't start or a broken session, is the call's error too, never a stopped run).
- **Edge / negative cases:** `app.py` started without `--stdio` exits with "Run with --stdio (Nandi starts it with docker exec)"; `docker` not on PATH ("Docker is not installed"); output larger than 100k chars truncated; container killed mid-call (transport error, not tool error).
- **Automation:** Covered by: `mcp_client.rs` tests; `sandbox_suite.rs` (`pnpm run test:sandbox`, the CI job `sandbox` on a Linux runner with Docker and the published images) `the_native_tool_server_is_confined`: the four tools over `docker exec` stdio, a path escape refused, the agent folder and the root read-only, no direct internet, no keys in the env; `the_file_tools_reach_shared_folders_and_say_why_they_refuse`: shared folders by container path, read-only refusal, refusals naming the roots (needs the runtime image built from this tree until it's published); `connector_tests::a_call_that_cant_run_is_an_error_result_with_the_reason`; `ToolCallCard.test.tsx` | Layer: api (Docker) | Gap: the shell timeout (`shell_timeout_s`) and output truncation are unit-tested only; no Python tests for `app.py`.
- **Needs relay:** no
- **Status:** Shipped

### RT-07 — Built-in tool catalog and On/Off switch

- **What:** The tool catalog lists built-in tools (`shell`, `read_file`, `write_file`, `list_dir`, delegation), connector and pilot tools; a built-in tool can be switched off (confirmation asked, agents lose it) and on; usage stats are available.
- **Where:** Library → Browse, Tools filter (On/Off switch in `src/components/library/LibraryItemAction.tsx`); `src/hooks/useTools.ts`; `src-tauri/src/rpc/tools.rs` (`list_tools`, `get_tool`, `set_tool_enabled`, `get_tool_usage_stats`), `src-tauri/src/services/tools/` (`builtin.rs`, `catalog.rs`). HTTP `POST /api/rpc/list_tools`, `get_tool_usage_stats`, `get_tool`, `set_tool_enabled`. Event `tool://catalog_changed`.
- **Preconditions:** None.
- **Steps:** 1. Open Library, filter to Tools, find "Run shell commands" (`shell`). 2. Switch it Off, click Switch off. 3. Restart the app. 4. Switch it On.
- **Expected:** Off opens "Switch off Run shell commands?" ("Agents that use … won't be able to until you switch it back on."). After Off, `tool_catalog.enabled = 0` and survives a catalog rebuild and restart; On needs no confirmation. Delegation tool has `requires_approval: true` by default.
- **Edge / negative cases:** unknown tool id (error); stopped pilot keeps its tools listed; uninstalled connector drops them.
- **Automation:** Covered by: `src-tauri/src/services/tools/tests.rs`, `builtin.rs` tests, `src/components/library/LibraryView.test.tsx` | Layer: api | Gap: none significant.
- **Needs relay:** no
- **Status:** Shipped

## Coding-agent runtimes (harnesses)

### RT-08 — Runtime cards and detection (Nandi, Claude Code, Codex, Gemini CLI)

- **What:** The Coding agents group shows a Nandi card ("Built in. Uses the model chosen above.") and one card per detected CLI with install state and version; "Detect again" re-detects; before detection answers placeholder cards show "Checking…", then "Couldn’t check" after 15 s.
- **Where:** Settings → Models & runtimes → Coding agents. `src/components/settings/sections/RuntimesSection.tsx` (`RuntimesPanel`), `src/components/harness/HarnessCard.tsx` (`HarnessCard`, `NandiRuntimeCard`, `PendingRuntimeCard`), `src-tauri/src/rpc/harnesses.rs` (`list_harnesses`, `detect_harnesses`), `services/harness/detection.rs`. HTTP `POST /api/rpc/list_harnesses`, `POST /api/rpc/detect_harnesses`. Event `harness://detected`.
- **Preconditions:** Optionally `claude`, `codex`, `gemini` installed on the host (used for sign-in detection only).
- **Steps:** 1. Open Settings › Models & runtimes with none installed. 2. Install Claude Code, click Detect again.
- **Expected:** Not installed: "Not found. Install Claude Code to run agents in it." Installed: "On this computer for sign-in: version x.y.z". Detection results stored in SQLite and returned by `POST /api/rpc/list_harnesses`.
- **Edge / negative cases:** CLI whose `--version` hangs (15 s timeout); detection error shows a red alert "Couldn’t check the runtimes on this computer: …"; RTL layout.
- **Automation:** Covered by: `src/components/harness/harness-ui.test.tsx`, `src/components/settings/SettingsView.test.tsx`, Rust tests in `services/harness/detection.rs` | Layer: api + unit | Gap: none.
- **Needs relay:** no
- **Status:** Shipped

### RT-09 — Sign-in status per runtime card ("Ready")

- **What:** Each card says whether it runs in the sandbox (image built), what it signs in with (account login with plan/org, AWS Bedrock profile/region, Vertex, Azure, gateway, API key), and whether that sign-in reaches the sandbox; Ready means both. An expired AWS SSO session shows the `aws sso login --profile <p>` command and "Re-check sign-in"; a key is only offered as "Use an API key instead" (jumps to that provider's key row).
- **Where:** Settings → Models & runtimes → Coding agents → each card. `HarnessCard.tsx`, `src/components/harness/runtime-options.ts`, `services/harness/detection.rs` (`auth_of`, `container_auth`, `provider_and_auth`). `HarnessHealth.auth`, `containerAuthenticated`.
- **Preconditions:** A CLI installed and/or signed in on the host; image built or not.
- **Steps:** 1. Claude Code logged in on host, image not built. 2. Build image. 3. Log Claude Code out, set an Anthropic key. 4. Use an expired SSO profile in Claude Code's Bedrock settings.
- **Expected:** 1. "The sandbox image isn’t built yet: build it above." (status "Needs the sandbox"). 2. "Runs in Nandi’s sandbox container", "Signs in with ...", "Your sign-in reaches the sandbox" (status "Ready"). 3. "Signs in with an API key". 4. "Your AWS SSO session expired. On this computer, run:" plus the command; Re-check sign-in re-runs detection. With nothing usable: "The sandbox can’t sign in yet: sign in on this computer, or set up AWS in Cloud credentials" (status "Needs sign-in").
- **Edge / negative cases:** ChatGPT or Google OAuth logins (not usable in the container); host Claude token with under 15 minutes left (not usable); macOS keychain item `Claude Code-credentials` (detected without prompting).
- **Automation:** Covered by: `harness-ui.test.tsx`, `detection.rs` tests | Layer: unit + manual (real sign-ins) | Gap: no end-to-end check that "Ready" really runs.
- **Needs relay:** no
- **Status:** Shipped

### RT-10 — Test connection for a runtime

- **What:** "Test connection" checks detection, then opens and closes a one-turn ACP session in a throwaway folder, returning OK/failed, latency, version and provider. The session is planned like a run (`runtime_router::plan_test_session`, `test_session_plan`): in the harness container on `nandi-agents`, with the egress proxy env, the default limits and a run's credentials. It never runs on the host.
- **Where:** Settings → Models & runtimes → Coding agents → card → Test connection. `rpc/harnesses.rs` (`test_harness`), `services/harness/mod.rs` (`HarnessService::test`, `test_identity`), `services/orchestrator/runtime_router.rs` (`plan_test_session`, `test_session_plan`), `services/egress/mod.rs` (`capabilities_of`). HTTP `POST /api/rpc/test_harness`.
- **Preconditions:** CLI detected; a sign-in.
- **Steps:** 1. Click Test connection on Claude Code. 2. Repeat with no sign-in. 3. Repeat with the CLI uninstalled.
- **Expected:** "Connection works" or "Connection failed" with the error; uninstalled gives `NotInstalled`. Temp folder `nandi-harness-test-<uuid>` under the OS temp dir; container `nandi-harness-test-<12 chars>` on `nandi-agents`. Request timeout 90 s. Its proxy identity is `harness-test:<harness id>`: it reaches only its model route on the proxy, only while the session is open, and its token is revoked after.
- **Edge / negative cases:** image missing (the image is pulled first; if that fails the test fails with the reason, never runs on the host); Docker not running (fails with the reason); custom harness without a registered command.
- **Automation:** Covered by: `harness-ui.test.tsx`; Rust `runtime_router` tests (`the_test_session_is_planned_like_a_run_in_its_own_container`, `a_test_session_that_cannot_start_says_why`), `egress` (`a_harness_test_session_reaches_only_its_model_hosts_while_it_is_open`); live `sandbox_suite::the_test_harness_session_runs_on_the_agents_network` (ignored: Docker) | Layer: unit + live | Gap: a real CLI and sign-in stay manual.
- **Needs relay:** no
- **Status:** Shipped

### RT-11 — Runtime Details dialog

- **What:** Details shows the executable path, version, config folder, provider, "Signed in (host)", "Signed in (container)" (or "No: sign in on this computer (your account or AWS); an API key is the last resort"), "Container image built", last check time and the last test result.
- **Where:** Card → Details. `src/components/harness/HarnessHealthDialog.tsx`, `rpc/harnesses.rs` (`get_harness_health`). HTTP `POST /api/rpc/get_harness_health`.
- **Preconditions:** Detection ran.
- **Steps:** 1. Open Details for each card. 2. Run Test, reopen.
- **Expected:** Fields filled from `HarnessHealth`; test result shown after a test; no secret values displayed.
- **Edge / negative cases:** not installed (empty path); unknown version shows "unknown".
- **Automation:** Covered by: `harness-ui.test.tsx` | Layer: unit | Gap: none.
- **Needs relay:** no
- **Status:** Shipped

### RT-12 — Make a runtime the default

- **What:** "Make default" marks one CLI runtime as default (badge "Default"); with none marked, the Nandi card is default. The stored default's model is used for that runtime's runs when the agent sets none.
- **Where:** Card → Make default. `rpc/harnesses.rs` (`set_harness_default`, `clear_harness_default`, `get_harness_default`), table `harness_preferences`. HTTP `POST /api/rpc/{command}`.
- **Preconditions:** A detected CLI.
- **Steps:** 1. Click Make default on Codex. 2. Reload the page. 3. Create a new agent.
- **Expected:** Codex card shows Default, Nandi card loses it; persists across restart.
- **Edge / negative cases:** the UI always sends `model: null`, so no default model is ever set from the UI; nothing reads the default runtime when creating agents.
- **Automation:** Covered by: `harness-ui.test.tsx`, `services/harness/mod.rs` tests | Layer: api | Gap: effect on new agents untested (none exists).
- **Needs relay:** no
- **Status:** Partial (badge only; per-runtime model picker not built: `task-x-models-and-runtimes.md` Wave A)

### RT-13 — Choose an agent's runtime

- **What:** On the agent's Settings tab the runtime is chosen by radio (Nandi, Claude Code, Codex, Gemini CLI; uninstalled ones disabled and marked "Not installed · set up in Settings › Models & runtimes"); a CLI runtime shows "Where it runs" with the fixed text "In an isolated container. Agents never run directly on this computer." (there is nothing to choose) and a free-text "Model (optional)" (`runtime_config.model`, placeholder "Default for <runtime>"); a note with "Add a key" appears when the sign-in doesn't reach the container.
- **Where:** Agent page → Settings tab. `src/components/agents/AgentSettingsTab.tsx`, `src/components/harness/runtime-options.ts`. Saved to `~/.nandi/repo/.nandi/agents/<id>/agent.md` (`runtime:`, `runtime_config:`).
- **Preconditions:** An agent; a CLI detected.
- **Steps:** 1. Switch an agent to Claude Code, type `sonnet` as model, save. 2. Open agent.md.
- **Expected:** `runtime: claude-code`, `runtime_config.model: sonnet`; unknown `runtime_config` keys kept.
- **Edge / negative cases:** CLI not installed (option disabled unless already chosen); switching back to Nandi shows the provider/model fields.
- **Automation:** Covered by: agent page tests (`src/components/agents/agent-page-model.test.ts`), `runtime_router.rs` save tests | Layer: ui-e2e / api | Gap: no UI test for the runtime radio.
- **Needs relay:** no
- **Status:** Shipped

### RT-14 — Runtime routing for a run (native vs harness, opt-in fallback)

- **What:** Each run resolves the agent's runtime: native agents use Nandi's loop; CLI agents get a plan (image present, CLI detected, workdir, provider credentials, gateway) or fail with a reason; `fallback: native` runs natively when the harness can't start, otherwise the run fails.
- **Where:** `src-tauri/src/services/orchestrator/runtime_router.rs` (`resolve_runtime`, `plan`, `provider`, `credentials`), `services/orchestrator/executor.rs` (`harness_run`), `services/orchestrator/runtime_router.rs` (`execute_harness_run`). Docs `docs/developer/runtime-routing.md`.
- **Preconditions:** A `runtime: claude-code` agent; variants with/without image and sign-in.
- **Steps:** 1. Run with no harness image. 2. Run with image but no sign-in. 3. Add `fallback: native` and repeat 2. 4. Run with everything set.
- **Expected:** 1–2: run fails with a plain reason (image missing / sign-in needed) before any container starts. 3: run completes natively. 4: run row has `runs.runtime = claude-code`. Provider order: `runtime_config.provider`, else `bedrock` with a gateway, else the CLI's own config; `.nandi/llm.yaml` default provider sits between agent and CLI.
- **Edge / negative cases:** Studio/Ask and agents without `runtime:` are always native; `runtime_config.gateway: litellm` starts the gateway if not serving that model; a CLI model a policy's `models.allow` refuses makes the run unavailable even with `fallback: native` (PO-13).
- **Automation:** Covered by: Rust tests in `runtime_router.rs` (20 tests) | Layer: unit + manual | Gap: no Docker-backed run test.
- **Needs relay:** no
- **Status:** Shipped

### RT-15 — Harness session in the container

- **What:** A CLI run starts `docker run -i --rm --init --name nandi-harness-<agent> --network=nandi-agents` on `ghcr.io/vaultdbai/nandi-harness:sandbox-7` with the agent workdir at `/agent/workdir` and shared folders (after `relay::ensure_ready(RelayImage::Harness)`), with the egress proxy env and its own proxy token (SB-11, SB-15), speaks ACP over stdio, sends one prompt (system prompt in an `<instructions>` block), streams updates, then ends; stderr last 20 lines explain failures.
- **Where:** `src-tauri/src/services/harness/adapter.rs`, `acp.rs`, `claude_code.rs`, `codex.rs`, `gemini_cli.rs`; `runtimes/nandi-harness/Dockerfile`, `entrypoint.sh`, `codex-config.toml`. Events `harness://session_started`, `harness://turn_delta`, `harness://turn_finished`, `harness://session_ended`, `harness://error`.
- **Preconditions:** Docker, `nandi-harness` built, a working sign-in for the CLI.
- **Steps:** 1. Ask a claude-code agent to create `hello.txt`. 2. `docker ps` and `docker inspect nandi-harness-<tag>-<agent> --format "{{.HostConfig.NetworkMode}}"` during the run. 3. Check the workdir after.
- **Expected:** Container exists only during the run (`--rm`) and is on `nandi-agents`; `hello.txt` in `~/.nandi/local/work/<agent>/`; run completes with text and tool steps. Codex runs with `sandbox_mode = "danger-full-access"` copied into its tmpfs home by the entrypoint.
- **Edge / negative cases:** CLI exits early (stderr tail in the error); Gemini via `gemini --acp`, Codex via `codex-acp`, Claude via `claude-agent-acp`.
- **Automation:** Covered by: `acp.rs`, `adapter.rs`, `claude_code.rs`, `codex.rs`, `gemini_cli.rs` tests | Layer: manual (Docker + real sign-in) | Gap: container run on a subscription token not yet verified end to end.
- **Needs relay:** no
- **Status:** Known issue (container turn on subscription token unverified)

### RT-16 — Host placement retired

- **What:** An agent.md with `placement: host` was read, run in the container and rewritten to `container` on save. The `placement` key and `RuntimePlacement::Host` no longer exist.
- **Needs relay:** no
- **Status:** Removed (2026-10-22, no legacy support)

### RT-17 — Credentials stay on the host; the harness container gets only a proxy token (company identity first, keys last)

- **What:** No provider credential enters a harness container. The CLI calls its model through the egress proxy with its session's proxy token, and the host adds the credential: Bedrock signed with SigV4 as the user's AWS identity (or the Bedrock API key); else Claude Code's own setup (Foundry, a gateway token or key, a subscription token from `CLAUDE_CODE_OAUTH_TOKEN` or the host login with 15+ min left); else Nandi's Anthropic key. Codex: Nandi's OpenAI key, else `CODEX_API_KEY` / `OPENAI_API_KEY` from Nandi's environment. Gemini CLI is refused with a reason. No `~/.claude`, `~/.aws`, `~/.codex`, `~/.gemini` mounts. With nothing to sign in with, the run is refused before the container starts.
- **Where:** `services/orchestrator/runtime_router.rs` (`claude_code_access`, `bedrock_access`, `codex_access`, `ModelAccess`), `services/egress/model_proxy.rs` (`/anthropic`, `/bedrock`, `/openai`), `services/egress/sigv4.rs`, `services/harness/claude_code.rs` (`host_upstream`, `env`), `services/harness/codex.rs`, `services/harness/aws_auth.rs` (`bedrock_upstream`), `services/harness/detection.rs` (`claude_code_oauth_token`). Docs `sign-in.md`, `harness-container.md`, `egress.md` ("Model passthrough").
- **Preconditions:** Docker + image; one of: AWS profile, Claude Code login, API key.
- **Steps:** 1. Run with only a Claude Code login. 2. With `.nandi/llm.yaml provider: bedrock` and an SSO profile. 3. With an expired SSO session. 4. With nothing. 5. During a run, `docker exec <container> env`.
- **Expected:** 1 and 2 answer. 5 shows `ANTHROPIC_BASE_URL` (or `ANTHROPIC_BEDROCK_BASE_URL`) at `http://nandi-egress:11435/...` and the proxy token in `ANTHROPIC_AUTH_TOKEN`; no key, no AWS keys, no OAuth token. 3 fails with `aws sso login --profile <p>`. 4 refused up front with guidance. After the run the token gets 401.
- **Edge / negative cases:** refresh token never leaves the host; a wrong or revoked token gets 401, a closed session 403, a non-model path 404; ChatGPT login, Azure OpenAI, Vertex and Gemini CLI not supported in the container.
- **Automation:** Covered by: `runtime_router.rs` (`no_harness_container_gets_a_secret_whatever_the_host_holds`: every session with every credential source set), `model_proxy.rs` and `sigv4.rs` tests (token swap, refusals, SigV4), `claude_code.rs`, `codex.rs`, `aws_auth.rs`, `detection.rs` tests; live `a_container_calls_its_model_with_only_the_proxy_token_live` (ignored: Docker; a fake provider) | Layer: unit + live | Gap: a real provider call stays manual.
- **Needs relay:** no
- **Status:** Shipped

### RT-31 — Problems on Inbox (Docker, images, networks, the network gate)

- **What:** Failures anywhere in the setup that agents need are kept in one in-memory record, rebuilt at every start, and listed at the top of Inbox under "Needs attention": a failed image download or build, a Docker network that could not be created, an agent container that did not start, Docker off or not installed, the egress proxy not starting (a port in use, no disk space), the web access server not starting, a trigger that could not be scheduled, Docker not starting when Nandi opened, and a shared folder that can't go into an agent's container (the folder is missing, or it is a network share or mapped drive, which Docker Desktop can't mount; the agent runs without it, and the problem clears on the next run once the folder mounts). Each shows what the step really said (secrets removed). When the fix is known it also shows the help guide's answer for it (`docker-not-installed`, `docker-not-running`, `image-pull-failed`, `network-create-failed`, `port-in-use`, `no-disk-space`, `shared-folder-unavailable`). **Try again** re-runs the failed step (a download, a build, a network); **Dismiss** removes it until the step fails again. A step that later works clears its own problem. An unreachable relay is never a problem (it stays the calm "not connected" line). Nandi, the default agent, has the read-only tool `problems_list` (the problems with the English text of each fix) and the playbook `fix-a-problem`: asked "something is broken", it checks the list and walks the user through the fix. With no model, the ask box and a chat sent with no model answer with the problems and the fix for the newest one.
- **Where:** Inbox (`src/components/home/ProblemsSection.tsx`, `home-model.ts` `problemCards`, `src/hooks/useProblems.ts`). `src-tauri/src/services/problems/` (`Problems`, `ProblemCode`, `RetryAction`), reports in `services/images/mod.rs` (`record_outcome`), `services/egress/relay.rs` and `services/harness/gateway.rs` (`ensure_network`), `runtime.rs` (`start_container`), `services/egress/mod.rs` (`start_server`), `lib.rs` (web server), `services/triggers/mod.rs` (`reload`), `services/machine/mod.rs` (`start_docker_on_open`). `services/problems/tool.rs` (`problems_list`), `resources/builtin-agents/nandi/skills/fix-a-problem.md`, `services/help/mod.rs` (`with_problems`). `rpc/problems.rs` (`list_problems`, `dismiss_problem`, `retry_problem`), HTTP `POST /api/rpc/list_problems`, event `problems://changed` (`{problems: [...]}`, the whole list, newest first). The image-failure toast points to Inbox ("What to do").
- **Preconditions:** Docker Desktop installed. For each case: quit Docker Desktop; no network; a full disk; something listening on the egress port range.
- **Steps:** 1. Quit Docker Desktop, run a native agent that needs a tool. 2. Start Docker, press **Try again** on the problem. 3. Go offline, remove the runtime image (`docker rmi`), run an agent. 4. Go online, press **Try again**. 5. Press **Dismiss** on a problem. 6. `docker network create nandi-agents` (not internal), run an agent. 7. With no model connected, type "everything is broken" in the ask box. 8. With a model, tell Nandi "my agent won't run".
- **Expected:** 1. Inbox shows "Needs attention" with Docker's message and the "Docker is not running" steps. 2. The step runs; when it works the problem disappears without a reload. 3. A problem "Couldn't download ... Check that this computer is online ..." with the "An image didn't download" steps and **Try again**; the toast says "What to do". 4. The download starts again and the problem clears when it ends. 5. It disappears; the same failure again brings it back. 6. A "Docker network" problem says the network exists but isn't internal, with the `docker network rm nandi-agents` step. 7. The answer lists the problems and opens the fix for the newest one. 8. Nandi calls `problems_list`, names the cause and walks through the steps; it runs no command for you.
- **Edge / negative cases:** the same failure reported twice is one card; a container start that failed because a download failed adds no second card with the same words; relay unreachable adds nothing; with no problems the section is absent.
- **Automation:** Covered by: `services/problems/tests.rs` (listing, de-duplication, clearing by source, dismiss, code from the error's words, every known fix has a guide topic, secrets removed), `ProblemsSection.test.tsx`, `home-model.test.ts` (`problemCards`), `SandboxProgressToasts.test.tsx`, `services/help/tests.rs` (guide file complete, the fix for a problem), `Help.test.tsx`, `offline_suite::with_no_model_the_ask_box_explains_what_is_wrong`, `builtin_agents.rs` tests (the playbook names real tools) | Layer: unit | Gap: no test makes Docker fail for real.
- **Needs relay:** no
- **Status:** Shipped

### RT-30 — ACP permission answers from `allowed-tools`

- **What:** ACP permission requests not covered by `requires_approval` are answered automatically from the agent's tools as ACP kinds: `shell` → execute, `read_file` and `list_dir` → read/search, `write_file` → edit/delete/move, `fetch` → fetch; other names are matched against the call's title. A request matching none of the allowed tools is rejected; if every listed tool is unknown, the agent is read-only. No `allowed-tools` means everything is allowed (the container is the sandbox), except tools a policy denies: those are rejected whatever else allows them (`PermissionPolicy::Except`, PO-13).
- **Where:** `services/harness/acp.rs` (`PermissionPolicy`, `from_tools`), `services/orchestrator/runtime_router.rs` (`TOOL_KINDS`, `ToolGrant`), `services/harness/adapter.rs` (calls `PermissionPolicy::from_tools`).
- **Preconditions:** A CLI agent with `allowed-tools: [read_file]` and no `requires_approval`.
- **Steps:** 1. Ask the agent to edit a file.
- **Expected:** The edit is rejected by the permission policy; reading works.
- **Edge / negative cases:** empty `allowed-tools`; unknown tool kinds; a policy with `tools: { deny: [shell] }` on an agent with no `allowed-tools` (command requests rejected, edits still allowed).
- **Automation:** Covered by: `acp.rs` tests (`permissions_follow_the_policy_and_the_approvals`), `runtime_router.rs` (`a_policy_s_tools_reach_the_cli`) | Layer: unit | Gap: none.
- **Needs relay:** no
- **Status:** Shipped

### RT-19 — Turn limit for harness runs (`max_turns`)

- **What:** A harness run counts tool calls against `runtime_config.max_turns`, else agent.md `max_turns` (default 50); going over sends `session/cancel` and fails the run.
- **Where:** `services/orchestrator/runtime_router.rs` (`max_turns` and the step counter, `execute_harness_run`).
- **Preconditions:** A working CLI agent.
- **Steps:** 1. Set `runtime_config.max_turns: 2`. 2. Ask for a task needing many tool calls.
- **Expected:** Run fails after the third tool call with a turn-limit reason; container removed.
- **Edge / negative cases:** `max_turns` absent (50).
- **Automation:** Covered by: `runtime_router.rs` tests | Layer: unit + manual | Gap: a real harness run is manual.
- **Needs relay:** no
- **Status:** Shipped

### RT-20 — Harness run steps, usage and evidence

- **What:** ACP updates are written as native steps (`agent://token`, `agent://tool_call`, `agent://tool_result`) so chat, history and run details render them; usage and `runs.runtime` are recorded; up to 5,000 events per session are stored.
- **Where:** `services/harness/event_translation.rs` (`TurnTranslator`), `services/harness/evidence.rs` (`session_started`, `record_event`, `session_ended`, `attribute_run`), tables `harness_sessions`, `harness_events`.
- **Preconditions:** A completed harness run.
- **Steps:** 1. Open the run's detail view. 2. `POST /api/rpc/get_harness_events`.
- **Expected:** Text, thinking and tool calls appear in the run timeline; `runs.runtime` = the CLI id; session row has input/output tokens.
- **Edge / negative cases:** event cap reached; thinking blocks.
- **Automation:** Covered by: `event_translation.rs`, `evidence.rs` tests | Layer: api | Gap: none.
- **Needs relay:** no
- **Status:** Shipped

### RT-21 — Recent harness sessions list and Stop

- **What:** Advanced shows recent harness sessions (below Enterprise config) with status (Starting, Running, Finished, Failed, Stopped) and token counts ("N in / M out tokens"); Stop kills a live session (CLI and container stop, run fails).
- **Where:** Settings → Models & runtimes → Advanced (sessions list). `src/components/harness/HarnessSessionList.tsx`, `rpc/harness_sessions.rs` (`list_harness_sessions`, `get_harness_session`, `get_harness_events`, `kill_harness_session`). HTTP `POST /api/rpc/list_harness_sessions`, `get_harness_session|kill_harness_session`, `POST /api/rpc/get_harness_events`.
- **Preconditions:** At least one harness run.
- **Steps:** 1. Start a long harness run. 2. Open Settings › Models & runtimes, expand Advanced, click Stop on the running session.
- **Expected:** Row goes to Stopped; run fails; container gone. Empty state: "No harness sessions yet".
- **Edge / negative cases:** Cancelling the run instead closes the session row via a drop guard; sessions left open by a crash are closed on start (`close_orphaned_sessions`).
- **Automation:** Covered by: `src/components/harness/HarnessSessionList.test.tsx`, `evidence.rs` tests | Layer: api | Gap: kill path needs Docker.
- **Needs relay:** no
- **Status:** Shipped

### RT-22 — Harness health monitor

- **What:** Every 30 minutes, and when the app window gains focus (at most once a minute), health is re-detected and `harness://health_changed` emitted when install, version, host/container sign-in, provider or error changes.
- **Where:** `services/harness/health_monitor.rs`, `services/harness/mod.rs` (`same_health`).
- **Preconditions:** App running.
- **Steps:** 1. Log Claude Code out on the host; click into another app and back to Nandi (or wait up to 30 min).
- **Expected:** Card updates without Refresh. No `--version` process starts for a CLI whose file did not change (an upgraded CLI is noticed because its size or date changes; an npm shim upgraded in place within 6 hours is noticed by **Detect again**, which asks every CLI again).
- **Edge / negative cases:** a failed `--version` is not remembered and is asked again next time.
- **Automation:** Covered by: `health_monitor.rs` tests (cooldown, interval), `detection.rs` tests (`an_unchanged_executable_is_not_asked_for_its_version_again`) | Layer: unit
- **Needs relay:** no
- **Status:** Shipped

### RT-23 — Custom ACP harness (`runtime: custom:<id>`)

- **What:** Any ACP-speaking executable can be an agent runtime as `custom:<id>`, using the command/args stored in `harness_preferences`; it gets the run's credentials under the usual names.
- **Where:** `services/harness/custom.rs`, `services/harness/mod.rs` (`custom_command`).
- **Preconditions:** A row in `harness_preferences` with `command` and `args` (no UI or command writes these).
- **Steps:** 1. Set `runtime: custom:my-agent` without registering. 2. Run.
- **Expected:** Error "Custom harness 'custom:my-agent' has no command: register it first".
- **Edge / negative cases:** registration only by editing SQLite.
- **Automation:** Covered by: `custom.rs` tests, `runtime_router.rs` parse tests | Layer: unit | Gap: no registration path.
- **Needs relay:** no
- **Status:** Partial (no way to register a command)

### RT-24 — `verify --agent <id>` CLI check

- **What:** Prints a pass/fail report of an agent's end-to-end prerequisites: agent.md parses, model, `shell` allowed (and whether it needs approval), Docker running, runtime image present and current, `state.db` exists with this build's schema (v2; another version fails: "… has schema vN, but this build of Nandi uses v2"), API key stored for the model's provider; exits 1 on any failure. No LLM calls, no containers.
- **Where:** `nandi verify --agent <id>` (`src-tauri/src/cli.rs`, `src-tauri/src/verify.rs`).
- **Preconditions:** Built binary.
- **Steps:** 1. `nandi verify --agent echo-agent`. 2. Stop Docker, rerun. 3. `nandi verify` without `--agent`. 4. `nandi --agent x`.
- **Expected:** Lines with pass/fail/note markers; "All checks passed." exit 0, or "N check(s) failed." exit 1. 3: "verify needs --agent <id>". 4: "--agent is only valid with verify".
- **Edge / negative cases:** model via Claude Code sign-in or the trial is reported as missing key (only `require_api_key` is checked); harness image and CLI runtimes not checked.
- **Automation:** Covered by: `cli.rs` tests (argument parsing) | Layer: unit | Gap: no tests in `verify.rs`.
- **Needs relay:** no
- **Status:** Partial (ignores Claude Code sign-in, trial and CLI runtimes)

### RT-25 — Headless and server modes

- **Duplicate:** tested under PL-02, PL-03. This ID is kept so old references stay valid; don't test it separately.
- **Needs relay:** no

### RT-26 — E2E smoke prerequisites script

- **Duplicate:** tested under QA-05. This ID is kept so old references stay valid; don't test it separately.
- **Needs relay:** no

### RT-27 — Canned turn engine (test fixture)

- **What:** A scripted engine replays a script stored in the `settings` table (`canned_script`), re-read each step, so run state and events can be exercised without an LLM.
- **Where:** `src-tauri/src/engine.rs`, seeded in `db/schema.rs`; used by tests and `rpc/manual_steps.rs`.
- **Preconditions:** Test or dev setup.
- **Steps:** 1. Set `canned_script` to a JSON script, run the agent through the path that uses it.
- **Expected:** Text streamed with ~35 ms per token, scripted tool calls executed.
- **Edge / negative cases:** malformed script.
- **Automation:** Covered by: `engine.rs` tests, `services/a2a/tests.rs` | Layer: unit | Gap: none.
- **Needs relay:** no
- **Status:** Shipped

### RT-28 — List Docker containers command

- **Needs relay:** no
- **Status:** Removed (2026-11-13, `list_containers` had no caller). The ID is kept so other IDs don't shift.

## Models, providers and keys

### MD-01 — Add a provider key (tested before saving)

- **What:** Provider keys (Anthropic, OpenAI, DeepSeek) are write-only: a pasted key is tested against the provider and stored only if it works; when the provider can't be reached at all the user may save it untested; "Get a key" opens the provider's page.
- **Where:** Settings → Models & runtimes → Provider keys → provider row. `src/components/models/ProviderKeyForm.tsx`, `src/components/preferences/LlmKeysSection.tsx` (`ProviderRow`), `rpc/llm_keys.rs` (`test_llm_key`, `set_llm_api_key`), `services/llm_keys.rs`. HTTP `POST /api/rpc/test_llm_key` (body `{apiKey?}`), `POST /api/rpc/set_llm_api_key`, `POST /api/rpc/get_llm_key_status`.
- **Preconditions:** A real key for one provider.
- **Steps:** 1. In Settings › Models & runtimes → Provider keys, paste a valid key, click Save (Replace when a key is stored). 2. Paste an invalid key, Save. 3. Go offline, paste a key, Save, then click "Save without testing".
- **Expected:** 1. Toast "API key saved"; row shows configured; keyring entry `nandi.llm.<provider>`; key never returned to the webview. 2. Test result shows invalid key; nothing stored. 3. Untested save stored.
- **Edge / negative cases:** whitespace-only key; key with trailing spaces trimmed; empty key via API removes it.
- **Automation:** Covered by: `src/components/preferences/LlmKeysSection.test.tsx`, `services/llm_keys.rs` tests | Layer: api | Gap: real provider calls are manual.
- **Needs relay:** no
- **Status:** Shipped

### MD-02 — Key test result classification

- **What:** A key test reports OK with latency, or a failure kind: invalid key (401/403), no quota (402, 429 or 400 with quota/credit text), rate limited (429), unreachable (network, 5xx), no key, other; raw provider answer only under Details.
- **Where:** `src/components/models/KeyTestResult.tsx`, `services/llm_keys.rs` (`key_test_failure`), `src-tauri/src/llm/probe.rs`. Also "Test" on a stored key (`POST /api/rpc/test_llm_key` with no body).
- **Preconditions:** Keys in the various states.
- **Steps:** 1. Test a revoked key. 2. Test an OpenAI key with no credit. 3. Test with no stored key.
- **Expected:** Matching messages; `failure` = `invalidKey` / `noQuota` / `noKey`.
- **Edge / negative cases:** 15 s probe timeout; body text truncated to 300 chars.
- **Automation:** Covered by: `llm_keys.rs` tests, `probe.rs` tests | Layer: unit | Gap: none.
- **Needs relay:** no
- **Status:** Shipped

### MD-03 — Remove a provider key

- **What:** Remove asks "Remove your <provider> key?", saying "Agents using these models will switch to <provider>." or "Agents will stop working until you add a model." (Cancel / Remove key), then deletes the keyring entry.
- **Where:** Provider row → Remove. `LlmKeysSection.tsx` (`RemoveKeyButton`).
- **Preconditions:** A stored key.
- **Steps:** 1. Remove the only key. 2. With two keys, remove one.
- **Expected:** Dialog with the "stop working" vs "switch to" line; toast "API key removed"; status line updates.
- **Edge / negative cases:** Cancel keeps the key.
- **Automation:** Covered by: `LlmKeysSection.test.tsx` | Layer: unit | Gap: none.
- **Needs relay:** no
- **Status:** Shipped

### MD-04 — Default model: pick provider, type any model

- **What:** The default model for Nandi's own calls is a provider select (Anthropic, OpenAI, DeepSeek, Ollama) plus a free-text model name; picking a provider fills in its usual model (for Ollama one it has); Save writes `<provider>:<model>` to `settings.yaml` in the repo; a provider without a key says where to add it.
- **Where:** Settings → Models & runtimes → Nandi (built in) → Default model. `LlmKeysSection.tsx` (`DefaultModelField`), `src/lib/models.ts`, `rpc/llm_keys.rs` (`get_default_model`, `set_default_model`). HTTP `POST /api/rpc/get_default_model|set_default_model`.
- **Preconditions:** None.
- **Steps:** 1. Pick OpenAI, type `gpt-5.1`, Save. 2. Inspect `~/.nandi/repo/.nandi/settings.yaml`. 3. Pick a provider with no key.
- **Expected:** Toast "Default model saved"; settings file `default_model: gpt:gpt-5.1` committed through the repo; needs-key hint for 3. Save disabled when unchanged or empty.
- **Edge / negative cases:** invalid model string via API ("Invalid model ... expected '<provider>:<model>'"); unknown prefix (`nandi:` is reserved and rejected); choosing `ollama:` turns the trial off for good.
- **Automation:** Covered by: `LlmKeysSection.test.tsx`, `src/lib/models.choices.test.ts`, `src/lib/models.test.ts`, `llm_keys.rs` tests | Layer: api | Gap: none.
- **Needs relay:** no
- **Status:** Shipped

### MD-05 — Suggested models from the provider's own list

- **What:** With a key saved, the model field's suggestions come from the provider's live model list (Anthropic, OpenAI, DeepSeek), newest first, OpenAI embedding/audio/image/moderation models left out; without a key or when unreachable, built-in hints (or Ollama's installed models) are shown; any model can still be typed.
- **Where:** Same field (datalist `llm-model-suggestions`). `src/hooks/useLlmKeyStatus.ts` (`useProviderModels`), `rpc/llm_keys.rs` (`list_provider_models`), `llm/probe.rs` (`model_ids`). HTTP `POST /api/rpc/list_provider_models`.
- **Preconditions:** A provider key.
- **Steps:** 1. Pick Anthropic with a key, focus the model field. 2. Remove the key.
- **Expected:** Live IDs listed; built-in hints after removal.
- **Edge / negative cases:** provider down (fallback to hints); no `text-embedding-*`/`whisper`/`dall-e`/`omni-moderation` in OpenAI suggestions.
- **Automation:** Covered by: `LlmKeysSection.test.tsx`, `probe.rs` tests | Layer: api | Gap: live listing is manual.
- **Needs relay:** no
- **Status:** Shipped

### MD-06 — "Which model calls use, and why" line

- **What:** Under the default model a line says what calls really use: "Calls use <model> on your free tokens for now.", "No <provider> key yet, so calls use <model>.", "Calls use <model> instead.", or a warning "No model can be called: pick one and add its key below."
- **Where:** `LlmKeysSection.tsx` (`data-testid="model-reason"`), `src/lib/models.ts` (`modelReason`), `DefaultModelStatus.effectiveModel`.
- **Preconditions:** Various key states.
- **Steps:** 1. Default `claude:...`, only an OpenAI key. 2. No keys, trial used up/off.
- **Expected:** 1. "No Anthropic key yet, so calls use GPT-5." 2. Warning line.
- **Edge / negative cases:** Claude Code sign-in counts as Anthropic access.
- **Automation:** Covered by: `LlmKeysSection.test.tsx` | Layer: unit | Gap: none.
- **Needs relay:** no
- **Status:** Shipped

### MD-24 — The same line for an agent set to its own model

- **What:** An agent (and so its chat) set to a model whose provider has no key is answered by another model. The agent's page says so under its header on every tab, Chat included ("No Anthropic key yet, so calls use GPT-5."), and the Settings tab says it under the model being chosen. Nothing shows when its own model answers, for an agent on the default model, or for a CLI runtime. No model at all stays the health card's line.
- **Where:** `AgentView.tsx`, `AgentSettingsTab.tsx` (`ModelSection`), `components/models/ModelReasonLine.tsx`, `useModelReason` (`hooks/useLlmKeyStatus.ts`), `agent-page-model.ts` (`ownModel`, `agentModelLine`); command `effective_model` (`POST /api/rpc/effective_model`, `llm_keys::effective_model` on `usable_model`).
- **Steps:** 1. Only an OpenAI key. 2. Set an agent's model to `claude:claude-sonnet-5`, save. 3. Open its Overview and Chat tabs. 4. Add an Anthropic key.
- **Expected:** Step 3: "No Anthropic key yet, so calls use GPT-5." under the header. Step 4: the line goes.
- **Automation:** Covered by: `llm_keys.rs` (`an_agents_model_says_which_model_answers_it`), `agent-page-model.test.ts`, `models.choices.test.ts` | Layer: unit | Gap: the page itself is manual.
- **Needs relay:** no
- **Status:** Shipped (live test pending)

### MD-07 — Model resolution and fallback order for every call

- **What:** Every model call uses the requested model when its provider is usable (key, Ollama needs none, Claude Code sign-in counts for `claude:`), else the first usable of `claude:claude-sonnet-5`, `gpt:gpt-5`, `deepseek:deepseek-flash`, else the free trial while tokens remain, else an error naming what to add. Default comes from `NANDI_LLM_MODEL`, else the team's `.nandi/llm.yaml` default provider (native kinds), else settings.
- **Where:** `services/llm_keys.rs` (`usable_model`, `resolve_model`), `llm/mod.rs` (`stream`, `parse_model`), `services/config/repo_config.rs` (`default_model_with`).
- **Preconditions:** Key combinations.
- **Steps:** 1. Agent with `model: deepseek:deepseek-chat`, only Anthropic key; run. 2. No keys, trial used up; run.
- **Expected:** 1. Call goes to Claude; app log "No DeepSeek key for ...; using claude:claude-sonnet-5 (Anthropic key)". 2. Error "Your 100,000 free tokens are used up. Add your own key (Anthropic, OpenAI, or DeepSeek) in Settings › Models, …". Without trial in the build: "No LLM API key is set ..." (both still say "Settings › Models", not "Models & runtimes").
- **Edge / negative cases:** `NANDI_LLM_MODEL` invalid value ignored; `NANDI_LLM_MODEL` is not read.
- **Automation:** Covered by: `llm_keys.rs` tests, `repo_config.rs` tests, `llm/mod.rs` tests | Layer: unit | Gap: none.
- **Needs relay:** no
- **Status:** Shipped

### MD-08 — Provider clients (Anthropic, OpenAI, DeepSeek, Ollama)

- **What:** Calls stream text (5 min overall timeout for non-streaming, 120 s idle for streams, 15 s connect), default 4096 max tokens; Ollama talks to `localhost:11434`; dropping the call aborts the HTTP request.
- **Where:** `src-tauri/src/llm/anthropic.rs`, `openai.rs`, `deepseek.rs`, `ollama.rs`, `mod.rs`.
- **Preconditions:** Key or Ollama.
- **Steps:** 1. Chat with an agent on each provider. 2. Cancel mid-stream.
- **Expected:** Streamed tokens in chat; cancellation stops the request; `llm.log` entry per call.
- **Edge / negative cases:** provider 5xx; idle stream longer than 120 s errors.
- **Automation:** Covered by: tests in each `llm/*.rs` | Layer: unit + manual | Gap: real-provider runs are manual.
- **Needs relay:** no
- **Status:** Shipped

### MD-09 — LLM usage and cost log (`llm.log`)

- **What:** Every model call (native, Studio/Ask, proxy) appends a JSON line with timestamp, source, agent id, model actually used, status, input/output tokens, duration, cost (DeepSeek only) and error.
- **Where:** `~/.nandi/local/logs/llm.log`; `llm/mod.rs` (`LlmAuditEntry`), `src-tauri/src/audit.rs` (`AuditLog::Llm`). Viewed in the Logs viewer (other area).
- **Preconditions:** Any model call.
- **Steps:** 1. Make a call. 2. Tail the file. 3. Make a failing call.
- **Expected:** One line per call; `status: "error"` with message for 3; no keys in the log.
- **Edge / negative cases:** `cost_usd` absent for Anthropic, OpenAI, Ollama, Claude Code.
- **Automation:** Covered by: `audit.rs` tests | Layer: unit | Gap: cost only computed for DeepSeek.
- **Needs relay:** no
- **Status:** Shipped

### MD-10 — Claude models through Claude Code's sign-in (Agent SDK bridge)

- **What:** Nandi's own `claude:` calls go through the user's Claude Code when it can sign in (Claude Code + Node found, and a login or the team's Bedrock route), before an Anthropic key; with nothing else set up every call uses it. Each call is a plain one-turn completion (no tools, no MCP, no settings/hooks, empty folder); Nandi's tools are described in the prompt and parsed from `<tool_call>` blocks; model names map to aliases (`claude-opus-5` → `opus`).
- **Where:** `src-tauri/src/llm/claude_code.rs`, `services/harness/claude_sdk.rs` (`usable`, `complete`, `bedrock_route`), `runtimes/claude-sdk/bridge.mjs`, `runtimes/claude-sdk/package.json`. SDK `@anthropic-ai/claude-agent-sdk@0.3.304` installed on first use into `~/.nandi/local/runtimes/claude-sdk` with `npm install --omit=optional`.
- **Preconditions:** `claude` and `node`/`npm` on PATH, Claude Code logged in (or `.nandi/llm.yaml` Bedrock + AWS profile). No Anthropic key.
- **Steps:** 1. Remove all keys, make sure the trial is off. 2. Chat with Ask. 3. Inspect `~/.nandi/local/runtimes/claude-sdk`.
- **Expected:** Answer arrives; SDK installed at the pinned version; `llm.log` model `claude:...`; Settings shows which sign-in Claude calls use (MD-11).
- **Edge / negative cases:** npm missing ("npm (it comes with Node.js)" not installed error); Bedrock route passes `CLAUDE_CODE_USE_BEDROCK=1`, `AWS_PROFILE`, `AWS_REGION`; stale login is found but fails (trial stays on).
- **Automation:** Covered by: `llm/claude_code.rs`, `services/harness/claude_sdk.rs` tests | Layer: manual | Gap: no bridge test.
- **Needs relay:** no
- **Status:** Shipped

### MD-25 — Claude models over direct HTTP, no Claude Code needed

- **What:** When the team chose Bedrock (`.nandi/llm.yaml`) or Claude Code's settings (`~/.claude/settings.json` `env`, or the environment) hold Bedrock, Foundry, a gateway token or a key, Nandi's own `claude:` calls go straight to that API from the host, with real tool calls. No `claude` and no `node` process starts, and neither has to be installed. A Claude subscription sign-in (and Vertex) keeps the CLI route (MD-10), which needs Claude Code and Node.
- **Where:** `src-tauri/src/llm/claude_route.rs` (`choose`, `sign_in`, `has_sign_in`), `llm/claude_http.rs`, `services/llm_keys.rs` (`has_access`, `claude_sign_in`).
- **Preconditions:** No Anthropic key in Nandi, trial off. Claude Code and Node **not** on PATH.
- **Steps:** 1. Put `provider: bedrock` with a `model:` Bedrock ID and an AWS profile in `.nandi/llm.yaml`. Chat with Ask. 2. Remove it; set `ANTHROPIC_API_KEY` in the environment (no `~/.claude` folder). Chat again. 3. Remove that too, keep only a Claude login file. Chat again.
- **Expected:** 1 and 2: the answer arrives, Provider keys shows the sign-in line (MD-11, "Claude models use … No Anthropic key is needed."), `llm.log` notes route `http`, Task Manager shows no `claude` or `node` start. 3: no Claude model is offered; the call says to add a key or install Claude Code and sign in.
- **Edge / negative cases:** Bedrock with no Bedrock model ID keeps the CLI route; a 401/403 reads "Claude Code: authentication failed …"; no message carries a key or token.
- **Automation:** Covered by: `llm::claude_route`, `llm::claude_http`, `llm::tests`, `llm_keys` tests (`…_without_claude_code`) | Layer: unit | Gap: no live Bedrock test.
- **Needs relay:** no
- **Status:** Shipped

### MD-11 — Claude sign-in shown on the Anthropic key row

- **What:** When Claude calls can sign in through Claude Code, the Anthropic row says which sign-in they use (account login or Bedrock profile/region) and keeps the key form behind "Use an API key instead".
- **Where:** Provider keys → Anthropic. `LlmKeysSection.tsx` (`ProviderRow`), `DefaultModelStatus.claudeSignIn` (`services/llm_keys.rs` `claude_sign_in`).
- **Preconditions:** Claude Code logged in.
- **Steps:** 1. Open Provider keys. 2. Click "Use an API key instead".
- **Expected:** Sign-in line; key form revealed.
- **Edge / negative cases:** Claude Code not usable: plain key form.
- **Automation:** Covered by: `LlmKeysSection.test.tsx` | Layer: unit | Gap: none.
- **Needs relay:** no
- **Status:** Shipped

### MD-12 — Ollama (local models)

- **What:** The "Ollama (on this computer)" row says whether Ollama is running and which models it has, with "Check again" and "Install Ollama from ollama.com"; Ollama needs no key; its installed models are suggested in the default model field.
- **Where:** Provider keys → Ollama. `LlmKeysSection.tsx` (`OllamaRow`), `rpc/llm_keys.rs` (`detect_ollama`), `llm/probe.rs` (`ollama_models`, 2 s timeout). HTTP `POST /api/rpc/detect_ollama`.
- **Preconditions:** Ollama installed (or not).
- **Steps:** 1. With Ollama stopped, open the row. 2. Start Ollama, Check again. 3. Make `ollama:llama3` the default and chat.
- **Expected:** "Not running" then "Running · N models"; calls go to `localhost:11434`; trial turns off.
- **Edge / negative cases:** model not pulled (provider error); no Ollama container (reserved, not built).
- **Automation:** Covered by: `LlmKeysSection.test.tsx`, `llm/ollama.rs` tests | Layer: manual | Gap: none.
- **Needs relay:** no
- **Status:** Shipped

### MD-13 — Free tokens (trial gateway)

- **What:** A build made with `NANDI_TRIAL_GATEWAY_URL` (a repository variable, `docs/developer/releases.md` "Features a build turns on"; the same name at run time wins) has a free trial on `deepseek:deepseek-flash` through Nandi's trial gateway. A build without it (0.2.0) has no trial at all: no Free tokens card, no onboarding line, no help topic, and the model never falls back to it, even for someone an earlier version gave the trial (their keychain switch changes nothing; their own models are unchanged). The DeepSeek key lives only on the gateway; nothing is baked into the app. The gateway gives each person 100,000 tokens (input + output), one device or all of a person's devices once they sign in, and is the only counter: Settings shows what `GET /v1/trial` says. The trial is used only when nothing of the user's own works, only on the host, never in a container. Each call is signed with the instance's device key (`X-Nandi-Instance`, `X-Nandi-Key`, `X-Nandi-Time`, `X-Nandi-Signature` over `nandi-trial-v1\n<METHOD>\n<path>\n<instance>\n<time>\n<hex sha256(body)>`) and streamed through the DeepSeek adapter's parser with no bearer key.
- **Where:** `services/llm_trial/` (`mod.rs` modes and health, `gateway.rs` signed client), `llm/mod.rs` (`dispatch`), `llm/deepseek.rs` (`request_body`, `read_stream`), `services/llm_keys.rs` (`usable_model`, `get_free_trial_account`); Settings › Models & runtimes › Free tokens (`FreeTrialField`, `lib/free-trial.ts`); HTTP `POST /api/rpc/get_free_trial_account`; onboarding model step.
- **Preconditions:** No own keys; internet (or `NANDI_TRIAL_GATEWAY_URL` pointing at a local gateway).
- **Steps:** 1. Fresh install, ask something. 2. Open Settings › Models & runtimes › Free tokens. 3. Ask again and reopen the card.
- **Expected:** The answer streams. The card says "In use: N of 100,000 free tokens left." and N drops after each call (the gateway's count). Used up: "Your free tokens are used up. ..." and the switch disabled.
- **Edge / negative cases:** No gateway URL: Settings › Models has no Free tokens card, onboarding's model step never mentions free tokens, and with no own model the Ask box answers from the help guide without a free tokens topic. Offline: "Can't reach the free trial right now. ..." on the card, and the Ask box answers from the help guide (SH-39). Gateway paused (daily cap): "paused for today" with when it's back. Reinstalling or deleting `~/.nandi` doesn't reset anything: the gateway counts per device key and per person.
- **Automation:** Covered by: `llm_trial/tests.rs` (`a_build_without_a_gateway_has_no_trial_even_for_earlier_users`), `llm_keys.rs` (`without_a_trial_in_the_build_the_model_never_falls_back_to_it`), `utils/env.rs` (`a_feature_url_comes_from_run_time_then_build_time`), `llm_trial/gateway_tests.rs` (fake gateway: streaming, `/v1/trial`, golden signing string, end-to-end through `llm::complete`), `free-trial.test.ts`, `LlmKeysSection.test.tsx` (`shows no free tokens in a build without the trial`), `OnboardingView.test.tsx` (`offers no free tokens in a build without the trial`), `offline_suite::with_the_trial_gateway_unreachable_the_ask_box_still_helps` | Layer: unit | Gap: the live gateway is manual.
- **Needs relay:** no
- **Status:** Shipped

### MD-14 — Free tokens switch and automatic turn-off

- **What:** The "Use free tokens" switch turns the trial on or off. It never changes the default model. The trial is the last resort (owner decision 8, 2026-11-14): the user's own key or sign-in always wins, even with the switch on, and the trial serves only a call nothing of the user's can. The trial turns itself off for good after a call on the user's own model succeeds (key, working Claude Code sign-in, Ollama default, llm.yaml/env model); saving a key also turns it off. It can be turned back on while the gateway hasn't said the tokens are used up.
- **Where:** `FreeTrialField` switch `#free-trial-switch`, `rpc/llm_keys.rs` (`set_free_trial`), `services/llm_keys.rs` (`resolve_model`), `llm/mod.rs` (`dispatch`), `llm_trial/mod.rs` (`set_enabled`, `own_model_worked`, `own_model_set_up`). HTTP `POST /api/rpc/set_free_trial`. Keychain `nandi.trial.deepseek.mode`.
- **Preconditions:** Tokens left on the gateway.
- **Steps:** 1. With no key or sign-in and default `claude:x`, turn the switch on and ask. 2. Add a DeepSeek key in the keychain without saving it through Settings (so the trial stays on), keep the switch on, and ask with `deepseek:deepseek-flash`. 3. Add a working key through Settings and make a call.
- **Expected:** 1. The default stays `claude:x`; the answer comes from the trial ("In use"). 2. The call runs on the user's DeepSeek key, not the trial; the card says "N free tokens left.", not "In use". 3. Message "Off, because you set up your own model. You still have N free tokens."
- **Edge / negative cases:** reading status never writes the keychain; a stale Claude Code login doesn't turn it off; turning on once the gateway said used up is refused; an unreadable mode counts as off.
- **Automation:** Covered by: `llm_trial/tests.rs`, `llm_keys.rs` (`the_free_trial_is_the_last_resort`: own key, own sign-in, trial on or off, and the source each call uses), `LlmKeysSection.test.tsx` | Layer: api | Gap: none.
- **Needs relay:** no
- **Status:** Shipped

### MD-15 — Trial errors, Retry-After and the gateway's state

- **What:** Gateway error codes become clear messages: `trial_used_up` (add your own model), `trial_not_enough` (tokens left, shorter conversation), `trial_busy`, `trial_paused` (back in about N hours), `rate_limited` (try again in N seconds), `too_many_devices`, `stale_time` (fix the clock), `key_mismatch`, `upstream_busy`, `upstream_error`. The trial path doesn't use the DeepSeek adapter's retries: a short `Retry-After` (10 s or less) on `trial_busy`, `rate_limited` or `upstream_busy` is waited out once; longer ones are reported. `stale_time` adjusts the clock by the server's `serverTime` and signs again once. Signed times always go up (no replays). Used up, paused (until `Retry-After`) and unreachable (for a minute) are remembered in memory, so calls stop offering the trial and a computer with no model gets the help guide at once.
- **Where:** `llm_trial/gateway.rs` (`GatewayError::user_message`, `chat`, `send`), `llm_trial/mod.rs` (`Trial::note`, `why_unavailable`), `LlmKeyNotice.tsx` (paused/unreachable lines).
- **Preconditions:** A local gateway (`NANDI_TRIAL_GATEWAY_URL`) whose limits can be set low.
- **Steps:** 1. Set `NANDI_TRIAL_DEVICE_RPM=1` on the gateway and ask twice quickly. 2. Set `NANDI_TRIAL_DAILY_CAP=1` and ask. 3. Move this computer's clock 10 minutes off and ask. 4. Stop the gateway and ask.
- **Expected:** 1. "Too many free-trial calls from this computer. Try again in N seconds." 2. "The free trial is paused for today ..." and the notice "The free trial is paused for today." 3. The answer arrives (clock corrected once). 4. A help-guide answer; Settings says it can't reach the trial.
- **Edge / negative cases:** a captive-portal page instead of JSON reads "HTTP <status>: ..."; a second busy answer isn't retried again.
- **Automation:** Covered by: `gateway_tests.rs` (`every_error_code_has_a_clear_message`, `a_short_retry_after_is_waited_out_once`, `a_long_retry_after_is_reported_not_waited`, `a_stale_clock_is_corrected_by_the_servers_and_signed_again`, `paused_and_used_up_are_never_retried`, `signed_times_only_go_up`), `llm_trial/tests.rs` (`paused_and_unreachable_are_not_offered_for_a_while`) | Layer: unit | Gap: none.
- **Needs relay:** no
- **Status:** Shipped

### MD-16 — No-model notice banner

- **Duplicate:** tested under SH-20. This ID is kept so old references stay valid; don't test it separately.
- **Needs relay:** no

### MD-17 — Onboarding model step

- **Duplicate:** tested under ON-05, ON-06, ON-07, ON-08. This ID is kept so old references stay valid; don't test it separately.
- **Needs relay:** no

### MD-18 — Team LLM config (`.nandi/llm.yaml`) and Enterprise config panel

- **What:** A team repo can carry `.nandi/llm.yaml` (providers bedrock/azure/litellm/anthropic/openai/ollama, routing default/fallbacks, no secrets); precedence env (`NANDI_LLM_PROVIDER`, `NANDI_LLM_MODEL`) > repo > local; harness agents take its provider/model, native agents its native default model. Advanced shows what's in effect, with Sync.
- **Where:** Settings → Models & runtimes → Advanced → Enterprise config. `src/components/preferences/EnterpriseConfigSection.tsx`, `services/config/repo_config.rs`, `rpc/config.rs` (`get_repo_llm_config`, `reload_repo_llm_config`). HTTP `POST /api/rpc/get_repo_llm_config`, `POST /api/rpc/reload_repo_llm_config`. Event `config://repo_llm_changed`.
- **Preconditions:** A repo with `.nandi/llm.yaml`.
- **Steps:** 1. Add the file with `default: bedrock-primary`. 2. Click Sync. 3. Break the YAML, Sync. 4. Set `NANDI_LLM_MODEL=ollama:llama3`, restart.
- **Expected:** 2. Toast "Enterprise config synced", effective values shown, `repo_config_cache` row. 3. Toast "The repo's .nandi/llm.yaml has a problem". 4. Default model for calls is `ollama:llama3`. File changes on disk are picked up by mtime without Sync.
- **Edge / negative cases:** invalid env model ignored; `NANDI_LLM_*` names are not read.
- **Automation:** Covered by: `repo_config.rs` tests, `src/components/preferences/EnterpriseConfigSection.test.tsx` | Layer: api | Gap: none.
- **Needs relay:** no
- **Status:** Shipped

### MD-19 — AWS sign-in for Bedrock (profiles, SSO login, check)

- **What:** Shows the AWS CLI version (needed for SSO), the profiles from the AWS config with their kind (SSO, access keys, assumed role, credential process, default chain), a Check that resolves credentials (account, ARN with show/hide), "Log in with SSO" in a dialog with the device code and a link, and whether a Bedrock API key is set (environment or Claude Code settings).
- **Where:** Settings → Cloud credentials → AWS → "Sign-in for Bedrock models". `src/components/harness/AwsAuthPanel.tsx`, `SsoLoginDialog.tsx`, `aws-identity.ts`, `rpc/aws_auth.rs` (`detect_aws_cli`, `list_aws_profiles`, `get_aws_profile`, `start_aws_sso_login`, `poll_aws_sso_login`, `check_aws_credentials`, `get_aws_bedrock_api_key_status`), `services/harness/aws_auth.rs`, `aws_config_parser.rs`. HTTP `/api/aws/cli`, `/api/aws/profiles`, `/api/aws/profiles/{name}`, `POST /api/rpc/start_aws_sso_login`, `POST /api/rpc/poll_aws_sso_login`, `POST /api/rpc/check_aws_credentials`, `POST /api/rpc/get_aws_bedrock_api_key_status`. Events `aws://profile_changed`, `aws://credentials_expired`.
- **Preconditions:** AWS CLI v2, an SSO profile.
- **Steps:** 1. Pick the profile, Check. 2. Let the session expire, Check. 3. Log in with SSO, approve in the browser.
- **Expected:** "Works" with account; "Your SSO session has expired: log in again."; dialog "Waiting for you to approve in the browser…" then "Logged in.".
- **Edge / negative cases:** no AWS CLI ("AWS CLI not installed (needed for SSO login)"); no profiles ("No AWS profiles in your AWS config. Run aws configure sso to add one."); Cancel during login.
- **Automation:** Covered by: `src/components/harness/aws-auth.test.tsx`, `aws-identity.test.ts`, `aws_auth.rs`, `aws_config_parser.rs` tests | Layer: manual (real AWS) | Gap: none.
- **Needs relay:** no
- **Status:** Shipped

### MD-20 — Bedrock model picker

- **What:** Lists Bedrock models from a bundled registry (Anthropic native in Claude Code vs third-party through the gateway, tested/untested/known issues/unsupported badges), filterable, refreshable from Bedrock; picking one says how Claude Code reaches it; "Needs AWS sign-in:" with a Cloud credentials link.
- **Where:** Settings → Models & runtimes → Coding agents → "Bedrock models". `src/components/harness/BedrockModelSelector.tsx`, `RuntimesSection.tsx` (`BedrockGateway`), `rpc/bedrock.rs` (`list_bedrock_models`, `refresh_bedrock_models`), `services/harness/bedrock_models.rs`, `bedrock_model_registry.json`. HTTP `POST /api/rpc/list_bedrock_models`, `POST /api/rpc/refresh_bedrock_models`. Event `bedrock://models_refreshed`.
- **Preconditions:** AWS sign-in for refresh.
- **Steps:** 1. Open the selector, filter "llama". 2. Refresh.
- **Expected:** Grouped list with badges; refresh updates `bedrock_models_cache`.
- **Edge / negative cases:** not signed in (refresh error toast); the pick isn't saved anywhere (only drives the gateway start button).
- **Automation:** Covered by: `bedrock_models.rs` tests, `harness-ui.test.tsx` | Layer: api | Gap: selection not persisted.
- **Needs relay:** no
- **Status:** Partial (chosen model is not saved as a runtime default)

### MD-21 — LiteLLM gateway for third-party Bedrock models

- **What:** For a third-party Bedrock model, "Start gateway" runs `ghcr.io/berriai/litellm:v1.102.0` as `nandi-litellm` on Docker network `nandi-harness` (its way to Bedrock) only, published on `127.0.0.1:4000`, with aliases `nandi-bedrock` / `nandi-bedrock-small`, AWS credentials and a per-start master key in its env (config file has no secrets). Coding agents reach it only through the egress proxy's `/anthropic` route with their proxy token; the host adds the master key and forwards only model calls. Status shows running/stopped and "Serving <model> at <endpoint>", with Stop.
- **Where:** Bedrock models block → Start gateway / `LitellmGatewayStatus.tsx`; `rpc/bedrock.rs` (`start_litellm_gateway`, `stop_litellm_gateway`, `get_litellm_gateway_status`), `services/harness/gateway.rs`, `runtimes/nandi-harness/litellm-config-template.yaml`. HTTP `POST /api/rpc/get_litellm_gateway_status`, `POST /api/rpc/start_litellm_gateway`, `POST /api/rpc/stop_litellm_gateway`. Event `bedrock://gateway_status`.
- **Preconditions:** Docker, AWS sign-in, image pullable.
- **Steps:** 1. Pick a Llama model, Start gateway. 2. `docker ps`. 3. Run a `runtime: claude-code` agent with `runtime_config.gateway: litellm`. 4. Stop.
- **Expected:** Ready within 90 s; container on `127.0.0.1:4000`; `docker inspect nandi-litellm` lists only `nandi-harness`; agent run goes through it with no model hosts opened on the proxy (SB-15) and no master key in the agent container's env; Stop removes it.
- **Edge / negative cases:** invalid model id rejected (`valid_model_id`); readiness timeout; agent needing a different model restarts it; a call to a LiteLLM admin route through the proxy gets 404. A second Nandi with another `NANDI_HOME` starts `nandi-litellm-<tag>` on a free port and leaves the first home's `nandi-litellm` running, with its own AWS identity.
- **Automation:** Covered by: `gateway.rs` tests (`the_default_home_keeps_its_gateway_and_others_get_their_own`, `a_service_touches_only_its_own_container_and_port`) | Layer: manual | Gap: two homes side by side with Docker are by hand.
- **Needs relay:** no
- **Status:** Shipped

### MD-22 — Free tokens linked to the connected email (no sign-in)

- **What:** The free tokens count per computer (all Nandis on it share them). There is no sign-in button: once Outlook or Gmail is connected, the trial links itself to that email (in the background after connecting, and whenever the card finds the computer unlinked), and the card says "Linked to <email>: your free tokens are shared by all your computers."; until then "These free tokens count for this computer. Connect Outlook or Gmail in Settings › Email to share them across your computers." Linking sends a fresh ID token of the identity's mailbox to the gateway (`POST /v1/link`); every call carries the machine hash (the trial's salt), signed. The computer's earlier usage counts toward the person.
- **Where:** `LlmKeysSection.tsx` (`TrialLink`), `lib/free-trial.ts` (`trialLinkLine`), `llm_trial/mod.rs` (`account`, `link`, `link_soon`), `llm_trial/gateway.rs` (`link`, the `X-Nandi-Machine` header, `nandi-trial-v2`), `email/mod.rs` (`connect` calls `link_soon`).
- **Preconditions:** A gateway with `NANDI_TRIAL_GOOGLE_CLIENT_ID` / `NANDI_TRIAL_MICROSOFT_CLIENT_ID` set to the build's mail client IDs.
- **Steps:** 1. Fresh home, no email: open the card. 2. Connect Gmail in Settings › Email, reopen the card. 3. On a second computer, connect the same email.
- **Expected:** 1. The per-computer line, no sign-in buttons. 2. "Linked to <email>". 3. Both cards show the same used/limit.
- **Edge / negative cases:** a computer already linked to another email shows "This computer's free trial is linked to another email…"; a Nandi copied to another computer gets the machine-mismatch sentence; a mailbox that can't give an ID token leaves the trial working per computer.
- **Automation:** Covered by: `gateway_tests.rs` (`linking_sends_the_id_token`, `the_signing_string_matches_the_gateway`, `every_error_code_has_a_clear_message`), `LlmKeysSection.test.tsx` ('says the tokens count per computer…', 'shows the linked email'), `free-trial.test.ts`, trial-gateway `tests/gateway.rs` | Layer: unit | Gap: the live gateway with real ID tokens is manual.
- **Needs relay:** no
- **Status:** Shipped

### MD-23 — Try free tokens

- **What:** **Try free tokens** on the Free tokens card sends one short hello straight through the trial gateway, whatever the model settings and even when the person's own model answers every other call, then shows "Free tokens answered: “…” <left> of <limit> left." It changes no setting and caps the reply at 64 tokens. An error (used up, paused, unreachable) shows as a toast in the trial's own words.
- **Where:** `LlmKeysSection.tsx` (`TryFreeTokens`), `llm_trial/mod.rs` (`try_it`, `TrialTry`), `llm_keys.rs` and `rpc/llm_keys.rs` (`try_free_trial`).
- **Preconditions:** A build with `NANDI_TRIAL_GATEWAY_URL` (or the same variable at run time).
- **Steps:** 1. With a Claude sign-in present, open Settings › Models › Free tokens and click **Try free tokens**.
- **Expected:** 1. A one-sentence answer from the trial and the allowance a few tokens lower; the default model and the switch are unchanged.
- **Edge / negative cases:** used up or paused: the toast says so and nothing is charged; no gateway in the build: the card isn't shown.
- **Automation:** Gap: no unit test drives `try_it` against the fake gateway yet; checked live on 2026-11-22 (one call, 69 tokens). | Layer: manual
- **Needs relay:** no
- **Status:** Shipped

## Sandbox security and egress

### SB-01 — Container hardening (tool and coding-agent containers)

- **What:** Both container kinds run with read-only root filesystem, tmpfs for `/tmp` and the home dir (owned by the container's user), the agent user set by the app (`runtime::AgentUser`: the image's `1000:1000` on Docker Desktop, the host user's own uid and gid on a Linux engine, never root, with `HOME` and `USER` set), `cap_drop ALL`, `no-new-privileges`, pids limit (256 native, 512 harness), memory and CPU limits from agent.md `memory_mb` and `cpu` (both kinds default to 1024 MB and 1 CPU), Docker's default seccomp; harness containers use `--rm --init`, native ones `init: true` (since #9). Network isolation is SB-13.
- **Where:** `src-tauri/src/runtime.rs` (`AgentUser`, `container_config`), `src-tauri/src/sandbox.rs` (`SandboxSpec`), `services/harness/adapter.rs`; Dockerfiles label `org.nandi.sandbox="7"`. Stdio connector containers get the same hardening (CP-22).
- **Preconditions:** Docker, both images built (`sandbox=5`).
- **Steps:** 1. Start a native agent container and a harness run. 2. `docker inspect` both. 3. From a tool call, `touch /usr/x`; `id`. (Same as `docs/developer/sandbox-test-checklist.md` 1.2–1.5.)
- **Expected:** `ReadonlyRootfs: true`, `User: 1000:1000` on Docker Desktop (`<your uid>:<your gid>` on a Linux engine), `CapDrop: [ALL]`, `SecurityOpt: [no-new-privileges]`, `PidsLimit` set, tmpfs mounts; write to `/usr` fails; the workdir is writable.
- **Edge / negative cases:** older image refused (RT-03); pip/npm caches only in tmpfs; on a Linux engine a host user other than uid 1000 (GitHub's runner is 1001) can write the workdir and its writable shared folders, nothing is made world-writable; Nandi run as root there keeps uid 1000.
- **Automation:** Covered by: `runtime.rs` tests, `adapter.rs` tests, `harness_containers_get_the_native_limits_unless_agent_md_sets_them`; `sandbox_suite.rs` (`pnpm run test:sandbox`, the CI job `sandbox` on a Linux runner with Docker and the published images): `the_native_container_is_locked_down` and `the_coding_agent_container_is_locked_down` inspect both kinds (read-only root, `CapDrop [ALL]`, `no-new-privileges`, pids 256 / 512, `Init`, the agent user and `id -u` inside, the tmpfs mounts, the workdir writable with no folder opened up) and plant host credentials (for each coding agent: Claude Code's `.credentials.json` refresh token, an OpenAI key in the host env and as Nandi's key, `~/.aws/credentials`, an SSO cache, a `pip.conf` and an `.npmrc` token, provider and AWS keys in the keychain, host env tokens) around the agent's folders and in the coding agent's detected home: none is in the env or in any file inside (`grep -r` over `/`) | Layer: api (Docker) | Gap: none. A coding-agent container gets no Claude token in any sign-in mode: only the session's proxy token, as `ANTHROPIC_AUTH_TOKEN`; the host adds the real credential (`claude_code.rs`, `docs/developer/sign-in.md`).
- **Needs relay:** no
- **Status:** Shipped

### SB-02 — Ask before CLI tools act (harness approvals)

- **What:** For Claude Code, Codex and Gemini CLI, tool kinds in the agent's `requires_approval` (default `shell` and `write_file`) wait on an Inbox approval (rows marked `harness:`); the decision reaches the waiting CLI call directly; no decision within an hour rejects it; a run that ends stops waiting; after a restart nothing waits, so deciding such an approval cancels its run.
- **Where:** Inbox approval card (other area) for the request; `services/harness/approvals.rs` (`decide`, `is_waiting`, `close_stale`, `CALL_PREFIX`), `services/harness/acp.rs`, `src/components/inbox/approval-model.ts`. Event `harness://permission_request`.
- **Preconditions:** Docker, harness image, a working CLI sign-in; agent with default `requires_approval`.
- **Steps:** 1. Ask a claude-code agent to run `ls`. 2. Approve in the Inbox. 3. Repeat and Reject. 4. Repeat, restart the app before deciding, then decide.
- **Expected:** 1. Run pauses with an Inbox approval. 2. Command runs, run continues. 3. CLI gets a rejection and the run continues/ends accordingly. 4. Deciding cancels the run (`close_stale`).
- **Edge / negative cases:** one-hour TTL (`APPROVAL_TTL_MS`); run cancelled while waiting; `requires_approval: []` (no prompts).
- **Automation:** Covered by: `approvals.rs` tests, `acp.rs` tests, `src/components/inbox/approval-model.test.ts`, `src/components/views/RunDetailView.test.tsx` | Layer: manual (real CLI) + unit | Gap: no end-to-end test with a CLI.
- **Needs relay:** no
- **Status:** Shipped

### SB-03 — Egress proxy server and per-container tokens

- **What:** One host server on `127.0.0.1:11435` (another free port if taken) is the only way out for every agent container, native and coding agents; since #9 containers reach it as `nandi-egress:11435` through the relay (SB-14), which forwards without deciding anything. Every route needs that container's proxy token; a body `agent_id` naming another agent is refused 403; capabilities are re-read per request: the agent's agent.md narrowed by its policies (`RepoStore::skill`, PO-13), or for a stdio connector's container (`connector:<id>`) its package registries and `config.network` (CP-22).
- **Where:** `src-tauri/src/services/egress/mod.rs` (`start_server`, `proxy_port`, `container_env`), `src-tauri/src/runtime.rs` (`ProxyTokens::issue/revoke/agent_for`). Docs `docs/developer/egress.md`.
- **Preconditions:** App running.
- **Steps:** 1. `curl http://127.0.0.1:11435/fetch` with no token. 2. With a token and another agent's id.
- **Expected:** 401; 403.
- **Edge / negative cases:** port taken by a second instance (proxy binds elsewhere; the relay is recreated for the new port, label `org.nandi.egress.target`, checklist 4.11); token revoked on container stop; coding agents get a token too (`ProxyTokens::issue` in `runtime_router::resolve_runtime`).
- **Automation:** Covered by: `services/egress/mod.rs` tests | Layer: api | Gap: none.
- **Needs relay:** no
- **Status:** Shipped

### SB-04 — LLM proxy for containers (`POST /llm`)

- **What:** Containers ask for completions with `NANDI_LLM_PROXY_TOKEN`; the host injects the provider key, so keys never enter native containers; the agent in `llm.log` comes from the token (`source: proxy`); body limit 8 MB.
- **Where:** `services/egress/llm_proxy.rs`.
- **Preconditions:** Running native container; a key.
- **Steps:** 1. From inside the container, `curl -H "Authorization: Bearer $NANDI_LLM_PROXY_TOKEN" -d '<LlmRequest>' $NANDI_LLM_PROXY_URL`.
- **Expected:** `LlmResponse` JSON; `llm.log` line with the agent id.
- **Edge / negative cases:** bad token 401; oversized body 413.
- **Automation:** Covered by: `llm_proxy.rs` tests | Layer: api | Gap: none.
- **Needs relay:** no
- **Status:** Shipped

### SB-05 — Allow-listed HTTP fetch (`POST /fetch`)

- **What:** HTTP requests to hosts in the agent's `network.allow` (optional `methods`, wildcard subdomains, a rule with no port covers any port, with a port only that one); anything else denied; redirects are returned, not followed.
- **Where:** `services/egress/http_proxy.rs`, `services/egress/capabilities.rs`.
- **Preconditions:** Agent with `network.allow: [{host: api.github.com, methods: [GET]}]`.
- **Steps:** 1. GET api.github.com via `$NANDI_FETCH_PROXY`. 2. POST it. 3. GET example.com. 4. Edit agent.md to allow example.com, retry without restart.
- **Expected:** 1 allowed; 2, 3 denied (403); 4 allowed immediately. All entries in `egress.log`.
- **Edge / negative cases:** `*.example.com` matches `example.com`, any depth of subdomain and any port, never `evilexample.com`; a rule with a port matches only that port; bare `*` only the default port; an internal address only by a rule naming it with its exact port; 3xx returned to caller. Retest: allow `*.example.com` and fetch `https://example.com`, `https://a.b.example.com:8443` (allowed) and `https://evilexample.com` (403); allow `localhost:8080` and fetch `localhost:9090` (403).
- **Automation:** Covered by: `http_proxy.rs`, `capabilities.rs` tests | Layer: api | Gap: none.
- **Needs relay:** no
- **Status:** Shipped

### SB-06 — HTTPS tunnel (`CONNECT` via `HTTPS_PROXY`)

- **What:** Tools honoring `HTTPS_PROXY` tunnel through the relay and the proxy (Basic auth password = token) to allowed hosts on any port (or only the rule's port, when it names one); hosts whose rule limits methods are refused (methods not visible in TLS); `keys` agents can also tunnel to `*.amazonaws.com`; a coding agent's model hosts are added for its run (SB-15). Since #9 the tunnel is enforced, not advisory: the container has no other route out (SB-13).
- **Where:** `services/egress/tunnel.rs`, `services/egress/mod.rs` (`start_server` sends `CONNECT` to `tunnel::handle_connect`).
- **Preconditions:** Agent with an unrestricted `network.allow` host.
- **Steps:** Follow `docs/developer/sandbox-test-checklist.md` 4.3 (the images have no `curl`: use the Python `urllib` line) and 4.4: 1. Fetch an allowed host. 2. Fetch an unlisted host. 3. Fetch a method-limited host. 4. Repeat 1 with the proxy variables unset (`env -u HTTPS_PROXY -u https_proxy -u HTTP_PROXY -u http_proxy`).
- **Expected:** 1 works; 2 and 3 refused by the proxy; 1–3 in `egress.log` (allowed / denied); 4 fails with no route.
- **Edge / negative cases:** `HTTP_PROXY` points at the same address, but the proxy serves only `CONNECT` and its `/llm`, `/aws`, `/fetch` routes, so a plain `http://` URL through it doesn't reach the site (use `$NANDI_FETCH_PROXY`); `git` honors `HTTPS_PROXY` and is refused for unlisted hosts (checklist 4.7).
- **Automation:** Covered by: `tunnel.rs` tests (real CONNECT through the server); `sandbox_suite.rs` (`pnpm run test:sandbox`, the CI job `sandbox` on a Linux runner with Docker and the published images): from inside both container kinds, a CONNECT with the container's own `HTTPS_PROXY` to an allowed host gets `200` and one to a host outside `network.allow` gets `403` | Layer: api | Gap: none.
- **Needs relay:** no
- **Status:** Shipped (was Partial until #9 `d9af777`: containers were on the default bridge network)

### SB-07 — AWS proxy and scoped STS sessions

- **What:** `POST /aws/{service}/{action}` runs AWS calls (MVP: S3 GetObject/PutObject/ListObjects) under a GetFederationToken session limited to the agent's `aws` grants (1 h, cached per agent+policy hash until 60 s before expiry); `aws.mode: keys` instead gives the container no key: its AWS config runs a helper that fetches scoped, short-lived keys from `GET /aws/credentials` as the SDK needs them (start fails without an AWS sign-in).
- **Where:** `services/egress/aws_proxy.rs`, `credentials.rs` (`CredentialsManager::assume_role`), `capabilities.rs` (`session_policy`).
- **Preconditions:** AWS access key set (SB-08), agent with `aws` grants.
- **Steps:** 1. Get an allowed object. 2. Get one outside `resources`. 3. Start a `keys` agent with no key.
- **Expected:** 1 ok; 2 denied by the proxy (and by AWS); 3 start error.
- **Edge / negative cases:** `ListObjects` needs the bucket ARN; changing key/region clears the cache.
- **Automation:** Covered by: `aws_proxy.rs`, `credentials.rs`, `capabilities.rs` tests | Layer: api (injected executors) + manual (real AWS) | Gap: none.
- **Needs relay:** no
- **Status:** Shipped

### SB-20 — AWS proxy mode: SDKs and the CLI through Nandi's endpoint

- **What:** A `mode: proxy` agent with grants gets `AWS_ENDPOINT_URL=http://nandi-egress:11435/aws/sigv4`, a generated config (`/agent/aws/proxy-config`: path-style S3, standard retries) and placeholder keys (the access key ID names its proxy token, the secret is the token). The endpoint checks each call's signature, service, region, action and resources, asks for changing actions with an `aws_call` card (service, action, region, resources, parameters table, headers, unattended warning), and signs it again with the agent's scoped session.
- **Where:** `services/egress/aws_sigv4_proxy.rs`, `aws_helper.rs` (`proxy_config_text`), `egress/mod.rs` (`aws_proxy_env`), `AwsCallDetails.tsx`, `aws-call-model.ts`. Developer notes: [egress.md](../developer/egress.md#proxy-mode).
- **Preconditions:** An AWS sign-in with a role (Settings → Cloud credentials), an agent with `aws: {mode: proxy, role, services: [...]}`, an image with boto3 or the AWS CLI.
- **Steps:** 1. Ask the agent to list EC2 instances (`aws ec2 describe-instances`). 2. Ask it to read an S3 object outside its `resources`. 3. Ask it to terminate an instance it may terminate. 4. Approve the card. 5. Ask for an action its grants don't name.
- **Expected:** 1 runs at once. 2 "not granted". 3 a card with the instance ARN and the parameters table; nothing runs before 4. 4 runs once. 5 "not granted", nothing reaches AWS. `printenv` in the container shows no AWS session key.
- **Edge / negative cases:** started by a schedule: the card warns nobody may be watching; a call with no run: refused; a JSON body with a key twice, a parameter naming a resource Nandi doesn't check (`ImageId`, `dependsOn[].jobId`): refused under grants with resources; an S3 copy, batch delete or multipart upload: refused; a 400-character command or 60 parameters: the card says what it cut and **Show full request** has the rest; signed out: the agent starts and each call says "log in again"; `curl https://s3.amazonaws.com` from the container: refused by the proxy even with `network.allow: ['*']`.
- **Automation:** Covered by: `aws_sigv4_proxy.rs` (`s3_get_put_list_route_and_resource_check`, `batch_terminate_resource_glob`, `ec2_instance_resource_check`, the 2.4a/b tests), `aws_helper.rs` (`proxy_config_points_at_nandi_with_path_style_s3`), `egress/mod.rs` (`proxy_agents_get_the_endpoint_and_placeholder_keys`), `aws-call-model.test.ts`, `AwsCallDetails.test.tsx`; `sandbox_suite.rs` (`boto3_in_container_uses_proxy_with_placeholder_keys`, `aws_cli_ungranted_call_denied_by_proxy`, `planted_host_aws_files_absent_in_container`; `pnpm run test:sandbox`) | Layer: api + component + sandbox (fake AWS) + manual (real AWS) | Gap: no real-AWS run in CI.
- **Needs relay:** no
- **Status:** Built (corporate release 2.4)

### SB-08 — AWS access key and region for agents' AWS calls

- **What:** A write-only "Access key ID" + "Secret access key" and "Region", used for agents' AWS calls through Nandi; shown redacted (`AKIA…WXYZ`); removable with confirmation ("Remove the AWS access key?", Remove key).
- **Where:** Settings → Cloud credentials → AWS → "Access key for agents" (`data-settings-focus="aws-access-key"`). `CloudCredentialsSection.tsx` (`AccessKeyForm`), `rpc/egress.rs` (`get_egress_status`, `set_aws_credentials`, `set_aws_region`). HTTP `POST /api/rpc/{command}`. Keychain `nandi.aws.access_key`, `nandi.aws.secret_key`, `nandi.aws.region`.
- **Preconditions:** An IAM key.
- **Steps:** 1. Enter key and region, click Save credentials. 2. Reload. 3. Click Remove, then Remove key.
- **Expected:** Toast "AWS credentials saved"; status shows redacted id and region; secret never returned; remove asks first, then "AWS credentials removed".
- **Edge / negative cases:** status load error ("Couldn’t read the AWS settings."); `Debug` output redacted.
- **Automation:** Covered by: `credentials.rs`, `egress/mod.rs` tests | Layer: api | Gap: no UI test for `CloudCredentialsSection`.
- **Needs relay:** no
- **Status:** Shipped

### SB-16 — Each agent's AWS identity: its own profile, the access key, or the sign-in

- **What:** An agent's AWS calls run as, in order:
  1. The AWS profile chosen for it: agent page → Settings → AWS → "AWS profile", saved as agent.md `aws.profile`.
  2. The access key in Settings → Cloud credentials.
  3. The sign-in profile there (`AWS_PROFILE`, else the SDK's default chain).

  Long-term keys (the access key, or a profile with static keys) are narrowed to the agent's grants with STS GetFederationToken. Temporary keys (SSO, assume-role, credential_process) can't be narrowed, so they serve only the `/aws` proxy, which checks every call against the grants. A `keys`-mode agent with only temporary keys needs `aws.role`; without one it doesn't start, and says why. Sessions are cached per agent, grants and profile.

- **Where:** `services/egress/credentials.rs` (`CredentialsManager::session`, `SessionUse`, `SignInKeys`), `harness/aws_auth.rs` (`agent_keys`, `agent_sign_in`), `aws_proxy.rs`, `egress/mod.rs` (`container_env`), `repo_service.rs` (`aws_profile`), `src/components/agents/AwsProfileField.tsx`, `AgentSettingsTab.tsx`.
- **Preconditions:** Two AWS profiles (one SSO, one with static keys), an agent with an `aws:` section granting `s3:ListObjects` on a bucket.
- **Steps:**
  1. Remove the access key. Sign in with the SSO profile on Cloud credentials. Ask the agent to list the bucket.
  2. On the agent's Settings, choose the static-keys profile; save; ask again.
  3. Set `aws.mode: keys` and choose the SSO profile; start the agent.
  4. Clear the profile and add an access key; ask again.
- **Expected:**
  - Step 1: listed with the sign-in.
  - Step 2: listed as the chosen profile; agent.md has `aws: profile:` and its grants unchanged.
  - Step 3: refused with "AWS profile '…' gives temporary sign-in keys…, use proxy mode, or add an access key".
  - Step 4: listed with the key.
  - The AWS section shows only for agents with an `aws:` section or a profile. "Default: the access key, else the sign-in" clears it. A saved profile missing from the AWS config shows "(not in your AWS config)".
- **Edge / negative cases:**
  - An expired SSO sign-in says to log in again from Settings → Cloud credentials (`aws sso login --profile …`).
  - A profile name with spaces is refused on save.
  - Clearing the profile of an agent with no grants removes its `aws:` section.
- **Automation:** Covered by: `credentials.rs` tests (`without_a_key_agents_use_the_sign_in`, `an_agent_s_own_profile_wins_over_the_key`), `repo_service.rs` (`the_aws_profile_is_set_and_cleared_without_touching_the_grants`), `useAgentEditor.test.ts`, `AwsProfileField.test.tsx` | Layer: unit | Gap: live AWS (`manual`).
- **Needs relay:** no
- **Status:** Shipped

### SB-17 — Log in and set up AWS profiles in Cloud credentials

- **What:** Settings → Cloud credentials → Sign-in offers what each profile needs: **Log in** for SSO (`aws sso login`) and for `login_session` profiles where the CLI has `aws login`; **Replace keys** for an access-key profile. **Add access keys** writes a new profile with `aws configure` (secret on stdin). **Add SSO profile** takes the start URL and SSO region, opens the IAM Identity Center sign-in with the code, then lists the accounts and roles to pick from, writes the profile with `aws configure set`, and runs `aws sso login` for it. Nandi writes no AWS file itself.
- **Where:** `harness/aws_auth/setup.rs` (`save_key_profile`, `start_sso_setup`, `poll_sso_setup`, `finish_sso_setup`), `aws_auth.rs` (`start_sso_login`, `detect_cli` `supportsLogin`), `aws_config_parser.rs` (`ConsoleLogin`); commands `save_aws_key_profile`, `start_aws_sso_setup`, `poll_aws_sso_setup`, `finish_aws_sso_setup`, `cancel_aws_sso_setup`; HTTP `POST /api/rpc/save_aws_key_profile`, `POST /api/rpc/start_aws_sso_setup`, `GET|DELETE /api/aws/sso/setup/{id}`, `POST /api/rpc/finish_aws_sso_setup`; `AwsAuthPanel.tsx`, `AwsKeysDialog.tsx`, `AwsSsoSetupDialog.tsx`, `aws-setup-model.ts`.
- **Preconditions:** The AWS CLI v2. For SSO, an IAM Identity Center start URL you can sign in to.
- **Steps:**
  1. Add access keys: name `build`, a key ID and secret, region `eu-west-1`.
  2. Pick `build`; Replace keys with new ones, region blank.
  3. Add SSO profile: your start URL and SSO region; approve in the browser; pick an account and role; Save and log in; approve the CLI's login.
  4. Pick the new profile and Check.
- **Expected:**
  - Step 1: the profile appears and is selected; the credentials file has it; the secret is never shown again.
  - Step 2: the keys change and the region stays.
  - Step 3: the code shows, the accounts and roles list, the name is suggested (`prod-readonly`), and the login dialog says Logged in.
  - Step 4: Works, with the account.
- **Edge / negative cases:** a name with spaces, a bad region, or an `http://` start URL is refused before saving; a denied or expired sign-in says so with Try again; closing the dialog drops the setup; an account or role not in the list is refused by the backend; no AWS CLI disables both Add buttons with "Install the AWS CLI v2"; a console profile on a CLI without `aws login` says to update it.
- **Automation:** Covered by: `aws_auth/setup.rs` tests (rules, stdin answers, settings, the device sign-in against a fake directory, denied, the real CLI writing both kinds in an ignored test), `aws_config_parser.rs` (console profile), `aws-auth.test.tsx` (add keys, the SSO flow, Log in per kind), `aws-setup-model.test.ts` | Layer: unit | Gap: a live IAM Identity Center sign-in (`manual`).
- **Needs relay:** no
- **Status:** Shipped

### SB-21 — AWS login helper: the company's own renew program

- **What:** Settings → Cloud credentials → AWS → **Login helper** holds one definition: name, program (a full path or a name on PATH, never a shell line, never a `.bat`/`.cmd`), arguments one per line with `{profile}` `{account}` `{role}` `{region}` `{username}`, the AWS profile, the placeholder values, Show its window, and a timeout (300 s default, 900 s max). **Save and approve** shows a native dialog naming the resolved program path and the filled arguments; on Approve it writes `settings.yaml` (`aws_login_helper:`) and keeps the SHA-256 of the definition and the resolved path in the keychain. Main window only: the companion window and browsers are refused. **Renew** runs it on the host with a cleared environment and `AWS_PROFILE` set, kills the process tree on timeout, then runs the AWS whoami on the profile. The last run line shows the ARN and account, or why it failed. A definition edited since its approval, or one that now finds a different program on PATH, doesn't run. A helper in `settings.yaml` that doesn't check out is ignored (and kept as written); the rest of the settings still load. Runs show in Logs › Logins.
- **Where:** `services/domain/login_helper.rs` (definition, placeholders, hash, scrubbing), `services/harness/login_helper.rs` (runner, env, approval, log), `desktop/aws_login_helper.rs` (`get_aws_login_helper`, `save_aws_login_helper`, `renew_aws_login_helper`, desktop-only); `LoginHelperPanel.tsx`, `login-helper-model.ts`, `useAwsAuth.ts`. Keychain `nandi.aws.login_helper.approved`. Log `~/.nandi/local/logs/aws-login-helper.log` (hash chained: helper, hash, times, exit code, account and ARN, a scrubbed output tail).
- **Preconditions:** A profile your own login program refreshes (or `aws` with an SSO profile: program `aws`, arguments `sso`, `login`, `--profile`, `{profile}`).
- **Steps:**
  1. Fill the form, turn on Show its window, Save and approve.
  2. Press Renew and finish the login in its window or browser.
  3. Edit `aws_login_helper.args` in `settings.yaml` by hand, reopen Settings, press Renew.
  4. Set the timeout to 5 and use a program that waits longer.
- **Expected:**
  - Step 2: "Renewed now: arn:aws:… (account …)".
  - Step 3: Settings says the helper changed since it was approved; Renew is off until you save it again; a run refused this way is logged.
  - Step 4: "didn't finish within 5 seconds"; the program and its children are gone.
- **Edge / negative cases:** a placeholder with no value, a relative path, a value with a line break, or a timeout over 900 is refused before saving; a program not on PATH says to use its full path; an exit code other than 0 says so without running whoami; no agent tool can start it.
- **Automation:** Covered by: `domain/login_helper.rs` tests (placeholders, no split, refused values, hash, scrubbing), `harness/login_helper_tests.rs` (cleared env, exit codes, timeout kills the tree, scrubbed output, approval, result words, log), `domain/settings.rs` (round trip), `login-helper-model.test.ts` | Layer: unit | Gap: a company login program with MFA (`manual`).
- **Needs relay:** no
- **Status:** Shipped

### SB-09 — Egress audit log (`egress.log`)

- **What:** Every `aws`, `fetch` and `tunnel` request, allowed or denied, is appended as JSON to `~/.nandi/local/logs/egress.log`, with URL query strings and userinfo dropped.
- **Where:** `services/egress/mod.rs`, `src-tauri/src/audit.rs` (`AuditLog::Egress`).
- **Preconditions:** Egress traffic.
- **Steps:** 1. Make allowed and denied requests with `?token=x` in the URL. 2. Read the file.
- **Expected:** Entries with agent, route, host, decision; no query strings or secrets.
- **Edge / negative cases:** since #9 coding agents' tunnels are logged too, including their model hosts (`api.anthropic.com` allowed for that agent, checklist 4.6).
- **Automation:** Covered by: `egress/mod.rs` tests | Layer: unit | Gap: none.
- **Needs relay:** no
- **Status:** Shipped

### SB-10 — Internet access settings page

- **What:** "Allowed sites by agent" lists each agent's allowed sites ("No internet access" when none, "Any site" for `*`) with Edit (opens the agent's Settings, where they're changed: AG-29), an Agent filter ("All agents"), "Recent" egress requests with relative times and "See all in Logs", a warning when the proxy is down, and the proxy details under Advanced. A blocked fetch or tunnel by an agent made here has **Allow**, which adds that site (with its port unless 443) to the agent's agent.md and toasts "{agent} can now reach {site}".
- **Where:** Settings → Internet access. `src/components/settings/sections/InternetAccessSection.tsx`, `src/hooks/useEgressStatus.ts`, `useAllowSite` (`useAgentEditor.ts`), `get_egress_status` (`EgressStatus.recentEntries`, `routes`, `proxyUrl`).
- **Preconditions:** Agents, some egress traffic, one blocked request.
- **Steps:** 1. Open the page. 2. Filter by one agent. 3. Click Edit. 4. Click Allow on a blocked request, then have the agent retry it.
- **Expected:** Rows per agent; filter updates URL params (`agentId`); "No internet requests yet." when empty; "Agents can’t reach the internet right now." when the proxy isn't serving. Step 4: the site shows in that agent's row and the retry is allowed.
- **Edge / negative cases:** no agents ("No agents yet." with a "Create an agent" link); no Allow on allowed requests, AWS calls, or installed agents; Allow on an agent that already allows any site changes nothing.
- **Automation:** Covered by: `InternetAccessSection.test.tsx` (Any site, Allow saves the site, none for installed agents), `network-access-model.test.ts` (`blockedSite`) | Layer: unit + ui-e2e | Gap: step 4's retry is manual.
- **Needs relay:** no
- **Status:** Shipped

### SB-11 — Egress environment injected into agent containers

- **What:** Native and (since #9) coding-agent containers get `NANDI_LLM_PROXY`, `NANDI_LLM_PROXY_URL` (`http://nandi-egress:11435/llm`), `NANDI_LLM_PROXY_TOKEN`, `NANDI_AWS_PROXY`, `NANDI_FETCH_PROXY`, `HTTPS_PROXY`/`https_proxy` and `HTTP_PROXY`/`http_proxy` (`http://nandi:<token>@nandi-egress:11435`), `NO_PROXY`/`no_proxy` (`nandi-egress,localhost,127.0.0.1`), and, for `keys` native agents, `AWS_CONFIG_FILE`, `AWS_SHARED_CREDENTIALS_FILE=/dev/null`, `AWS_REGION`: never a key. Only `NANDI_*` names otherwise.
- **Where:** `services/egress/mod.rs` (`proxy_env`, `container_env`), `runtime.rs` (`start_container`), `services/orchestrator/runtime_router.rs` (`plan`, for harness containers).
- **Preconditions:** Running native container.
- **Steps:** 1. Run `env` via a native agent's shell tool. 2. Ask a claude-code agent to run `env`.
- **Expected:** Variables present in both, each with its own token; no provider API keys or sign-ins in either kind of container (a coding agent's CLI holds only its proxy token).
- **Edge / negative cases:** the harness Test connection container (RT-10) gets none of these.
- **Automation:** Covered by: `egress/mod.rs` (`proxy_env_points_at_the_relay`), `runtime.rs` config test, `runtime_router.rs` (`coding_agents_leave_only_through_the_proxy_to_their_model`), `sandbox_suite.rs` (env has `nandi-egress:11435`, no `API_KEY`) | Layer: unit | Gap: none.
- **Needs relay:** no
- **Status:** Shipped

### SB-12 — Secrets in the OS keyring

- **Duplicate:** tested under DT-04. This ID is kept so old references stay valid; don't test it separately.
- **Needs relay:** no

### SB-13 — Agents' internal network (`nandi-agents`)

- **What:** Every agent container (native tool containers and coding-agent containers) joins only `nandi-agents`, a Docker bridge network created `--internal` (label `nandi.agents=1`): no route to the internet or the host. Its one way out is the relay (SB-14) to the egress proxy. A process that ignores `HTTPS_PROXY` gets nowhere. A home other than `~/.nandi` gets its own `nandi-agents-<tag>` and relay `nandi-egress-<tag>`; agents dial `nandi-egress` through the relay's network alias (DT-34). If a network of that name exists but isn't internal, it is refused, not used, and no agent starts.
- **Where:** `src-tauri/src/services/egress/relay.rs` (`AGENT_NETWORK`, `ensure_ready`, `ensure_network`, `ensure_agent_network`), `src-tauri/src/runtime.rs` (`container_config` `network_mode`), `services/orchestrator/runtime_router.rs` (`plan`: `Placement::Container { network: nandi-agents }`), `services/harness/adapter.rs` (`--network=`). Docs `docs/developer/egress.md` ("The agents' network").
- **Preconditions:** Docker, both images rebuilt at `org.nandi.sandbox=5`.
- **Steps:** Follow `docs/developer/sandbox-test-checklist.md` 4.2, 4.4 and 4.12: 1. Run any agent, then `docker network inspect nandi-agents --format "{{.Internal}}"`. 2. From a native agent's shell, fetch an allowed host with the proxy variables unset. 3. Quit, `docker network rm nandi-agents`, `docker network create nandi-agents` (not internal), run an agent.
- **Expected:** 1. `true`. 2. Fails with no route. 3. The run fails with "The Docker network nandi-agents exists but isn't internal. Remove it (docker network rm nandi-agents) and Nandi recreates it."; no container starts.
- **Edge / negative cases:** network created concurrently by two starts (second create error is ignored when the network now exists); the harness Test connection container is not on it (RT-10); the LiteLLM gateway also joins it (MD-21).
- **Automation:** Covered by: `runtime.rs` config test (`network_mode` `nandi-agents`), `runtime_router.rs` tests (network is `nandi-agents` with and without a gateway); `sandbox_suite.rs` (`pnpm run test:sandbox`, the CI job `sandbox` on a Linux runner with Docker and the published images): `the_agents_network_is_internal_or_refused` (the real network is internal; a same-named network that isn't is refused with the message above; a missing one is created internal with `nandi.agents=1`), and from inside both container kinds no connection to the internet (`1.1.1.1:443`), to the host's proxy port directly or to `host.docker.internal` | Layer: api (Docker) | Gap: none.
- **Needs relay:** no
- **Status:** Shipped

### SB-14 — Egress relay container (`nandi-egress`)

- **What:** Before an agent container starts, Nandi makes sure the `nandi-egress` relay is running. It runs from the image that is starting the agent (`python /opt/nandi/relay.py` in `nandi-runtime`, `node /opt/nandi/relay.mjs` in `nandi-harness`), sits on the default bridge and on `nandi-agents`, listens on `11435`, and forwards every connection to `host.docker.internal:<proxy port>`. On Docker Desktop that is the host's loopback, where the proxy listens; on a Linux engine (`host-gateway`) it is the default bridge's gateway, so before the relay starts the proxy also listens on that one address (from `docker network inspect bridge`; never on other interfaces; the token check stays the guard; an address that isn't the host's, as with Docker Desktop for Linux, is skipped). It holds no env, tokens or secrets and decides nothing: read-only root, `cap_drop ALL`, `no-new-privileges`, 64 MB, pids 64, `init`, user `1000:1000`. A relay that is stopped, off `nandi-agents`, or labelled for another proxy port (`org.nandi.egress.target`) is removed and recreated. If the relay can't be created or started, the agent doesn't start.
- **Where:** `src-tauri/src/services/egress/relay.rs` (`ensure_relay`, `reach_the_proxy`, `relay_config`, `RelayImage`, `RELAY_NAME`, `RELAY_PORT`, `TARGET_LABEL`), `egress/mod.rs` (`listen_on_bridge_gateway`), `runtimes/nandi-runtime/relay.py`, `runtimes/nandi-harness/relay.mjs`, `services/images/mod.rs` (build contexts include them).
- **Preconditions:** Docker, images at `org.nandi.sandbox=5`.
- **Steps:** 1. Run any agent; `docker ps --filter name=nandi-egress` (checklist 4.2). 2. `docker inspect nandi-egress` (networks, labels, `Config.Env`). 3. `docker stop nandi-egress`, run the agent again. 4. Start a second Nandi with another `NANDI_HOME` so its proxy takes another port, and run an agent (checklist 4.11).
- **Expected:** 1. Running. 2. On `bridge` and `nandi-agents`, label `org.nandi.egress.target=<proxy port>`, no env beyond the image's, `ReadonlyRootfs: true`. 3. Recreated and the agent reaches out again. 4. Relay recreated for the new port; the agent still reaches out. App log "Started the egress relay (nandi-egress → host port N)".
- **Edge / negative cases:** a relay left from an older run on a different port is replaced; attach or start failure removes the half-made relay and reports "Could not attach the egress relay" / "Could not start the egress relay"; two Nandi instances share the one relay name, and each agent start recreates it for its own proxy port, so after step 4 check whether the first instance's running agents still get out (their traffic now reaches the second proxy, which doesn't know their token).
- **Automation:** Covered by: `relay.rs` (`the_relay_forwards_to_the_host_proxy_and_holds_nothing`, `the_proxy_listens_on_the_bridge_s_ipv4_gateway`), `services/images/mod.rs` (`each_context_has_its_dockerfile_and_what_it_copies`); `sandbox_suite.rs` (`pnpm run test:sandbox`, the CI job `sandbox` on a Linux runner with Docker and the published images): `the_egress_relay_holds_nothing_and_is_replaced_when_wrong` (hardening, 64 MB, pids 64, on `bridge` and `nandi-agents`, target label, no env beyond its image's; replaced when stopped, off `nandi-agents` or labelled for another port, untouched when right), and both relays carry traffic (`relay.py` for the native test, `relay.mjs` for the coding agent's) to a proxy set up as the app's is (loopback, plus the bridge gateway on the Linux runner), while the gateway itself isn't reachable from an agent directly | Layer: api (Docker) | Gap: two Nandi instances sharing the one relay (step 4) is manual.
- **Needs relay:** no
- **Status:** Shipped

### SB-15 — Coding agents through the egress proxy, with their model hosts for the run only

- **What:** Coding-agent containers (Claude Code, Codex, Gemini CLI) get the proxy env with their own proxy token (SB-11), so their `network.allow` is enforced like a native agent's. The hosts their CLI needs for its own model calls are allowed on top of `network.allow` only while the run lasts: Claude Code `api.anthropic.com` (or `*.amazonaws.com` with AWS credentials, or the Azure endpoint's host); Codex `api.openai.com`, `chatgpt.com`, `auth.openai.com`; Gemini CLI `generativelanguage.googleapis.com`, `cloudcode-pa.googleapis.com`, `oauth2.googleapis.com`; an external gateway's endpoint host; none through the LiteLLM gateway (it's on `nandi-agents`) or for a `custom:` CLI. When the run ends, however it ends, the hosts are taken back.
- **Where:** `services/orchestrator/runtime_router.rs` (`model_hosts`, `HarnessPlan.egress_hosts`, `execute_harness_run`, `SessionHostsGuard`), `services/egress/mod.rs` (`allow_session_hosts`, `clear_session_hosts`, `with_session_hosts`).
- **Preconditions:** Docker, `nandi-harness` built at `org.nandi.sandbox=5`, a Claude Code agent with an Anthropic key (and optionally Codex / Gemini CLI agents).
- **Steps:** Follow `docs/developer/sandbox-test-checklist.md` 4.6–4.9: 1. Ask the Claude Code agent anything. 2. Ask it to run `git ls-remote https://gitlab.com/gitlab-org/gitlab.git`. 3. After the run, check that `api.anthropic.com` is no longer allowed for that agent (egress log, or a native run under the same agent id). 4. Optional, without Docker runs: `python -I scripts/proxy-probe.py probe.log 120` and run each CLI with `HTTPS_PROXY=http://nandi:tok@nandi-egress:11435`, as in the checklist.
- **Expected:** 1. It answers; `egress.log` shows `api.anthropic.com` allowed for that agent. 2. Refused unless the agent's `network.allow` lists `gitlab.com`. 3. Not allowed after the run. 4. `probe.log` shows `CONNECT api.anthropic.com:443`, `api.openai.com`, `generativelanguage.googleapis.com`, each with `auth=yes`.
- **Edge / negative cases:** Gemini CLI also calls `play.googleapis.com` (telemetry), which the proxy refuses (checklist "Known gaps"); session hosts are keyed by agent id, so any token for that agent gets them while the run lasts; Bedrock via AWS keys opens all of `*.amazonaws.com` for the run.
- **Automation:** Covered by: `runtime_router.rs` (`coding_agents_leave_only_through_the_proxy_to_their_model`, gateway test asserting no `egress_hosts`), `egress/mod.rs` (`a_session_s_hosts_are_allowed_only_while_it_runs`); `sandbox_suite.rs` (`pnpm run test:sandbox`, the CI job `sandbox` on a Linux runner with Docker and the published images) `the_coding_agent_container_is_locked_down`: for each coding agent that runs in the container (Claude Code and Codex; `every_built_in_harness_is_checked_or_refused` fails when a built-in harness is in neither list), in the container a run plans (`runtime_router::plan` with the host's model access, the CLI profile's env), `git ls-remote https://example.org/…` goes through the relay and is refused by the proxy (`403`), and an allowed host is reached | Layer: api (Docker) + manual (a real CLI's model call) | Gap: the model hosts allowed for a real CLI's own calls (steps 1, 3, 4) need a sign-in and stay manual.
- **Needs relay:** no
- **Status:** Shipped

### SB-18 — The Lock box: keys agents use but never see

- **What:** Settings › Lock box keeps keys (API key, token, password) by name. The value is typed once and goes straight into the OS keychain (`nandi.lockbox.<name>`); `state.db` keeps only the rules (migration 012): bound sites, allowed agents, lock level, unlock time, the header the proxy uses, last use. An agent asks for a key by name in `POST /fetch` (`"key": "<name>"`). The egress proxy checks `network.allow` first, then the Lock box releases the key only if: the agent is allowed; the URL is `https` on any port with no user info, to a site name a bound host covers (the name, or `*.example.com` for the name and every name under it, never `evilexample.com`; a pasted address is cut down to its host); the key has a header; and its lock allows it now. **Open** releases at once. **Ask each time** (the default) shows a card naming the key, the agent and the host, and waits up to 10 minutes. **Locked** releases during an unlock (Windows Hello, for its chosen time); otherwise it shows the OS prompt; on a computer without one it asks each time and the page says so. The proxy drops any header of the same name the agent set, adds the key, never follows a redirect, and replaces the value with `[key hidden]` in the reply. Every release and refusal goes into the decision record (`keyRelease`). Key cards stay on the computer: a phone can't approve them. **HTTP basic name (0.3.7):** a login with **Use for HTTP basic auth by agents** on needs no name: left empty it is the site's address (`wiki.corp.example`; the field shows it as its placeholder, with "Leave empty to use the site's address. Agents and registries pick it by this name."). A name is asked for only when the site is a `*.` site, its address is longer than 64 characters, or the name is taken ("There is already an entry named '…'. Type a different name for this one"). A login without the switch is still the one the browser uses for a site's HTTP sign-in popup, and a short password is fine there (the 8-character minimum is for agents' HTTP basic).
  **The box's own lock (0.3.4):** the box has its own password (12+ characters or 5+ words) and a 24-word recovery phrase, shown once at set-up, with 3 of its words asked back. Until the box is set up and unlocked, no key is added or released ("unlock the Lock box", recorded). Setting it up seals every existing key in place: each value in the keychain becomes `v1.<nonce>.<ciphertext>` (XChaCha20-Poly1305 under a 256-bit box key, wrapped by Argon2id of the password and of the phrase, migration 016). Unlocked for 15 minutes by default (Settings: 5 minutes to 4 hours); Lock now, the time running out and quitting lock it. Forgot the password: the phrase sets a new one. Lost both: Reset, after typing `RESET`, deletes every key and password.
  **Passwords (0.3.4):** Import a CSV from Chrome, Edge, Firefox, Bitwarden or 1Password. The preview lists site and username, never a password, marks the ones saved already, and lists skipped rows by line (no https site, no password, repeated). Saved ones are updated only when ticked. After the import Nandi offers to delete the file. The list shows each site, and its username only while unlocked.
  **The second step (0.3.4):** after the password, Windows Hello if this computer has it; else, with a paired phone, "Unlock the Lock box" in the phone's Inbox, approved with its PIN within 3 minutes (only the phone may answer it; the computer's Inbox never lists it); else the password alone, and Settings suggests pairing a phone. A declined, cancelled, timed-out or unreachable step keeps the box locked, with no fallback.
  **Browser sign-in (0.3.4):** `browser_fill_login {site}` in both browser pilots. Nandi fills the page's username and password fields only when the page is the saved site (a host or a `*.` pattern; https, any port), the box is unlocked, and the person allowed it: a desktop-only card, Allow once or Always allow <agent> to sign in to <site> (listed in Settings › Lock box with Remove). The model never sees the values. After a fill (0.3.5), that browser hides the password as `[LOCK_BOX_PASSWORD]` in every reply (snapshots, console, requests, errors) and in the snapshot and log files it saves in the agent's files, until it stops, URL-encoded and base64 forms too; the username shows. `browser_find` is refused in that browser until it stops, and a screenshot (page, full page or one element) is refused while the page shows the password as text, or when Nandi's check can't tell. **HTTP sign-in popup:** for a site behind HTTP basic auth (the browser's own sign-in dialog), the same tool answers it from the site's Lock box login, with or without the entry's "HTTP basic" switch: open the site (the agent is told "This site asks for an HTTP sign-in" when it answers 401), call `browser_fill_login`, and the page opens again signed in. Only that site's own https challenge is answered, never a proxy's, and only once (a wrong password gives "didn't accept the saved login", not a loop). The decision note reads "the browser answers the site's HTTP sign-in". The agent never sees the values.
  **Site patterns (retest):** one rule everywhere (`services/domain/site_pattern.rs`). Bind a key to `https://foo.google.com:8443/x`: the form keeps `foo.google.com`. Bind another to `*.google.com`: `https://google.com` and `https://a.b.google.com:8443` release it; `http://google.com`, `https://evilgoogle.com` and an IP do not. A `*.co.uk` site is refused. A login for `*.example.com` fills on `https://example.com` and `https://a.example.com:8443`, and the Always allow rows and HTTP basic take the same patterns. Agents' Internet access: `*.google.com` allows `google.com` and `a.b.google.com:8443`; `*` alone allows only default ports; `localhost:8080` allows only that port.
- **Where:** `services/lock_box/` (`mod.rs` release and service, `vault.rs` the box's own lock, `passwords.rs`, `approvals.rs` the card, `unlock.rs` Windows Hello, `store.rs`), `services/domain/lock_box.rs` (host matching, rules), `services/domain/lock_box_vault.rs` (the crypto), `services/domain/password_csv.rs`, `services/egress/http_proxy.rs` (`key`), `rpc/lock_box.rs`, `src/components/settings/sections/LockBoxSection.tsx`, `LockBoxVault.tsx`, `LockBoxPasswords.tsx`, `docs/developer/lock-box.md`.
- **Preconditions:** An agent with `api.github.com` in `network.allow`, a running agent container, a GitHub token. For the upgrade check: a key added in 0.3.3 or earlier.
- **Steps:** 0. Settings › Lock box › Set the password: type it twice, write the phrase down, give back the 3 words asked. 1. Settings › Lock box › Add a key: name `github`, the token, site `api.github.com`, the agent, Ask each time, `Authorization: Bearer`. 2. In the agent's chat: "Call `GET https://api.github.com/user` through `$NANDI_FETCH_PROXY` with the key `github`". 3. Approve the card. 4. Ask it again to send the key to `https://api.github.com.evil.com/` and to `https://httpbin.org/anything`. 5. Change the key to Locked and ask again. 6. Lock now, and ask again. 7. Import a Chrome passwords CSV, then delete the file when asked. 8. Forgot the password: set a new one with the phrase. 9. Lock now, then Unlock: on a computer with Windows Hello, answer its prompt; without it but with a paired phone, approve "Unlock the Lock box" on the phone; then once more and decline it. 10. Give a browser agent the site of an imported password; ask it to sign in there; on the card choose Allow once, then next time Always allow; remove the grant in Settings. 11. Delete the key.
- **Expected:** 0. Before set-up the page asks for the box's password and Add a key is off; a key from an older version is refused with "unlock the Lock box". After set-up the box is unlocked for 15 minutes, and Credential Manager's `nandi.lockbox.github` holds a `v1.` value, not the token. 1. The list shows the name, kind, site, agent and "Ask each time", never the value. 2. A card "… asks to use the key github at api.github.com". 3. The call returns the user; the card closes; Last use names the agent; the Decisions page has a `keyRelease` entry with the key, agent, run, host, lock and who approved. 4. Both refused before anything is sent ("works only at its own sites"); both refusals on the record. 5. With Windows Hello set up, its prompt names the agent, key and host; after it, calls go through until the unlock ends. Without it, a card again, and the page says Locked keys ask each time. 6. Refused at once ("the Lock box is locked"), no card; unlocking with the password lets the next call through. 7. The preview shows sites and usernames, never a password, and the skipped rows by line; after the import the list shows the sites, and usernames only while unlocked; the CSV file is gone. 8. The old password no longer unlocks; the new one does, and every key still works. 9. The second step comes after the right password only; approved, the box unlocks and Decisions says how ("with the box's password and Windows Hello" or "approved on <phone>"); declined, the box stays locked and the record says "not unlocked". The computer's Inbox never shows the phone's unlock item. 10. The page's username and password fields fill, the agent's chat shows only "Filled the username and password…"; on another site, or `www.` of it, nothing fills and the agent reads why; Always allow skips the card next time, Remove brings it back. The card can't be approved from the phone. 11. The keychain entry is gone; the next call is refused.
- **Edge / negative cases:** an agent not on the key's list is refused; a key with no site or no header is never released; `http://`, a port, an IP, user info, a trailing dot, a lookalike (`api-github.com`, Cyrillic `аpi.github.com`) are refused; declining a card, or it expiring, releases nothing and the same key and host aren't asked again in that run; cancelling the Windows Hello prompt refuses and it isn't raised again in that run; the same refusal repeated in a run is recorded once, with one "N more times" line when the run ends; `*.co.uk`, `*.github.io` and other public-suffix wildcards are refused when saving; changing a key's rules locks it again; a restart locks every key and the box; Ask each time with no run running is refused; a weak box password, a wrong word of the phrase, a wrong password or phrase are refused; a value copied to another keychain entry doesn't open; Reset does nothing until `RESET` is typed; a CSV without url and password columns is refused without its contents.
- **Automation:** Covered by: `domain/lock_box.rs` (host matching, lookalikes, IDN, ports, case, trailing dots), `lock_box/tests.rs` (every rule, each lock level, relock after the time, the record, the prompt), `http_proxy.rs` (`a_key_replaces_the_agent_s_own_header_and_is_hidden_in_the_reply`, `a_key_never_follows_a_redirect_to_another_host`, `a_refused_key_sends_nothing`, `a_released_key_s_value_never_reaches_a_record_or_a_log`), `secrets_suite.rs` (the value sealed in the keychain; it, the box's password and phrase never in the repo or its history), `domain/lock_box_vault.rs` (seal and open, wrong password and phrase, tampered value, swapped name or kind), `domain/password_csv.rs` (each export format, skipped rows), `lock_box/vault_tests.rs` (set-up seals keys in place, release refused while not set up or locked, unlock time, quitting, recovery, reset, CSV import), `lock_box/second_step_tests.rs` (Windows Hello, phone, neither; no fallback), `own_devices/tests.rs` (`the_phone_approves_unlocking_the_lock_box_with_its_pin`, a real relay), `lock_box/sign_in_tests.rs` (site rule, unlocked, the card, Always allow, no run, a phone's run), `pilots/fill_login.rs`, `pilots/masks.rs` (every escaped, URL-encoded and base64 form, collapsed spaces, short values, the saved files), `browser.rs` (`find_is_refused_after_a_fill_for_the_rest_of_the_browser_s_life`, `a_screenshot_is_refused_while_the_page_shows_a_filled_password`), `fill_login_check.rs` (ignored: the real browser fills a local https sign-in page through the egress proxy, a snapshot and a saved snapshot file show `[LOCK_BOX_PASSWORD]`, a screenshot is refused while "Show password" shows it and taken once hidden, and its server gets the login), `migrations_tests.rs` (012, 016), `LockBoxSection.test.tsx`, `LockBoxVault.test.tsx`, `LockBoxPasswords.test.tsx`, `SignInApproval.test.tsx`, `lock-box-model.test.ts` | Layer: unit + api + manual | Gap: the real Windows Hello prompt is manual (`cargo test real_system_unlock -- --ignored`); macOS and Linux have no OS unlock yet; the CSV file picker is desktop only; the live sign-in check runs on a local page with the fill driven directly, since a local page can't be a saved https site on 443.
- **Needs relay:** no
- **Status:** Shipped (API keys through the proxy; 0.3.4: the box's own lock with a second step, passwords from a CSV, browser sign-in)

### SB-19 — Settings › Trust: every standing yes in one place

- **What:** Settings › Trust lists everything the person said yes to for good, read from where each is kept: phones trusted to act without asking (`own_device_trust`, with the date), agents' sign-ins always allowed (`lock_box_sign_ins`, with the date), auto-approve rules, connector access (Saved or This computer), the Lock box keys' rules (who, where, lock level), trackers always allowed (`browser_tracker_grants`, with the date), pilot capabilities granted (`consent.*` in `local_settings`, with the date when granted since 0.3.4; removing goes through `revoke_pilot_capability` and is in the decisions log, kind `pilotGrant`), and agents using My Nandi browser's profile (removing goes through `set_agent_browser_profile` with none, kind `browserProfileGrant`). Each row but a key has Remove, which goes through the command that owns it; a key's row opens Settings › Lock box. The page grants nothing, and it is not a file. With nothing trusted it says "Nothing is trusted yet."
- **Where:** `services/standing_trust.rs` (`overview`), `own_devices/store.rs` (`all_trust`), `pilots/store.rs` (`all_granted`, `browser_profile_granted_at`), `rpc/standing_trust.rs` (`get_standing_trust`), `src/hooks/useStandingTrust.ts`, `src/components/settings/sections/TrustSection.tsx`.
- **Preconditions:** None. For a full list: a paired phone trusted with "Mark a to-do done", a sign-in always allowed, an auto-approve rule, a connector grant, a Lock box key.
- **Steps:** 1. Open Settings › Trust with nothing granted. 2. Grant one of each (from their own places), then open Trust again. 3. Remove each. 4. On a key's row, choose Open the Lock box.
- **Expected:** 1. "Nothing is trusted yet." 2. Each group lists its grant; phones and sign-ins say since when. 3. Each disappears, and is gone from its own page too (the phone asks again, the sign-in card comes back, the rule and the access are gone). 4. Settings › Lock box opens.
- **Edge / negative cases:** a revoked phone's trust isn't listed; a key's value never appears; removing fails calmly with a message.
- **Automation:** Covered by: `standing_trust.rs` (`every_standing_yes_shows_up_and_a_removed_one_goes`, with pilot and profile grants and their decisions), `pilots/store.rs` (`every_grant_is_listed_with_when_it_was_given_and_removal_forgets_it`), `TrustSection.test.tsx` (empty, the list, Remove through each command) | Layer: unit + api
- **Needs relay:** no
- **Status:** Shipped (0.3.4)

## Gaps and planned (not testable yet)

- Harness Test connection: falls back to the host when the image is missing, and its container isn't on `nandi-agents` (RT-10; checklist "Known gaps").
- Gemini CLI telemetry host `play.googleapis.com` is refused by the proxy (SB-15).
- Policy work still open (workflow steps, the gateway): see [policies.md](./policies.md) "Gaps and planned".
- Budgets per policy (tokens or money) (`task-x-enforced-policies.md`, "Later").
- Model picker per CLI runtime saved with `setHarnessDefault(id, model)`; UI always sends `null` (`docs/tasks-todo/task-x-models-and-runtimes.md` Wave A, unchecked item). Acceptance items (pick `gpt:` and see "Using GPT-5", Claude Code's model on its row, Build turns the card Ready) are unchecked.
- Prebuilt images pulled from GHCR (Build stays as fallback) (`task-x-models-and-runtimes.md` Wave C). No cancel for a running build.
- Custom ACP harness registration (`custom:<id>` needs a `harness_preferences` row; no command or UI writes one) (`services/harness/custom.rs`).
- Container harness turn completing on a Claude subscription token not verified; a host token with under 15 minutes left is refused.
- ChatGPT and Google OAuth logins not usable in the container (`docs/developer/harness-container.md`).
- `nandi:` model prefix (remote inference servers) and a Nandi-managed local model container are reservations only; `parse_model` rejects `nandi:` (`docs/developer/reserved-conventions.md`).
- Free trial: key is the same in every copy and recoverable from the binary; a Nandi-run proxy holding the key is future work (`docs/developer/sign-in.md`).
- Cost logging only for DeepSeek (`cost_usd` is `None` for Anthropic, OpenAI, Ollama, Claude Code) (`src-tauri/src/llm/*.rs`).
- `verify` does not consider Claude Code sign-in, the trial, or CLI runtimes/harness image (`src-tauri/src/verify.rs`).
- `scripts/e2e-smoke.ps1` only checks for a DeepSeek key (paths, schema and identifier were fixed on 2026-10-22).
- Model error messages from the core still say "Settings › Models" rather than "Settings › Models & runtimes" (`llm_trial` `TRIAL_USED_UP`, `llm_keys.rs` `NO_KEY`, `requests/blocker.rs`, `studio/validate.rs`).

### SB-20 — Running containers: idle stop, exit stop, startup sweep and the Settings list

- **What:** Settings › This computer › Running containers lists this home's Nandi containers ("Agent X's sandbox", "Agent X's browser", "Port 3000 for agent X", "Nandi's network relay") with how long each has run (and idle time for sandboxes), a Stop button per row (none for the network relay and the model gateway: they are information rows, and stopping them is refused) and Stop idle. An agent's sandbox stops after 30 minutes with no tool call, unless it has a run or approval pending, an open port or a browser window open; the headless browser's container stops after the same idle time; quitting Nandi stops them (bounded to 4 s); the next start removes leftovers older than 2 minutes.
- **Where:** `services/containers.rs`, `services/runtimes.rs` (`should_stop_runtime`, `stop_idle`), `services/pilots/browser.rs` (`should_stop_server`, `reap_idle`), `AppState::shutdown`, `rpc/containers.rs`, `components/machine/RunningContainers.tsx`.
- **Preconditions:** Docker, two agents that have used tools.
- **Steps:** 1. Open the list: one row per container. 2. Click Stop on a sandbox: the row goes, the agent shows stopped; a later chat starts it again. 3. Run an agent with a port: Stop idle leaves it. 4. Leave a sandbox untouched 30 minutes: it stops. 5. Quit Nandi and run `docker ps`: no `nandi-agent-*` or `nandi-browser-*`. 6. Kill Nandi, leave a container, start it: the container is removed; `nandi-egress` stays.
- **Expected:** As above; another Nandi home's containers and non-Nandi containers never appear and cannot be stopped.
- **Edge / negative cases:** Docker stopped: the list says it cannot list. A run live at startup: no sweep.
- **Automation:** `services/containers.rs` (classification and sweep selection), `runtimes.rs` and `browser.rs` (idle rules), `containers-model.test.ts`.
- **Needs relay:** no
- **Status:** Shipped
