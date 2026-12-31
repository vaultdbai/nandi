# Changelog

What changed in each Nandi release, grouped by what you notice. The release notes for each version are in [docs/release-notes/](docs/release-notes/).

## Unreleased

### New

- **Change settings by asking Nandi.** In your chat with Nandi, ask "make it dark", "use Claude by default" or "cap a run at 1 million tokens". Nandi reads the setting, links to its page, and shows a card with the old and new value: nothing changes until you press Approve. It can change Appearance (theme, palette, language), the default model and the token budget, never keys, the Lock box or access rules. It works only in your own chat on this computer, and a model your company's policy refuses is never offered.
- **Build and test an agent's image.** Settings › Image › **Build and test** downloads the image, adds Nandi's layer and runs a quick test in it with no network, before any run needs it. It says whether Nandi's tools can run there, and which tools are inside.
- **Nandi uses this computer's own pip, uv and npm settings.** If your laptop already works with the company registry (`~/.npmrc`, `pip.conf` or `pip.ini`, `uv.toml`, or the `PIP_INDEX_URL` and `NPM_CONFIG_REGISTRY` variables), agents and connectors use it with no setup in Nandi. Settings › Package registries shows what it found and where, and stays as an override. A token in those files is used only by Nandi's own proxy over https, logged, never put in a container.
- **The company CA works in containers.** When your npm `cafile`, pip `cert` or `SSL_CERT_FILE` names a CA file (or you set one in Settings › Package registries), Nandi's proxy trusts it for the registry, and agents, coding agents and connectors that use the registry get it read-only, so `pip`, `npm`, `curl` and `git` accept your registry's certificate. Only certificates are accepted: a file with a private key is refused. This needs the sandbox 7 images, which download on first use.
- **Move to Lock box.** Settings › Package registries › "Found on this computer" can move a registry's token from a file on this computer into a Lock box entry for that registry's site. The file is not changed, and the token is never shown.
- **Scoped npm registries.** An `@scope:registry` line in `~/.npmrc` now routes that scope's packages to its own registry, with its own login, through Nandi's proxy. Containers still see only `npm.nandi.internal`.

### Fixed

- **Triggers and workflows no longer write into your Nandi chat.** A trigger's runs (the morning digest, the mail check, the weekly retro) now have their own conversation, and each agent in a workflow run has its own. They no longer read your Nandi chat history, never turn your chat "Failed", and don't get chat-only tools. They are listed on the Nandi home by the trigger's or workflow's name, to read only. Earlier messages stay in your Nandi chat.
- **A half-set registry no longer breaks image builds.** With only a pip or only an npm registry set in Settings, the Claude Code install and the `base_image:` build use their own registry and the other step builds as before, instead of losing its way out.
- **uvx and yarn 2+ use the company registry too.** With a pip or npm registry set, `uvx` and `uv` connectors and yarn 2+ installs go to it, not to `pypi.org` or `registry.yarnpkg.com`.

### Changed

- **An agent that allows `pypi.org` or `registry.npmjs.org` uses the company registry.** With a pip or npm registry set, it no longer has to name `pip.nandi.internal` or `npm.nandi.internal` too. While a registry is set, Nandi refuses the public pip and npm hosts, so nothing goes around it.

## 0.3.6 (2026-12-05)

### New

- **Build Nandi without the relay.** Clone `nandi` and build it on its own: the relay is an optional team layer, and the README says what you need.
- **Problems show on Home, with the fix.** A failed image download, a Docker network, a container, the egress proxy or a trigger shows under "Needs attention" with what went wrong and how to fix it, plus Try again and Dismiss. With no model set, ask "something is broken" and Nandi answers from its own help.
- **Profiles.** Settings › Profiles keeps several Nandi homes, each with its own agents, keys, containers and network. Open one in its own window; the last one you used opens next time. Two windows can't open the same profile.
- **Chats grouped by state.** Nandi's chats sit under Live, Waiting (for your approval or an answer) and Done.
- **Child chats.** A chat can hand parts of the work to parallel child chats (up to five at once, three levels deep). Open one to watch it work. The parent waits for them, even across a restart, then combines their answers.
- **Nandi supervises your agents.** Nandi knows your agents and when to hand work to them, and checks what comes back.
- **Agent tiles.** Agents shows your agents as tiles or as a list.

- **Add any MCP server.** In Library › Installed, **Add MCP server** takes a server's address or the command that starts it (`npx`, `uvx`, `docker run`). Nandi pins an exact version, starts it once in its container and lists its tools. You confirm which only read; every other tool asks on every call. No agent has it until its first call asks you. Keys go to your keychain, never a file.
- **Bring your servers from Claude Code.** **Find in Claude Code** lists the MCP servers in your Claude Code and Claude Desktop settings. Nothing runs until you review each one, and its keys move to your keychain. A server that needs a program or folder on this computer says **Needs this computer** and never runs.
- **Sign in to MCP servers.** Servers that sign in through the browser (OAuth) show **Sign in**. The sign-in stays in your keychain, renews itself and never reaches a container. Each server shows Ready, Needs sign-in or Failing with the fix, its tools and the agents that use it.
- **Ask Nandi why a trigger didn't run.** Nandi can now see each trigger's schedule, when it runs next and its last five firings (ran, failed, skipped or caught up, with the reason), so it can answer "when does it run?" and "why didn't it run?".
- Nandi's help finds its answers when you ask in Spanish.
- **Choose the image an agent runs in.** When you create an agent, and in its Settings › Image, pick Nandi's image, an image already on this computer, or your own image by name. Nandi downloads your image with your Docker sign-in and adds its layer on top, so agents can use the tools your team already has. You never write a Dockerfile.
- **Open an agent's ports.** An agent that runs a dev server can open its ports on this computer. Type them under Ports to open, and Settings shows where to go ("Container 3000 → http://127.0.0.1:53124"). Nandi opens them on 127.0.0.1 only and picks a free port when yours is taken.
- **Show results as a web page.** Ask an agent to show its results as a page. It writes the page and gives you a link on this computer, or opens it in its browser. Pages are read-only and can't reach the internet. Settings › Image has **Open its pages**.
- **Run a run again from a step.** On a finished run's Timeline, **Run again from here** starts a new run from that step, with a changed instruction or another model if you like. Tools the first run already used are not run again: their recorded results are reused. From the step on it runs live, and anything that writes or sends asks for your approval as usual. The two runs link to each other.
- **Hand work on for good.** On a to-do, **Always hand work like this…** sends that kind of work from mail, the calendar or the mail check to the agent you choose, without asking each time. Everything else stays a to-do for you. A to-do you hand to another agent now opens as a child chat of the to-do. Settings › Trust lists these rules and removes them.
- **Give an agent a pilot from its Settings.** An agent's **Settings › Pilots** lists the pilots on this computer, like the browser. Switch one on and the agent can use it; switch it off and it can't. A pilot that isn't installed has **Install**. In a chat, an agent that needs a pilot it doesn't have asks you on a card ("Let Writer use the Browser pilot?"). Nothing changes unless you approve. It never asks in runs that started on their own.

- **Token limits.** A run that has used 5 million tokens, or a run and its child chats that used 10 million together, now waits for you before its next model call: allow more tokens, or stop it. The card shows the cost when the model's price is known, sits in the chat and the Inbox, and survives closing Nandi. Change the limits in Settings › Models › Token limits, or per agent with `max_run_tokens` and `max_tree_tokens` in its agent.md.
- **Steer and stop child chats.** Type into a working child chat to tell it something: it reads your message at its next step, marked as yours. Stop one child from its card or its chat, or all of them from the parent chat. The parent goes on with "stopped by the person" for each. Both are kept in the runs' events.
- **Nandi supervises its child chats.** Nandi can see how each child chat of the current chat stands, redirect one or stop one, and list every live run when you ask what your agents are doing. A child's approval now also shows in the parent chat: one card, answered from either chat. Nandi is told, and never approves for you.

### Changed

- Nandi now speaks Latin American Spanish, next to English, French, Arabic and Japanese.
- On a fresh install Nandi starts in your computer's language (English when it is not one of ours). You can still pick another in Settings › Appearance.
- The floating bison window now follows the app's language instead of staying in English.
- Nandi answers in the language you write to it.
- Window buttons, loading labels and the preferences message are translated, and two untranslated Arabic and Japanese labels are fixed.

### Fixed

- **Trust:** the daily mail check and other triggers no longer start work on their own. What they start waits for your yes on Home, and handing work to an agent from them always asks first, unless one of your automations covers it. The approval says which email or event it came from.
- A shared folder that can't be mounted (missing, or a network drive Docker can't mount) now shows on Home with the reason and the fix, instead of silently vanishing from the agent.
- On Windows, Nandi's Claude Code sign-in works again when Claude Code was installed with npm. Nandi now starts the program the `claude.cmd` shim points at, since Node refuses to start a `.cmd` file directly.

- Opening a delegation to one of your own agents, or one that failed before anyone took it, no longer shows "Couldn't load this task" with an ID in red. It opens as a thread. A task that really isn't on this computer says so calmly.
- **The browser no longer says "site not allowed" with no way in.** A site you add in an agent's Internet access now covers its `www.` twin, so a redirect from `example.com` to `www.example.com` opens. A site card you missed asks again on the next page instead of refusing. A site allowed for reading only now asks before the browser opens it. When a page fails because it needed another site, the card to allow it comes right away.
- **Two Nandi homes on one computer no longer share the Bedrock gateway.** A second home runs its own gateway container on its own port, with its own AWS sign-in, and never stops the first one's.
- **Email and schedules.** A daily trigger such as the 16:00 mail check, missed while Nandi was closed, now runs when you open it the next morning (it used to be dropped after 12 hours, and a trigger that had never fired was never caught up). The email check no longer stacks a new run while the last one still waits, and a mailbox Nandi isn't allowed to read now says so instead of silently never being checked. A bug in one email or calendar check no longer stops the checks that follow. A firing whose run went on after compaction, or succeeded on a retry, now shows how it ended.
- **A run whose sandbox container didn't start now shows Failed, not Done.** The agent's text answer stays in the chat, and the run says it ran without its tools and why, so Retry is there once the cause is fixed.
- **Profiles keep to themselves.** A profile other than Default keeps its own UI settings (its own webview storage; Default keeps yours). A second launch on a profile that is already open shows only a message that speaks of profiles, no empty window, and doesn't count as the profile's last use. Two homes no longer share the gateway's `nandi-harness` network.
- "Always hand work like this" lists only agents that accept tasks, picks none for you, and says how to turn on Accepts tasks when none does.
- New agent and Settings › Image keep Create and Save off until a local image is picked or your own image is confirmed with Use this image.
- Delegations and child chats show agents by name and a text request as text, not instance IDs and JSON. A trigger's firing follows its run to the end live. History rows and the Work tray no longer run off the right edge or scroll sideways.

## 0.3.5 (2026-11-29)

### Fixed

- A page snapshot after a Lock box sign-in could show the password to the agent. Nandi now hides it in every reply from that browser, and in the page snapshots and logs the browser saves in the agent's files, until the browser stops. Browser tools no longer save text replies to a file the agent names. After a sign-in, that browser also refuses `browser_find`, whose matches could give the password away piece by piece: the agent reads a snapshot instead. While a page shows that password as text (a "show password" button), the browser refuses screenshots.
- **The mail check runs every day**, weekends too, at 16:00. If you changed the Mail check trigger yourself, set its schedule in Triggers.

## 0.3.4 (2026-11-28)

### New

- **The Lock box has its own password, and holds your site passwords.** Set a password in Settings › Lock box; unlocking also asks Windows Hello, or your paired phone's PIN, when you have one. **Import a CSV** from Chrome, Edge, Firefox, Bitwarden or 1Password; Nandi shows sites and usernames, never a password, and offers to delete the file after. The box locks after 15 minutes, or the time you pick.
- **Agents sign in without seeing your password.** An agent with the browser asks Nandi to fill a sign-in page; Nandi types the username and password itself, only on the saved site over `https`, after a card: Allow once, or Always allow.
- **Settings › Trust.** Everything you said yes to for good, in one place: phones, sign-ins, auto-approve rules, connector access, Lock box keys, trackers, pilot capabilities and My Nandi browser. Each has Remove.
- **Trusted actions from your phone.** For marking a to-do done, and a new note in My notes or adding to the end of one, the card offers **Always allow from <phone>**. A trusted phone never replaces a note, and does at most 20 such actions a day without asking.
- **Trackers blocked without asking.** The browser refuses ad and tracking sites on Peter Lowe's list (used with permission; Domain Intelligence credited for malicious C2 domains) with no card, and the run says "N trackers blocked" with **Allow once** or **Always**. The agent's own sites always win. The list updates from the registry, only when it is signed. **Report as tracker** and **Not a tracker?** open a ready-made GitHub issue naming only the site.

### Changed

- **Lock box keys need the box unlocked.** After updating, set the Lock box password and unlock it: until then agents get no key, and a call says "unlock the Lock box".

## 0.3.3 (2026-11-27)

### New

- **To-dos show where they came from.** A to-do Nandi adds from an email or event keeps who it's from, the subject, when, which mailbox, the lines that ask and why it matters. The card reads "From an email · Lena · Deposit"; **Details** is folded in the Inbox and open on the to-do's page. Older to-dos stay as they were, without Details.
- **Done and Hand to Nandi on your phone.** Each to-do on a paired phone has both buttons, and both ask for your PIN. Hand to Nandi starts its own phone chat, so your phone's controls apply. A to-do an agent is already on shows "an agent is on it". Needs this version of Nandi; an older one asks you to update.

## 0.3.2 (2026-11-27)

### New

- **Ask Nandi from your phone.** A paired phone has an Ask Nandi box below its Inbox. What you type reaches Nandi on your computer as your own message, sealed end to end, and the answer comes back the same way ("working…" while Nandi works). Anything it then does still asks for your approval, and risky steps still wait for your computer. Your PIN is asked once, then again after 10 minutes without an ask; approvals still ask it every time. Needs phone app version 8. Phone chats show on the computer with your other chats, marked "From your phone".
- **Phone Controls.** Settings › Your devices sets, for each phone, what it may ask: Do, with your yes (the default; every action waits for your approval, whatever the agent's own rules), Answer only (no actions) or Off. A phone never makes agents or automations, gives new access, changes settings or unlocks a Lock box key that asks first.
- **Stop means stop.** Stop, or typing just "stop", ends the run and everything it started: the agents it brought in and the messages waiting behind it. If its browser is open, Nandi asks whether to close it, and closes it after 2 minutes without an answer.
- **@people and @groups.** On your company's relay, `@` in the Nandi box lists your colleagues and groups too; `@Sam …` sends Sam a request, and the chat shows a card as it's sent, seen and answered, with the answer.
- **Examples that teach.** The examples above the Nandi box change each time, in your language, putting what you haven't tried first; one that needs a mailbox, your team's network or your phone offers to connect it.
- **The left menu:** Library, Network and Settings sit at the bottom; the Inbox and My notes are right under Nandi, above New chat.

### Fixed

- **Publishing a release builds it once.** Publishing a draft created its tag, and the tag started a second build into a new draft. A tag now builds only when no release has it.

## 0.3.1 (2026-11-25)

### New

- **One place to talk.** Nandi, the sitting bison, replaces both Nandi and Ask, and the app opens on it: the box at the bottom with examples above it, Live (what needs you first, then what's working) and Recent (your last 10 chats; pin one to keep it). Each new chat is its own conversation; your earlier chat with Nandi is kept as "Earlier chats with Nandi".
- **Watch and steer live work.** Any live run, however it started, opens as a chat: its steps, plan and approvals, Stop in one tap, and a reply box, also while it works ("Nandi will read this next").
- **Nandi builds agents and automations** from a chat, with a card showing what it will create and what it may touch: Create, Edit or No.
- **@mention** another agent to talk to it directly.
- **Helpers in your chat:** when Nandi hands work to another agent, its steps and approvals show in your chat.
- **Smarter browsing:** pop-ups closed, cookie banners answered "Reject all", ads skipped and never clicked, a video checked to really play, a CAPTCHA always handed to you.
- **Next run** on workflows and triggers.

### Changed

- **The menu:** Nandi, Inbox, Automations, Agents, History; Inbox items and live runs open their chat, and History keeps every past chat, searchable.
- **The sitting bison is Nandi's icon.** The app icon, the window icon for every colour theme and the installers show the resting bison instead of the bison's face.

### Fixed

- **Music and videos keep playing** after Nandi finishes: the window stays open and the sites you allowed keep working until you close it.
- **Screenshots only where something changed for good**, not on every step.
- **Allowing `www.youtube.com` allows `youtube.com`** and, if you choose, `*.youtube.com`, never `*.www.youtube.com`.
- **Agents' browsers open Google again.** A visible browser's navigation to Google hung for 60 seconds and failed, even with the site allowed: Chrome's own background connections waited for a proxy sign-in nobody answered, and the page waited behind them. A browser on this computer now has its own way into Nandi's proxy with no sign-in to answer. A page that still hangs comes back within 20 seconds and says whether Nandi blocked anything.
- **One card for everything a page needs.** When a page on an allowed site also needs other sites (Google's images on `gstatic.com`, a consent page), the agent names them and asks for them all in one "Allow this site?" card. One yes covers the lot: once for the run, or always. Allow once lasts the whole run, even while another run of the agent starts or ends.
- **Your own window is yours.** Open my Nandi browser no longer asks about every site and no longer drops sites you allowed when a request closes. Your browsing still goes through Nandi's proxy and every connection is recorded, but only Nandi's policies can block a site. It never adds sites to the Nandi agent's allowed list.

## 0.3.0 (2026-11-24)

Speaks relay protocol 8 and still works with relays at protocol 7.

### New

- **Every Gmail and Outlook account.** Connect as many as you have. Each account keeps its own sign-in and read position. Settings › Email lists them all, with **Add another account**. Your first account stays this Nandi's identity. Existing connections move over on first start: nobody signs in again and no mail is read twice.
- **Files and calendar with each account.** Connecting an account asks once for mail plus your Drive or OneDrive and your calendar, as you tick them. Each account's row can add or drop them later. Read-only, always.
- **One morning brief across all your inboxes,** grouped by mailbox. Every email Nandi reads says which mailbox it came from.
- **Agents know which mailbox.** An agent's access can cover every mailbox or only the ones you choose. A yes to an agent covers the mailboxes you had then; one you connect later asks again.
- **Approve from your phone.** Pair your phone in Settings › Your devices with a QR code and a PIN. It sees your approvals and to-dos and can approve or decline, typing the PIN each time. Messages go sealed end to end through the relay, which can't read them. Anything that acts outside an agent's sandbox, payments, sending, new access and the browser typing stay on the computer.
- **The Lock box.** Keep API keys and passwords that agents can use but never see. Each key works only at the sites you bind it to, for the agents you allow, and is Open, Ask each time (the default) or Locked (Windows Hello). The egress proxy adds a key to requests to its sites; it never enters a container, a prompt or a log. Every use is on record.
- **My Nandi browser.** One browser profile per browser (Chrome, Edge) that you sign in to once with **Open my Nandi browser**. Agents you allow use your sign-ins there; saved passwords come through the browser's own sync and stay in the system keychain. Nandi never copies your everyday browser's passwords or cookies.
- **My Nandi browser goes through Nandi.** Your own window uses Nandi's proxy and allowed sites and asks before a new site; agents get it with extensions off.
- **It gets better every week.** Once a week Nandi reads what you corrected and suggests up to three changes to its instructions, notes or workflows, each with its reasons. Yes applies it as one commit, Undo reverts it, and Nandi checks afterwards whether it helped. It never gives itself more access.
- **`agent.md`.** An agent is a folder with an `agent.md` (it was `skill.md`). Your agents and installed packs upgrade on first start, in one commit. Other agents see only an agent's name and description; its instructions load when it runs.
- **What do you already use?** Setup shows what your Claude, ChatGPT, Gemini, Copilot or company AWS/Azure plan can do in Nandi, honestly, with the next step.
- **Try free tokens** in Settings › Models sends one short message through the free tokens, even when your own model answers everything else.
- **A different model answered.** An agent's page and its chat say when a call used another model because the chosen one has no key.

### Changed

- Starter packs now need Nandi 0.3.0 (they ship `agent.md`). Nandi 0.2 asks you to update.

## 0.2.3 (2026-11-22)

### New

- **Free tokens to start.** A computer with no model of its own gets 100,000 free tokens on DeepSeek Flash, so Nandi works on day one without a key. Your own key or sign-in always comes first, and the free tokens switch off once your own model works. Connect Outlook or Gmail and all your computers share one allowance. The key stays on VaultDB.ai's server, never in the app.

## 0.2.2 (2026-11-22)

### New

- **VaultDB.ai's public relay.** No company relay? Join VaultDB.ai's public relay in setup or in Network › Connection, with the Outlook or Gmail you connected. No sign-in and no join code. Free for up to 10 groups, 50 people per group and 500 messages a day. Requests stay sealed end to end; the relay sees who asked whom, never what was said.
- **Setup starts on the public relay.** The network step has **Join the public relay** chosen. Nothing joins until you click it; **Continue** goes on without a network.

## 0.2.1 (2026-11-20)

The first release after 0.1.0. The `v0.2.0` tag was never released: its installer build stopped on a mismatched updater package, fixed here.

### New

- **Nandi, the default agent.** The Chief of Staff is now called Nandi. It has its own page, apart from your own agents, with Reset to defaults. Its morning digest and mail check ship as its own triggers.
- **Nandi's instructions stay current.** A new build updates Nandi's shipped files you never edited. A file you edited is kept, and Nandi's page offers the update with a diff: Take update or Keep mine.
- **Email first.** Setup asks for Outlook or Gmail. Nandi keeps My notes from your mail, reads older mail slowly in the background, and acts on what arrives through one screened queue, with a thread for every task, planned before you approve it.
- **Your email is your identity.** The connected email names this Nandi to your relay. There are no separate sign-in screens.
- **Inbox chats.** Every Inbox item opens a chat with Nandi. The Inbox is one calm line per item.
- **Decisions.** A Decisions page under Home keeps one record of what you decided, with filters and a Past decisions link in the Inbox.
- **Runs plan and keep evidence.** Every run plans first, finishes its plan and keeps the evidence. A run's Summary tab has an ask box.
- **Playbooks.** Say "remember how I do this" and an agent writes a skill file it loads only when needed. Nandi proposes playbooks and workflows from repeated work.
- **Work with teammates through your relay.** Requests and results are sealed end to end with per-device keys. The relay picks who gets a request, stores and forwards work, fails over, reassigns and hands over by calendar. The relay reads metadata only.
- **Groups.** Make groups with signed policies and access levels. The relay enforces each group's request rules: allowed capabilities, hours, daily limits and first-time approval. People can be filtered by group.
- **Sharing.** Choose which agents and capabilities your teammates see, and set your availability.
- **Connectors.** Install connector packages, grant access while an agent works, and use calendars and files. Studio can scaffold and publish a connector.
- **Browser.** A built-in Browser agent, "allow this site?" prompts, auto-approve rules, and handing the browser over to you.
- **Sandbox images are pulled.** Nandi downloads its signed images with size and progress instead of building them. Claude Code is fetched on first use.
- **Help without a model.** When no model answers, a built-in help guide covers the basics: installing Docker, connecting a model, joining a relay.
- **Get your computer ready.** A checklist checks Docker and the rest of what Nandi needs.
- **Install Docker for me.** When Docker or WSL is missing, one Go ahead updates WSL and installs Docker (winget on Windows, Homebrew or the official download on macOS). Windows or macOS asks for admin rights for each installer; Nandi itself never runs as admin. Nandi can also start Docker whenever it opens, if you say so once.
- **To-dos and reminders.** Nandi turns what you're asked to do, what you promised and what to remember into to-dos, from each email check, chats and events. They sit in the Inbox and the work tray in three groups (Do now, Check and close, Reminders), with due dates, overdue in red, and a bell for reminders. Mark one Done, or hand it to Nandi or any of your agents.
- **GitHub security check.** When you connect GitHub, Nandi checks your account and the organizations you own for two-factor sign-in, a public Backup repository, secret scanning and unprotected default branches, and turns each finding into a to-do with the fix. It reads settings only, never code or secrets.
- **Nandi tries its own failed work again.** A failed digest or mail check retries and cleans up after itself, and a missed schedule catches up. Email has a Read again.
- **Windows installers.** A per-user `setup.exe` that needs no admin rights, and an `.msi` for IT deployment.
- **Live screens.** Screens follow file changes in your gold copy, say who made them and refresh from disk.
- **Work tray.** A work tray on every page, and a slimmer Home.
- **Older relays keep working.** Nandi talks to a relay one protocol version older. A feature that relay can't do yet says "Your relay needs an update for this".

### Changed

- **Codex needs an OpenAI API key.** Codex runs in the container through Nandi's proxy, with Nandi's OpenAI key, or `CODEX_API_KEY` or `OPENAI_API_KEY`. A ChatGPT login and Azure OpenAI can't be used there.
- **Gemini CLI is refused in the container** until it has a proxy route. Each of its sign-ins would put a credential in the container.
- **Every harness session runs in the container**, with the same memory and CPU limits as native runs.
- **Relay groups replace git-registry teams.**
- **Capability definitions are local files only.**

### Fixed

- A run a crashed orchestrator left behind is failed, and startup closes crashed runs like a failed turn.
- An approval answered before its step reports back now resumes the run.
- A schedule skips a fire while its last run is still going.
- The Gmail cursor never moves past mail Nandi didn't read, and old mail and events are never read twice.
- A cut-off DeepSeek answer is an error, not a short answer.
- Relay work is acknowledged only once it is stored. A provider keeps its result until the relay has it, and a submission the relay didn't answer is sent again.
- Nandi stops retrying a relay that refused its token or keys.
- Large secrets are split to fit Windows Credential Manager, and a failed sign-in says why.
- A `uvx` connector starts in its container.
- The companion stays on the monitor you drop it on.
- Every screen shows the calm "connect to your relay" notice when there is no relay.
- An approval card for Claude Code or Codex shows the command it asks to run. It showed only "Run a command:".
- A renewed Claude sign-in on this computer clears "Can't sign in" at the next check, and an agent's page checks again when it opens.
- An agent's status follows its live turn, so "Running" ends when the answer does.
- A relay that refuses this Nandi's token says calmly to get a join code and join again.

### Security

- **The default registry fails closed.** An unsigned entry, a bad signature, a branch ref or a tag moved after signing is refused. Updates come from the registry's signed entry, never from the publisher's tags.
- **The first-party key ships in the app.** VaultDB.ai's releases are checked against it. Other publishers' keys are pinned on first install, and a changed key is refused.
- The default registry wins its IDs, and a pack's workflows can't drive agents outside it.
- **Consent covers more.** First-use consent now covers connectors, shared folders and their access, and taking tasks from others. An update that adds or widens any of them, or widens a host's methods, asks again. Approving grants only what the dialog showed.
- **The relay instance token lives in the OS keyring**, not in `state.db`.
- **Relays start closed.** A relay refuses registration without a valid token; `--open` is for development only and says so loudly when it starts.
- **Signing keys in the OS keychain.** `nandi keygen` and `nandi sign` take `--key keyring:<NAME>`, and `nandi keygen --import` moves a key file in, so publisher keys never have to sit on disk.
- **The same lockdown for every coding agent.** One test holds Claude Code and Codex to the same container checks on every change: no host credentials inside, and sites off the allow list refused.
- **Dependency fixes.** Every open Dependabot alert is fixed except `glib`, which moves with Tauri and is not reachable from Nandi.
- **Credentials stay on the host.** Bedrock calls are signed on the host, Claude Code keys stay on the host through an Anthropic passthrough, and the LiteLLM master key stays behind the proxy.
- The egress proxy refuses internal addresses after resolving a name.
- Audit logs are hash-chained and synced to disk, and Settings › Logs shows when one is degraded. Run events and approval decisions survive a `state.db` reset.
- A denied tool is refused before anyone is asked to approve it. A harness tool call is allowed by its ACP kind only.

### Upgrading from 0.1.0

- The upgrade is automatic. `state.db` upgrades in place, and Nandi keeps a copy first as `state.db.bak-v2`.
- Your Chief of Staff becomes Nandi with your edits kept, in one commit in your gold copy: "Upgrade from Nandi 0.1.0".
- If you joined a relay, the instance token moves from `state.db` to the OS keyring. You don't join again.
- Audit logs 0.1.0 wrote are kept as older entries (`<name>.pre-chain.log`), and a new chain starts.
- 0.2.0 speaks relay protocol 7. Update your relay to 0.2.0 too.
