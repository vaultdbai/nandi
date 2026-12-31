# Pilots

Pilots are host-side MCP servers that let an agent control the OS: apps, files, the browser, system settings. The code is in `src-tauri/src/services/pilots/`, and the UI is the pilot cards and drawer in the Library (`components/library/`, kind Tools), `PilotConsentDialog`, `PilotConsentPrompt`, and the Pilots section of `PermissionsPanel`.

## Who can use a pilot

An agent gets a pilot's tools only when all of these hold (`tools::access`):

1. Its agent.md `pilots:` block lists the pilot.
2. The pilot is installed, and was started by this app session. A browser pilot needs no Start: the agent's first use turns it on (see below).
3. The user granted the agent **every** capability the pilot exposes.
4. Its last health check passed. Checks run every 30s with a 2s timeout. A browser has no shared server to check: a failed start is a warning for that step.

Nothing installs on its own. Grants are per agent and per pilot. To list a pilot for an agent, see [Adding a pilot to an agent](#adding-a-pilot-to-an-agent).

**Installed some other way counts.** The `installed` flag is set when Nandi runs the install. Before saying "not installed", `detect.rs` looks for the pilot where its install would put it: `npm ls -g --json` for `@playwright/mcp` at the pinned version (`browser`), `docker image inspect` for the pinned image (`browser-headless`). Each catalog entry's probe is `catalog::probe`. A find is recorded as installed, logged ("Found pilot ... already installed") and announced. Looking is read-only, and a miss is remembered for 60s so a run's steps don't each run npm. `pilot_status`, `start_pilot` and every run step look.

| ✅ Do                                            | ❌ Don't                                       |
| ------------------------------------------------ | ---------------------------------------------- |
| Check `pilots::installed` (flag, then the probe) | Trust only the `installed` row                 |
| Install only on the user's click or approval     | Install when the probe misses                  |
| Offer declared pilot tools directly every step   | Leave them to `tool_search` (deferred loading) |

**Pilot tools are never deferred.** `tool_search::is_core` keeps every `pilot_*` tool in the step's list. Playwright MCP alone has 20-odd tools: deferred, the agent saw only its file tools and didn't know to search for the browser.

**A browser that isn't installed offers one tool**, `pilot_<id>__setup` (`tools::SETUP_TOOL`), next to the `agent://warning`. The agent calls it when the task needs the browser. The person sees one approval card ("Set up the Browser pilot", button **Install**; `approval.summary.pilotSetup`). Approving runs the install (`tools::setup`), and the browser's tools come on the next step. Declining fails the call, and the tool's description tells the agent not to ask again. The agent never has to tell the person to go to Library › Tools.

## Adding a pilot to an agent

Only the person changes an agent's `pilots:`. Two ways, both in `pilots/agent_pilots.rs` (`add`, `remove`): the agent repository saves agent.md and `store.commit` projects it (the gold copy), and every capability of the pilot is granted (or, removing, revoked) with it, so one decision is the whole permission. Agents from a pack (`origin.is_vendored()`) list their own pilots and can't be changed.

| Way                             | How                                                                                                                                                     |
| ------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Settings › Pilots               | `AgentPilots.tsx`: `agent_pilot_choices(agent_id)` (each catalog pilot, installed, listed), `set_agent_pilot(agent_id, pilot_id, listed)`               |
| The agent asks: `request_pilot` | `pilots/request.rs`. The approval card "Let <agent> use the <pilot> pilot? <reason>" (`approval.summary.requestPilot`); approving runs `request::apply` |

`request_pilot {pilot, reason}`:

```text
offered (llm_step, after deferral) when all hold:
  the person's own chat (db::is_chat), not a phone chat, not Studio,
  not a run a trigger or a check started (requests::tool::unattended)
  an agent made here, and an installed pilot (the persisted flag, no probe) it doesn't list
call ─▶ call_gate::proposal_refusal ─▶ request::check: not requestable now ─▶ the model reads why, no card
     ─▶ executor: request::gate ─▶ always an approval; `agent` and `pilotName` set by Nandi
approve ─▶ tool_calls ─▶ request::apply ─▶ agent_pilots::add ─▶ tools from the next step
reject  ─▶ nothing changes; the model reads the refusal
```

- The model asks and never grants: nothing writes agent.md before the approval. Never from a phone (`own_devices::controls::never_from_a_phone`).
- Nandi works the same way: its agent.md lists the browser, so it asks only for another installed pilot.

| ✅ Do                                                 | ❌ Don't                                             |
| ----------------------------------------------------- | ---------------------------------------------------- |
| Change `pilots:` through `agent_pilots::add`/`remove` | Write `pilots` into SQLite, or grant without listing |
| Let the approval be the only path from the model      | Let a tool call add a pilot without a card           |

## The host is the only MCP client

The orchestrator talks to each pilot from the host and gives the model its tools as `pilot_<pilot_id>__<tool>`. Containers are never given a pilot's URL. A direct connection would skip consent, the approval flow, and the audit log.

Every pilot tool needs approval unless the pilot marks it `readOnlyHint`. Every call is written to `~/.nandi/local/logs/pilots.log`, with secret-looking arguments redacted. The Audit Log view's Pilots tab shows it.

## Consent

Grants are machine-local state in SQLite `local_settings`: `consent.<agent_id>.<pilot_id>.<capability> = true`. They aren't part of the agent's definition.

| Action      | Command / route                                                               |
| ----------- | ----------------------------------------------------------------------------- |
| Read grants | `agent_pilot_permissions(agent_id)` / `POST /api/rpc/agent_pilot_permissions` |
| Grant       | `grant_pilot_capability(...)` / `POST /api/rpc/grant_pilot_capability`        |
| Revoke      | `revoke_pilot_capability(...)` / `POST /api/rpc/revoke_pilot_capability`      |

Grant and revoke take a `{"capability": "..."}` body over HTTP. A revoke takes effect on the agent's next step. `tools::call` re-checks access on every call.

Consent is asked for in three places:

- **On first use.** A run that leaves out a declared, running pilot only because consent is missing emits `pilot://consent_needed { agentId, pilotId, capabilities }` on its first step, next to the `agent://warning`. A browser pilot is different: the run gets one tool instead, `pilot_<id>__ask_consent` (no approval card), and only a call to it emits `pilot://consent_needed`. So Nandi, which lists the browser, asks only in a run that needs the browser, never in a chat that doesn't. The browser's own tools still come only after the grant. `PilotConsentPrompt`, mounted once in `App.tsx`, opens the consent dialog. If the user dismisses it, it stays quiet for that agent and pilot until the app restarts. Without that, an agent on a trigger would ask on every run.
- **From the Pilots view**, for any agent.
- **From the agent's Permissions tab.** Each capability has a switch, which grants or revokes it.

The run that triggered the prompt goes ahead without the pilot. The agent's next run gets its tools.

## The browser pilots

`pilots/browser.rs`. Two catalog entries, both Microsoft's Playwright MCP (`@playwright/mcp@0.0.83`), unmodified:

- **`browser-headless`**: Microsoft's image `mcr.microsoft.com/playwright/mcp:v0.0.83` (Install pulls it), run with `docker run -i` on the internal `nandi-agents` network. Its only way out is the egress relay.
- **`browser`**: a window on this computer, so the user can watch. `npx -y @playwright/mcp@0.0.83` drives the system Chrome (else Edge). Install runs `npm install -g` so the first start doesn't wait for a download.
  - It's the one exception to "agents run only in the container" (owner, 2026-10-30). The agent's own code still runs in its container. Only the browser it drives runs on the host, and it goes through the same egress proxy, allowed-sites check and per-call approvals as `browser-headless`. When watching isn't needed, prefer `browser-headless`.

**One browser per agent**, started on the agent's first use and kept running (`POOL`, keyed by agent and pilot). The first step of an agent with the pilot granted turns it on (`pilots::turn_on_browser`: checks the prerequisites, Docker and the image or npx and Chrome or Edge), so Start in the Library is optional. Stop shuts every agent's browser; the next agent that uses it opens one again. The status of a browser comes from its rows for this session, not the registry (it has no process of its own there). Changed settings (the agent's options or secrets) restart that agent's browser. Both talk to Nandi over stdio (`connectors::LineTransport`), not a port.

**Only the agent's sites load.** Everything is Playwright MCP's own config file, written per start and deleted once the server has read it:

| Setting                                                                          | Why                                                                                                                                                                                                                                                        |
| -------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `launchOptions.proxy`: the egress proxy, signed in as `<pilot>:<agent>` (below)  | The proxy knows the browser as `<pilot>:<agent>` (`browser::identity`) and applies that agent's `network.allow`, narrowed by its policies, to every request the page makes. Each is in `egress.log` under that name. The token is never on a command line. |
| `bypass: <-loopback>` and `--proxy-bypass-list=<-loopback>`                      | Chromium skips the proxy for localhost unless told not to.                                                                                                                                                                                                 |
| `--disable-background-networking`, `--disable-quic`, `--dns-over-https-mode=off` | The browser's own traffic (updates, sync, QUIC over UDP, DNS over HTTPS) can't go around the proxy.                                                                                                                                                        |
| `--force-webrtc-ip-handling-policy=disable_non_proxied_udp`                      | WebRTC could otherwise reach the network around the proxy.                                                                                                                                                                                                 |
| `userDataDir`: `~/.nandi/local/browser/<agent>/<pilot>/profile`                  | Sign-ins persist per agent. Never the user's own browser profile. With the person's grant, the visible browser uses My Nandi browser's shared profile instead (below).                                                                                     |
| `outputDir` and the working folder: the agent's work folder                      | Screenshots are files (`browser/screenshot-….png`) the run's Files tab lists.                                                                                                                                                                              |
| `secrets`                                                                        | The agent types a secret's name; Playwright MCP types the value and replaces it with `<secret>NAME</secret>` in every reply. Values come from the keychain.                                                                                                |
| `imageResponses: omit`, `codegen: none`                                          | The model reads the accessibility tree, not images, and no generated code.                                                                                                                                                                                 |
| `timeouts.navigation`: 20 s (`NAVIGATION_TIMEOUT_MS`)                            | Playwright's default is 60 s. A page that hangs comes back sooner, and the reply says whether Nandi blocked anything (`needed_note`).                                                                                                                      |

**How a browser signs in to the proxy** (`browser::ProxySignIn`):

| Browser                                                                 | Sign-in                                                                                                                                                                                                            |
| ----------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| On this computer: an agent's visible browser, My Nandi browser's window | Its own door (`egress::door`): a loopback port that takes CONNECT only and adds the identity's token to each. No username or password in Playwright's config. The door closes with the browser (`Instance::_door`) |
| In a container (`browser-headless`)                                     | User `nandi`, password the proxy token, through the relay                                                                                                                                                          |

Why the door: Chrome makes connections of its own (the default search engine's preconnect to `www.google.com`, `accounts.google.com`, `www.gstatic.com`). The proxy answers each with a 407, and Playwright answers 407s only for the pages it drives. Those stay open, and a page on the same host waits behind them until Playwright gives up: `browser_navigate` to Google failed after 60 s with the page still on `about:blank`, while `example.com` opened. With no 407, nothing waits. Any local process could use a door while it's open: it gets that identity's sites and is recorded as it, which is no more than it could reach directly.

✅ A browser on this computer gets `ProxySignIn::Door`. ❌ Never give one the token as its proxy password.

Before a navigation, Nandi checks the URL against the same rules and refuses with "<host> isn't one of this agent's allowed sites" (`allowed_url`), so the agent can say why.

**A site outside the rules asks the person first** (`pilots/sites.rs`, through `services::access`, family `site`). `browser_navigate` and `browser_tabs` (`new`) to such a host pause the run with an ordinary access request, the same approval as a connector without a grant (see `docs/developer/connector-hub.md` › A call without a grant):

```text
navigate(url) ─▶ CallGate (access check) ─▶ decide ─▶ site_decision
  host allowed (network.allow)                       ─▶ runs
  not askable (an IP, *.local, *.internal, a port, not http(s)) ─▶ refused by allowed_url, as before
  a port on this computer (localhost:3000, 127.0.0.1:3000) ─▶ asked, as `127.0.0.1:3000` (`localPort`); never for no port, Nandi's own ports or Docker's (`allowed_url` says why)
  a policy's network ceiling leaves it out (`policies::admits_hosts`)  ─▶ refused, as before
  allowed once earlier in this run                    ─▶ runs (sites::allow_for_run again)
  refused or expired earlier in this run              ─▶ refused, not asked again
  else ─▶ `connector_access` approval, args.site = {host, display, pilot, reason, canSave}
answer_access_request(choice, subdomains)
  allowOnce  ─▶ sites::allow_for_run(agent, run): the browser's check and the egress proxy
                (`browser:<agent>` identity) add the host until the run ends (`EventBus::turn_done` ─▶ sites::end_run)
  allowSaved ─▶ Agent::allow_sites ─▶ agents repository save + commit (agent.md `network.allow`); only for the user's own agents (`canSave`)
  deny       ─▶ the call fails: "<site> isn't allowed: the person didn't let this agent open it…"
```

- `host` is what the browser sends (punycode); `display` is the decoded name the card shows next to it.
- **A port on this computer** (`sites::local_port_site`): `localhost`, `127.0.0.1`, `[::1]` and `host.docker.internal` with an explicit port ask as one card, "this computer, port 3000" (`SiteAccess.localPort`; `host` is `127.0.0.1:3000`). Only Allow once and Always allow (`canSave`): no wildcard, no entry without a port, and a card never holds a site and a port together (`access::one_card`). Always writes `127.0.0.1:3000` through the same `Agent::allow_sites`. Nandi's own ports and Docker's are never asked about; the proxy refuses them whatever agent.md says (`egress.md`). The same card comes from an agent's `/fetch`, tunnel and `read_page` refusals (`note_web_refused`).
- A grant covers the host only. With `subdomains: true` it covers `*.` the registrable domain (`SiteAccess.wildcard`, set by `sites::wildcard_root`: never a public suffix or an internal name; none is offered then). The card has one button per answer (`siteAnswers`): the host or `*.domain`, once or always. No tick box.
- Navigation tools get an optional `reason` argument (`with_reason`); Nandi strips it before Playwright sees the call and shows it on the card.
- Playwright's own `allowedOrigins` isn't used: its docs say it isn't a security boundary, and it has no `*.domain` patterns, so it would disagree with the network rules.

**Hosts a page needs go in one card** (`pilots/sites.rs`). A page on an allowed site loads from other hosts (Google's `www.gstatic.com`, a CDN) or redirects to one (a consent page):

```text
the proxy refuses browser:<agent> a tunnel ─▶ egress::RefusedSite (sites::SiteRefusals)
  ─▶ sites::note_refused(identity, host): askable hosts only, each once, for 2 minutes
browser::call returns ─▶ of the hosts refused while it ran (refused_since), those the page asked for
  (its browser_network_requests list; Chrome's own connections never count), not put on a card
  in the last 10 minutes (was_asked; skipped when the page didn't open), not allowed yet and
  admitted by policies (needed_hosts)
  ─▶ sites::need(identity, hosts), and the reply: "### Sites this page needs … Open the page again …"
the page didn't open (an error) and hosts are needed ─▶ the same call is gated again
  (tool_calls::page_needs_sites): the card comes now, as `<call>#access:<host>`, and the call
  runs again once the person answers. Never a dead end
the agent's next browser_navigate / browser_tabs new ─▶ site_decision
  ─▶ the page's own host (if not allowed) + sites::take_needed(identity), each:
       allowed once earlier in the run ─▶ allowed again; refused earlier ─▶ left out (the page's own: refused)
       a card that expired unanswered ─▶ asked again (only Don't allow is a no)
       "open" is decided as the browser decides: https needs a tunnel rule (a GET-only rule
       doesn't open it), http a GET
       past a policy's ceiling ─▶ left out
  ─▶ one card: site.host = the first, site.also = the rest (the card says one answer allows all N: `siteAnswers` offers only Allow all once / Always allow all, never a wildcard over several sites); reason "The page on <host> needs them to load"
one yes ─▶ SiteAccess::grant_hosts (every host, with *.domain if subdomains): once for the run, or all into agent.md
```

**An agent's own web calls ask in the run too** (`access::web_decision`, `orchestrator/tool_calls.rs::ask_web_sites`). The proxy hook (`SiteRefusals`) also hears refusals of `/fetch` and tunnels for a plain agent identity, and `read_page` notes a page outside its sites: `sites::note_web_refused(agent, host, port)` → `need(web:<agent>, host)` (askable hosts on 80/443 only, each once). At the end of the agent's next non-browser call (`ask_web_sites`), if hosts are noted, the same Site card is raised (`pilot: "web"`), as `<call>#access`, through `ask_access_card`, after the usual checks (askable, policy ceiling, not a tracker, not refused earlier in the run):

```text
read_page (host-side, changes nothing) ─▶ card first, the call runs again after Allow once / Always
                                          (`run_connectors` reads `with_run_sites`); Don't allow ─▶ the refusal as before
any other tool (container: /fetch, curl, pip) ─▶ its result is delivered with a note naming the hosts,
                                          then the card; the run waits for it and the agent retries. Never held mid-call, never run again
```

A navigation that times out with nothing refused says "Nandi blocked nothing on this page" instead, so the agent doesn't blame the network rules.

**Allow once lasts the run.** `sites::allow_for_run` keeps each run's hosts apart (agent, then run, then hosts). Another run of the same agent allowing sites, or ending, never takes them back; `sites::end_run` drops only that run's. The proxy and `allowed_url` see every running run's hosts for the agent: it has one browser.

**Approvals are decided per call** (`browser::action`, `needs_approval`). Playwright asks for each element's human-readable description so a client can decide on permission; that, the tool and its arguments give the kind:

| Kind     | Examples                                                                                | Asks unless agent.md allows |
| -------- | --------------------------------------------------------------------------------------- | --------------------------- |
| Read     | snapshot, screenshot, find, wait                                                        | never asks                  |
| Navigate | open an allowed page, back, tabs, close                                                 | never asks                  |
| Interact | click, type, select, hover, drag                                                        | `interact`                  |
| Submit   | a submit/send/save/delete/sign-in button, Enter, typing with submit, accepting a dialog | `submit`                    |
| Secret   | typing a secret's name, or into a password field                                        | `secrets`                   |
| Upload   | uploading files, a download or export button                                            | `upload`                    |
| Pay      | a pay/buy/checkout/place-order button                                                   | `pay`                       |

The arbitrary-code tools (`browser_evaluate`, `browser_run_code_unsafe`) are never offered.

**Hand-over** (`pilots/handover.rs`). The visible `browser` also offers `browser_hand_over {site, summary, draft}`, Nandi's own tool, for "prepare, a person finishes" (posting on social sites, sending a form the agent may not submit):

| Step      | What happens                                                                                                                                                                                                  |
| --------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Asking    | Always an approval (`Action::HandOver`; agent.md can't allow it), kept 24 h (`handover::TTL_MS`). The call gate brings the window forward (`browser::bring_to_front`: the current tab, `browser_tabs select`) |
| Answering | `answer_hand_over(approval_id, {outcome, finalText})` / `POST /api/rpc/answer_hand_over`: Done and Changed approve, Skip rejects. `HandOverCard` in every approval surface                                    |
| Result    | `tools::call` answers it with `handover::result`: what the person did, and the final text for Changed. A plain Approve counts as Done                                                                         |

✅ Fill the composer, then `browser_hand_over`. ❌ Click Post, press Enter or Ctrl+Enter to send.

**Sign-in** (`pilots/fill_login.rs`). Both browsers offer `browser_fill_login {site}`, Nandi's own tool: Nandi types a password saved in the Lock box into the page, after the Lock box's checks and the person's yes (Allow once, or Always allow <agent> to sign in to <site>). `Action::SignIn`: no approval before the call (its card is the Lock box's, asked while the call runs), the run plan counts it as typing a secret, and a policy refusing `secrets` on the site refuses it. The model never sees the values; the result says only that it filled, or why not. See [lock-box.md](./lock-box.md#browser-sign-in). The same tool answers a site's HTTP basic popup (`fill_login::plan` picks form or popup from the page Nandi last opened: a 401 in the request list, or a blank page, means the popup).

✅ Open the sign-in page, `browser_fill_login {"site": "github.com"}`, then click Sign in. ❌ Type a saved password with `browser_type`.

**Refused controls** (`pilots/refusal.rs`, policy `browser.refuse`, see `domain/browser_rule.rs`). Before a click, key, typing, form, dialog, drag or upload, when a policy refuses controls for the agent, Nandi asks the page: `browser_snapshot {target, depth: 1}` gives the URL and the control's own `role "name"`; with no target, the tab list gives the URL. A rule refuses by site, then by the control's name (clicks and drags only; fields are never controls) or by kind (the classifier above; Enter and Ctrl+Enter are submits). The agent's description can add to a refusal, never exempt one: only the page's name matches `except`. The last URL each browser showed (`PAGES`) decides before a call runs whether it's refused, so a refused call isn't put to the person for approval first; if the page changed in between and the call needs approval, it's refused with "the page changed". Refusals are recorded in the decisions file (`.nandi/decisions/<yyyy-mm>.md`, kind `policy`), decided by the policy, as `browser controls`.

Packs can ship such policies for their own agents (`policies/<id>.md`; the installer refuses any other target). They load from the vendored pack as `<pack>/<id>` and aren't editable. Nandi Social's `social-posting` policy is the example.

**agent.md:** a `pilots:` item can be a mapping:

```yaml
pilots:
  - id: browser-headless
    allow: [interact, submit] # auto mode: these run without asking
    values: { email: dev@acme.test } # plain values; the agent reads them
    secrets: { SITE_PASSWORD: nandi.pilot.shopper.site-password } # keychain entries
```

The values and secret names go into the system prompt ("What your browser may type", `PilotToolset::prompt_notes`) and the descriptions of the typing tools and `browser_navigate`. On the tools alone the model treated them as documentation and asked the user for values it had. The secret's value is saved from the agent's Permissions tab (`set_pilot_secret`, write-only); the agent never sees it. Unknown keys, an unknown `allow` word or a secret name that isn't `CAPITALS_AND_DIGITS` are errors in agent.md. Saving the agent from its Settings tab keeps a pilot's mapping. `allow`, `values` or `secrets` at the top level of agent.md (outside a pilot entry) are an error too, so they can't be silently ignored; the agent shows as a load problem.

### My Nandi browser (shared profiles)

`pilots/profiles.rs`. One shared profile per installed browser type, at `~/.nandi/local/browser/profiles/<chrome|edge>/profile` (`profiles::profile_dir`, the only place the path is made). The last folder is `profile`, so `profile_backup_exclude`'s `*/*/profile/*` leaves it out of backups too. On macOS and Linux the folder is created `0700`.

| Piece                 | How                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| --------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| The person's window   | `open_nandi_browser` → `my_browser::open` → `browser::open_person_window`: the visible browser pilot's own launch (Playwright MCP, window mode, `browser::config`) with no model driving it. Proxy identity `my-browser-<chrome\|edge>:nandi` (`my_browser::identity`) with a fresh token behind its own door (no prompt), `<-loopback>` and WebRTC through the proxy. It's the person's own browsing: every connection is in `egress.log` under that identity, and it reaches anything Nandi's policies don't keep out (`my_browser::capabilities` is `policies::network_ceiling`: `*` with no ceiling). Nandi's own allowed sites neither limit it nor grow from it. `User::Person` keeps the person's extensions and drops the automation bar (`--disable-extensions` and `--enable-automation` in `ignoreDefaultArgs`). Neither it nor an agent's visible browser uses Playwright's plain store (`profiles::PLAIN_STORE_ARGS`): passwords and cookies stay in the system keychain. `my_browser::watch` ends it when its server stops or Chromium lets go of the profile lock |
| A site in it          | Never asked about. A host a Nandi policy's network ceiling leaves out is refused (403, recorded); addresses, local names and the metadata address are refused as for any browser (`egress::address`). Nothing writes the person's browsing into Nandi's agent.md, and no window state lives in a run                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| The grant             | `set_agent_browser_profile` → `store::set_browser_profile`: `consent.<agent>.browser.profile` = `chrome` or `edge` in `local_settings` (machine-local, like pilot consent). Recorded in the decisions file (kind `browserProfileGrant`). `agent_pilot_permissions` returns it as `sharedProfile` on the `browser` pilot                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| Using it              | `browser::ensure` reads the grant; `profiles::for_pilot` gives it to `browser` only, never `browser-headless` (no container ever mounts it). Only `userDataDir` and the channel change: the proxy identity `browser:<agent>`, allowed sites and approvals are the agent's own. Every agent launch passes `--disable-extensions` (`User::Agent`, on top of Playwright's default), so nothing the person installed reads an agent's pages                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| One browser at a time | `profiles::claim_for_agent` before every call but `browser_close`; `decide` is pure. In use answers the call as an error result, calmly, and nobody waits (a window may stay open for hours). `release_agent` when the agent's pages close (`set_pages_open`, `close_pages` at run end) or its browser stops. `locked_on_disk` (Chromium's `lockfile` / `SingletonLock`) catches a browser this app didn't start                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| Sign out everywhere   | `sign_out_nandi_browser`: `my_browser::close` ends the person's window, then `browser::sign_out_shared`: `begin_wipe` (refused while an agent holds it; keeps agents and a new window out), stops idle agent browsers on it, deletes the folder, `end_wipe`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |

✅ Saved passwords reach the profile through the browser's own sign-in and sync. ❌ Never read, copy or import the everyday browser's profile, cookies or password store. `profiles::tests::no_code_reads_the_everyday_browser_profile` fails if any `.rs` file names the everyday profiles or their password store.

✅ Every launch on a shared profile is Playwright's, through `browser::config` and the proxy. ❌ Never start Chrome or Edge directly. `browser::tests::every_launch_goes_through_the_proxy` checks each launch's proxy, sign-in and flags, and `profiles::tests::nothing_here_starts_a_browser_without_the_proxy` fails if `profiles.rs` spawns a process.

### Sites and accounts

The agent's Permissions tab shows, under each browser pilot (`AgentPilotPermission.browser`), the agent's sites and accounts:

| What                 | How                                                                                                                                                                                                                                                                                                                |
| -------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Each secret's status | `secrets: [{name, isSet}]`, read from the keychain. Never the value.                                                                                                                                                                                                                                               |
| Set, replace, remove | `set_pilot_secret` (empty removes). Write-only.                                                                                                                                                                                                                                                                    |
| Add a secret         | `add_pilot_secret`: `Agent::add_pilot_secret` writes `secrets: {NAME: nandi.pilot.<agent>.<name>}` (`capability::pilot_secret_ref`, `_` becomes `-`) through the agent repository and commits, then the value goes into the keychain. Agents made on this computer only (Nandi too); a pack's agent names its own. |
| Sign out everywhere  | `clear_browser_profile`: `browser::sign_out` stops that agent's browser (token revoked, pages forgotten) and deletes `~/.nandi/local/browser/<agent>/<pilot>/profile`, nothing else. `hasProfile` says whether there is one.                                                                                       |

Values never reach the model, a log, an event or the frontend: the prompt lists names only (`tools::fill_note`), Playwright MCP hides typed values in its replies and Nandi masks them again (`browser::mask_secrets`, the values held in memory with the running browser). `pilots::tests::a_site_secret_s_value_stays_in_the_keychain` checks the file, the Permissions view, events, the prompt note and every log line.

Profiles live under `~/.nandi/local`, never the repo, and the S3 backup leaves them out (`browser::profile_backup_exclude`, next to the screenshots' exclude).

Non-secret details of a site go in the agent's notes, `my-notes/private/sites/<site>.md` (Nandi's `sign-in-and-accounts` playbook). The filesystem connector refuses a write into `my-notes` that holds a Luhn-valid 13 to 19 digit run or a `password:` style line (`domain::note_guard`); a capitalised secret name (`Password: ACME_PASSWORD`) is fine.
