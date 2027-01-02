# Nandi User Guide

This guide is for people who are comfortable with a terminal and git but new to AI agents. It is opinionated: where there are several ways to do something, it tells you the one we'd pick. For the one-page version, see the [Quickstart](./quickstart.md).

To connect Nandi to browsers, files, network drives, databases and MCP servers, see [Connect Nandi to Your Things](./connect.md).

**Contents**

1. [What Nandi is](#1-what-nandi-is)
2. [Installation](#2-installation)
3. [First launch](#3-first-launch)
4. [Your first agent](#4-your-first-agent)
5. [Managing your team of agents](#5-managing-your-team-of-agents)
6. [Workflows](#6-workflows)
7. [Triggers](#7-triggers)
8. [Library](#8-library)
9. [Collaboration](#9-collaboration)
10. [Relay and remote delegation](#10-relay-and-remote-delegation)
11. [Local models](#11-local-models)
12. [Troubleshooting](#12-troubleshooting)
13. [Security model](#13-security-model)
14. [For IT and security](#14-for-it-and-security)
15. [Glossary](#15-glossary)

Jump straight to a part:

- Setting up: [Install Docker](#requires-docker), [Deploy to many machines](#for-it-deploy-to-many-machines), [Sign in with your company](#sign-in-with-your-company), [Company registries](#company-registries-optional), [Where settings live](#where-settings-live), [Token limits](#token-limits), [Profiles](#profiles)
- Daily use: [Finding your way](#finding-your-way), [Keyboard shortcuts](#keyboard-shortcuts), [Nandi, the built-in agent](#nandi-the-built-in-agent), [Site access cards](#site-access-cards), [Your Nandi from your phone](#your-nandi-from-your-phone)
- Security: [The Lock box](#the-lock-box-keys-agents-use-but-never-see), [Lock box entry kinds](#lock-box-entry-kinds), [What leaves the machine](#what-leaves-the-machine), [Check what an agent reached](#check-what-an-agent-reached), [Admin policy files](#admin-policy-files), [Proxy and company certificates](#proxy-and-company-certificates), [Uninstall](#uninstall)
- Trouble: [Common failures](#common-failures), [Where things live](#where-things-live), [How to reset](#how-to-reset)

---

## 1. What Nandi is

Nandi is a desktop app for running a small team of AI agents on your own computer. You are the manager. Each agent is a model (Claude, GPT, DeepSeek, or Ollama: your default model in Preferences → Advanced, or whichever provider you have added a key for) with a job description, a set of tools, and its own sandboxed Docker container to work in. You give agents tasks, approve the risky things they want to do, and review what they did afterwards.

Everything that defines your agents is a plain file in a git repository you own. An agent is a folder with an `agent.md` file: YAML frontmatter for its settings, followed by its instructions in Markdown. Workflows and triggers are YAML files next to them. Nandi keeps that repository at `~/.nandi/repo` and syncs it with GitHub, so your agents are versioned, reviewable, and portable between machines. Run history, approvals, and logs stay local in `~/.nandi/local`.

Nandi is local-first. The app, your agents' containers, and their files run on your machine. What leaves it: the model calls your agents make (through a proxy that holds your API keys; with the free tokens they pass through VaultDB.ai's trial server on the way to DeepSeek, which keeps none of the text), the network requests you explicitly allow, git syncs with your own repository, and, if you join one, a relay: your company's own, or VaultDB.ai's public relay. A relay sees who asked whom and when, never what was said.

---

## 2. Installation

You need the Nandi app and Docker. For the model, use your Claude sign-in, a key, or the free tokens.

### Requires Docker

Agents run their tools inside a container made from Nandi's sandbox images. Install Docker first:

- **Windows and macOS:** [Docker Desktop](https://docs.docker.com/get-docker/). Start it and leave it running.
- **Linux:** Docker Engine from your distribution or docker.com. Add yourself to the `docker` group so Nandi can reach the daemon without `sudo`.

Without Docker, Nandi still opens and works as a chat assistant: agents can talk, not act (no files, shell, web, connectors, coding agents or headless browser).

**Get your computer ready.** Nandi checks this for you, read-only, during setup (the **Computer** step, which you can skip) and any time in **Settings › This computer**. Each row says **Ready**, **Missing**, **Not running**, **Needs an update**, **Blocked** or **Couldn't tell**, with what Nandi saw:

| Row              | Windows                                                           | macOS                                                            | Linux                                                                                     |
| ---------------- | ----------------------------------------------------------------- | ---------------------------------------------------------------- | ----------------------------------------------------------------------------------------- |
| Docker installed | Docker Desktop                                                    | Docker Desktop, the build for your chip (Apple silicon or Intel) | Docker Engine or Docker Desktop (Podman and rootless Docker are noted, not supported yet) |
| Docker running   | yes                                                               | yes                                                              | yes (and whether your account may use the Docker socket)                                  |
| WSL 2            | installed and 2.1.5 or later                                      | —                                                                | —                                                                                         |
| Virtualization   | turned on in the firmware                                         | Apple silicon, or Intel VT-x                                     | —                                                                                         |
| Disk space       | about 15 GB free where Docker keeps images                        | same                                                             | same                                                                                      |
| Nandi's images   | downloaded, or `ghcr.io` reachable (network, proxy, certificates) | same                                                             | same                                                                                      |

Each row that isn't ready says in one sentence why it matters, then numbered steps for your computer, with commands you can copy and links to Docker's and Microsoft's official pages. **Start Docker** opens Docker Desktop (no admin rights). On Linux, Nandi shows the commands for your distribution (Debian/Ubuntu, Fedora/RHEL, Arch) to run in a terminal; it never runs `sudo` itself. For "Docker Desktop is unable to start", the steps go in order: quit Docker Desktop, `wsl --update`, `wsl --shutdown`, start it again, check virtualization, and as a last resort Docker's own reset. The page checks again every few seconds while it's open; **Check again** re-runs everything now. Until Docker is ready, Inbox shows a calm "Agents can talk, but need Docker to act. Set up", and an agent page shows "Agents need Docker to act. Set up" instead of a warning.

**Let Nandi do it (Windows and macOS).** When Docker or WSL is missing or out of date, a card at the top asks once: "Get your computer ready? Nandi will update WSL and install Docker." It lists the steps for your computer, in order:

| Step           | Windows                                                         | macOS                                                                                                                       |
| -------------- | --------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------- |
| WSL            | `wsl --update` (or `wsl --install`, then restart when you like) | —                                                                                                                           |
| Install Docker | `winget install Docker.DockerDesktop`                           | Homebrew (`brew install --cask docker-desktop`) when you have it, else Docker's `.dmg` for your chip, opened from Downloads |
| Start Docker   | opens Docker Desktop                                            | opens Docker Desktop                                                                                                        |

One **Go ahead** runs them. Windows asks for admin rights for each installer (macOS may ask for your password); Nandi itself never runs as admin and never sees the password. After each step Nandi checks again. If a step fails, Nandi stops there and shows what it saw, with **Do it yourself** (the official page) and **Try again**. Without `winget`, Nandi sends you to Docker's download page instead. **Not now** keeps the checklist. The go-ahead is kept in your decisions record.

The card also says: "Docker Desktop is free for personal use and small companies. Companies with more than 250 employees or $10M in revenue need a Docker subscription, so check with your IT. Rancher Desktop is a free alternative." Nandi never bundles Docker Desktop: it downloads it from Docker.

**Start Docker when Nandi opens.** The first time Nandi finds Docker stopped, it asks "Start Docker automatically when Nandi opens?" Your answer is remembered on this computer (not synced with your repo, since Docker is installed per computer); change it under **Settings › This computer**. With yes, Nandi starts Docker in the background as it opens. Nothing waits for it.

You don't need to build anything. Nandi downloads the two images it needs from GitHub's container registry, the version that matches your Nandi:

| Image                             | What it is for                                           |
| --------------------------------- | -------------------------------------------------------- |
| `ghcr.io/vaultdbai/nandi-runtime` | The tool sandbox of Nandi's own agents (commands, files) |
| `ghcr.io/vaultdbai/nandi-harness` | Agents that run in Codex, Gemini CLI or Claude Code      |

The first agent that needs one starts the download by itself and waits for it. A small notice shows the size and how far it is, whichever page you're on. You can also get them ahead of time in **Settings › Models & runtimes** (**Download now**). If a download fails (offline, or `ghcr.io` blocked), the notice and the page say why and offer **Try again**.

**Claude Code is fetched on first use.** Nandi doesn't ship Claude Code inside its image. The first time an agent runs in Claude Code, Nandi gets it from npm on this computer (one time, about 237 MB) and keeps it in a Docker volume for later runs. A notice says "Getting Claude Code (one time, about 237 MB)…". You can also click **Get it now** under **Settings › Models & runtimes › Coding agents**. You accept Anthropic's terms when you sign in to Claude Code, as you do anyway. When a Nandi update needs a newer Claude Code, it's fetched again the same way. Codex and Gemini CLI are in the image, so they need no extra step.

If you want, **Settings › Models & runtimes › Advanced** can also build the images on this computer instead of downloading them. Nothing needs that.

Without the tool sandbox, agents still answer, but in text only: Nandi shows a "Tool execution unavailable" banner and the agent can't run commands or touch files.

### The app

Download the installer from [GitHub Releases](https://github.com/vaultdbai/nandi/releases/latest) or [vaultdb.ai](https://vaultdb.ai):

| Platform | Installer         | Notes                                                                                                                 |
| -------- | ----------------- | --------------------------------------------------------------------------------------------------------------------- |
| Windows  | `-setup.exe`      | Windows 10 or 11. Installs for you only: no admin rights needed. WebView2 ships with Windows and installs if missing. |
| macOS    | `.dmg`            | Drag Nandi to Applications.                                                                                           |
| Linux    | `.AppImage` (x64) | It needs `chmod +x`. WebKitGTK is a dependency.                                                                       |

Installed builds update themselves: when a new version is ready, an **Update** button appears in the title bar.

#### For IT: deploy to many machines

`VaultDB-Nandi-windows-x64.msi` installs Nandi for every user of a machine (per-machine, under Program Files), so it needs admin rights. Push it with Intune, Group Policy or SCCM, or install it silently:

```powershell
msiexec /i VaultDB-Nandi-windows-x64.msi /qn
```

Updating a per-machine install needs admin rights too. Update it with your own tooling when a new version is out. Users without admin rights still see **Update** in the title bar; clicking it asks Windows for permission, and if they can't give it nothing changes and Nandi keeps working (**Retry update** stays until IT updates it). Individuals should use the `-setup.exe`, which updates itself without admin rights.

Nandi never bundles Docker Desktop: it downloads it from Docker when a user says **Go ahead**. Docker Desktop is free for personal use and small companies. Companies with more than 250 employees or $10M in revenue need a Docker subscription, so check your licensing before you deploy. Rancher Desktop is a free alternative.

**From source** (any platform), you need Node.js 20+, pnpm, Rust, and the [Tauri prerequisites](https://tauri.app/start/prerequisites/):

```bash
pnpm install
pnpm run tauri:dev
```

### A model API key

Agents use DeepSeek unless their `agent.md` says otherwise. Open **Settings › Models** and paste a DeepSeek, Anthropic, or OpenAI key. Keys go into your OS keychain; Nandi never shows them again and never passes them to agent containers.

---

## 3. First launch

![screenshot: Welcome to Nandi](placeholder)

The first launch is eight short steps: **Email → Name → Model → Computer → Registries → Network → Agents → Ready**. Each step saves as you leave it, so if you quit midway Nandi opens where you stopped (**Skip the rest of setup** jumps straight in). Every step after Email has **Back**. To go through it again later, use **Settings › Account › Run setup again**: your saved choices are filled in, nothing is removed, and **Cancel and go back** leaves at any step.

### 1. Name

Type your name. Nandi derives your **handle** from it (`Ada Lovelace` → `@ada-lovelace`); others use it to find you. **Customize** lets you pick a different one: lowercase letters, numbers and hyphens.

### 2. Connect a model

<!-- studio-guide: runtimes-and-sign-in -->

Agents think with a model from a provider you choose. Keys go into your OS keychain, never into a file.

- **Found a key for Anthropic on this computer**: another Nandi on this computer already saved one. **Use Anthropic** takes it in one click.
- **Anthropic, OpenAI, DeepSeek**: pick one, paste a key, and click **Test**. Nandi checks the key with the provider (no tokens are spent) and keeps it only if it works. If you're offline, **Save without testing** keeps it anyway.
- **Ollama**: if it's running on this computer, pick one of its models. No key needed.
- **Amazon Bedrock** works through the Claude Code runtime; set it up later under **Settings › Models & runtimes** and **Settings › Cloud credentials**.
- **What do you already use?** An optional help under the cards. Pick the plan you pay for and it says what Nandi can do with it, in a few steps. A Claude plan signs in Claude Code, which Nandi's Claude Code agents use. A ChatGPT, Gemini or Copilot subscription can't be used by other apps: ChatGPT needs a separate OpenAI API key for Codex, and Nandi has no Gemini keys yet. A company AWS or Azure account works through Bedrock or Azure AI Foundry. With nothing yet, use the free tokens or Ollama.

**Free tokens:** Nandi gives each computer 100,000 free tokens on DeepSeek Flash, so you can start without a key. They switch off once you set up your own model. While some are left, you can turn them back on in **Settings › Models › Free tokens**. They are a last resort: your own key or sign-in is always used first, even with them on. Once you connect Outlook or Gmail (**Settings › Email**), the trial links to that email by itself ("Linked to …") and all your computers share one 100,000. There's no sign-in. The trial needs the internet; it may pause for the day when everyone together has used the day's share. To see it work, even with your own model set up, click **Try free tokens** on the card: it sends one short hello through the free tokens and shows the answer and what's left. It changes no setting.

**Help without a model:** with no model at all (offline, no key, free tokens used up), Nandi still helps with the basics. Ask it how to install Docker, connect a model, join a relay, or what agents, groups and the Inbox are, and it answers from its built-in help, with buttons to the right screen. **How?** next to "No model connected" and "Agents need Docker to act" opens the same help.

**Skip for now** asks once more, because without a model agents can't run. You can add one any time in **Settings › Models**.

#### Sign in with your company

For a company, use the company's own sign-in first. An API key is the last choice.

| Your company uses                 | What to do                                                                                                                                                                                                                       |
| --------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Claude Team or Enterprise**     | Install Claude Code and run `claude` once in a terminal to sign in with your company account. Nandi then uses that sign-in for Claude models, with no key. **Settings › Models & runtimes** shows which sign-in is in use        |
| **AWS SSO and Amazon Bedrock**    | Set up your AWS profile with SSO. In **Settings › Cloud credentials**, pick the profile (or sign in with SSO). In **Settings › Models & runtimes**, Bedrock models appear under **Coding agents**. Agents never see the AWS keys |
| **Azure AI Foundry or a gateway** | Your team puts the setup in the agents repo once (`.nandi/llm.yaml`). The company pays as usual                                                                                                                                  |

Where to look afterwards:

- **Settings › Models & runtimes**: which sign-in and model are in use, and the default model.
- **Settings › Cloud credentials**: the AWS profile or SSO sign-in, and the access key agents' AWS calls use. Only the account's last 4 digits show.

A sign-in that Nandi only finds on the computer doesn't count as working until a call succeeds, so a stale login never leaves you with nothing.

### 3. Connect your email (optional)

Pick the mailboxes Nandi should read, **Outlook**, **Gmail** or both, and connect each in turn: Nandi opens your browser to sign in. The step says what Nandi reads and what it never does (see [Connect your email](#connect-your-email)). Choose how often Nandi checks: 5, 15 or 30 minutes (the default), 1 or 2 hours. A mailbox your Nandi can't connect says "Not available in this build".

**Skip for now** goes on without email; Inbox then shows **Connect your email** until you connect one. When setup ends, Nandi reads the last 14 days straight away, and the name and address of the mailbox go into its **My role** (edit them on Nandi's page).

### Company registries (optional)

Does your company have its own Docker, pip or npm registry (Artifactory, Nexus)? Nandi reads this computer's own npm, pip and uv settings and uses what it finds, so most people have nothing to type. The step shows what it found. **Fill from this computer** copies it into the fields, and **Test** checks a registry. A token found in those files is used by Nandi's proxy only: containers never see it. Docker uses this computer's own `docker login`. Skip the step if your company has no registry.

Later, **Settings › Package registries** is only for overriding what Nandi found: a registry you set there wins over the one from this computer. For pip and npm, pick a [Lock box](#the-lock-box-keys-agents-use-but-never-see) entry for the login. Artifactory and Nexus usually want an HTTP basic login, a username and an API token.

### 4. Work with other people? (optional)

**Join the public relay** is chosen to start with, but nothing joins until you click its button. **Not now** keeps everything on this computer, and nothing connects. **Join the public relay** joins VaultDB.ai's relay with the email you connected in the Email step (see [Join the public relay](#join-the-public-relay)); if it can't be reached right now, Nandi says so and you can join later. **Join the Nandi network** (when your Nandi comes with one) or **Join my team's network** (the relay's address and its join code, or **Paste invite**) joins a relay when you click **Join** or **Continue**; nothing joins, and no seat is taken, before that. If joining doesn't work, Nandi says why and **Continue anyway** goes on without a network. **Let others send requests to my Nandi** is off until you tick it; even then, a request only gets through once an agent accepts requests and you trust the person asking. You can do all of this later in **Network**.

### 5. Starter packs

Pick one to three packs of ready-made agents and workflows. Today's packs:

| Pack        | Agents                                                    | Workflow            |
| ----------- | --------------------------------------------------------- | ------------------- |
| Research    | arxiv-researcher, paper-summarizer, citation-formatter    | `literature-review` |
| Engineering | code-reviewer, test-writer, docs-generator, pr-summarizer | `pr-review`         |
| Content     | blog-draft-writer, newsletter-formatter, seo-analyzer     | `weekly-content`    |
| Analytics   | data-fetcher, chart-generator, report-writer              | `daily-metrics`     |
| Personal    | email-triager, calendar-summarizer, meeting-notes         | `daily-briefing`    |

They install in sequence with progress. A pack that fails can be retried, or left out with **Continue without them**. You then land on the Dashboard, which names the agents you got and suggests something to try. **Skip** installs nothing; the Dashboard's **Get started** cards (install a pack, create an agent by describing it, join a network) are there whenever you want them.

Once something has run and nothing is backed up yet, the Dashboard offers **Set up backup** (a git remote, in **Settings › Backup**).

### Ready

The last step gets Nandi ready. It starts the moment you leave Registries and keeps going in the background, so your first request doesn't wait. It downloads:

- the Docker images agents run in,
- the Claude Code tools,
- Claude Code for Nandi's own calls (the Claude Agent SDK), when your default model goes through Claude Code.

Each item shows Waiting, Working, Done or Failed. A failed item says why and has **Retry** and a link to the guide topic that helps. **Finish** is always on: anything not done keeps going, or runs when it is first needed.

### Where settings live

**Settings** (sidebar, or Ctrl+,) is a full page with one section per job, and each setting lives in exactly one place:

| Section                | What's there                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| ---------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Models & runtimes**  | What runs your agents, on one page. **Nandi (built in)**: the free tokens (a switch, in a release that has them), the default model picked from a list (models whose provider has no key say so; **Custom…** takes any `provider:model`), a line saying which model calls really use and why, and the **Tool sandbox** image (Nandi downloads it when an agent first needs it; **Download now** gets it ahead of time, with its size and progress). **Coding agents**: the **Coding agents' sandbox** image the same way, **Claude Code** (fetched on first use; **Get it now**), then Claude Code, Codex and Gemini CLI with their status and Bedrock models. **Provider keys** (Save runs a test; **Remove** asks first) and Ollama. Team model settings, sessions and the optional local build of the images under **Advanced** |
| **Account**            | Your display name and handle. Changing the handle while backup is set up asks first, because your backup branch changes                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            |
| **Auto-approve**       | Rules that let some items through without a click: mail from a domain (`chase.com`) or an address, or requests from a teammate. See [Auto-approve rules](#auto-approve-rules)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| **Cloud credentials**  | AWS: the profile or SSO sign-in for Bedrock, the access key agents' AWS calls use, and a **Login helper**: your company's own program that renews a profile, run on this computer when you press **Renew**. Saving asks you to approve the exact program and arguments; arguments, including ones that start with `-`, are passed exactly as you wrote them. Only the account's last 4 digits are shown                                                                                                                                                                                                                                                                                                                                                                                                                            |
| **This computer**      | What Nandi found on this computer (Docker, your setup), and **Running containers**: what Nandi has started, with how long each has run or been idle, a **Stop** on each and **Stop idle** for all of them. Stopping one is safe: it starts again when an agent needs it. Nandi also stops a container by itself after about 30 minutes without use, unless a run, an approval, an open port or a browser window needs it                                                                                                                                                                                                                                                                                                                                                                                                           |
| **Package registries** | Your company's Docker, pip and npm registries. Nandi finds them on this computer; set one here only to override. See [Company registries](#company-registries-optional)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            |
| **Internet access**    | Each agent's allowed sites (change them on the agent), recent requests, and the proxy under **Advanced**                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| **Browser**            | My Nandi browser: **Open my Nandi browser** to browse and sign in to sites yourself, and **Sign out everywhere**, for each installed Chrome or Edge. Your own window goes through Nandi's proxy and is recorded; only Nandi's policies can block it. Agents reach only their allowed sites and ask for new ones in one card. See [My Nandi browser](#my-nandi-browser)                                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| **Profiles**           | Separate Nandis on this computer: **Open in a new window**, **New profile**, rename, remove from the list. See [Profiles](#profiles)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| **Backup**             | The git remote: **Back up now** (asks first) and **Restore from remote**, plus this computer's copy                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| **Sources**            | Where the Library gets agents, packs and capabilities, in one list with **Sync** per row and **Sync all**                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| **Logs**               | Model calls, internet, triggers, pilots and connectors                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| **Appearance**         | Light or dark, theme, language (the computer's on a fresh install; English, Español, Français, 日本語, العربية), the companion, and the bull's name                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |

The relay is not here: it's in **Network › Connection**.

**Change a setting by asking Nandi.** In your own chat on this computer, say "make it dark", "use Claude by default" or "cap a run at 1 million tokens". Nandi reads the setting and links to its page. A change always shows a card with the old and the new value, and nothing changes until you click **Approve**. Nandi can change **Appearance** (theme, palette, language), **Models** (the default model) and the token **Budget**. It never sees or changes keys, the Lock box or access rules: those stay in Settings. If your company's policy refuses a model, Nandi says so and doesn't ask. It doesn't work from your phone. A link in a chat that starts with `nandi://settings/` opens that section of Settings, such as `nandi://settings/appearance`.

### Token limits

**Settings › Models & runtimes** has **Token limits** (the Budget). Two fields, each a whole number of tokens:

| Field                         | What it limits                                                  | Default    |
| ----------------------------- | --------------------------------------------------------------- | ---------- |
| **One run**                   | The tokens one run may use                                      | 5,000,000  |
| **A run and its child chats** | The tokens a run and every child chat under it may use together | 10,000,000 |

Type the numbers and click **Save limits**. The largest value is 4,000,000,000. An agent's `agent.md` can set its own limits (`max_run_tokens`, `max_tree_tokens`).

At a limit the run waits for you. A card shows how many tokens it used and about what it cost so far, and gives two choices: **Allow more** (it names the extra tokens) or **Stop the run**. You can also ask Nandi in a chat: "cap a run at 1 million tokens". A separate cost cap, `max_cost_usd` in `agent.md`, stops a run that has cost that much (default $5).

**Arabic reads right to left.** When you pick **العربية** under **Settings › Appearance**, Nandi mirrors the whole layout: the sidebar, arrows and text run from the right.

### Profiles

A profile is a separate Nandi on the same computer: its own agents, chats, sign-ins, keys and settings. Use one for work and one for yourself, or one per client. A new profile starts empty: no sign-ins and no keys, and nothing is shared with your other profiles.

1. Open **Settings › Profiles** (or **Switch profile...** in the Nandi menu).
2. **New profile**: type a name, then **Browse** for an empty folder (the picker can make a new one) and press **Create profile**.
3. **Open in a new window** starts that profile next to the one you're in. The window title shows its name.

You can run several profiles at once, but each one opens in only one window. Opening a profile that is already open does nothing new. **Rename** changes the name; **Remove from list** only takes it off the list: the folder and everything in it stay, and you can add the same folder again later. **Default** is your usual Nandi (`~/.nandi`) and always stays on the list.

Nandi opens the profile you used last. To start a profile from a terminal, run `nandi --profile Work` or `nandi --home D:\work-nandi`.

---

## 4. Your first agent

There are two good ways to get an agent of your own. The fastest is to fork one you installed; the most instructive is to write one by hand. Do the second once, so you know what an agent really is.

### Write one by hand

<!-- studio-guide: build-an-agent -->

Create a folder in your agents repo and an `agent.md` inside it. The folder name is the agent's ID: lowercase letters, digits, and hyphens.

```markdown
---
name: Shell Helper
description: Runs commands in its sandbox and explains the output
model: deepseek:deepseek-flash
allowed-tools: [shell, read_file, write_file, list_dir]
---

You are a careful assistant with a Linux sandbox. Before running a command,
say what it does. After running it, summarize the output in two sentences.
```

Save it as `~/.nandi/repo/.nandi/agents/shell-helper/agent.md`. Nandi watches the repo, so the agent appears on the **Agents** page within a second. No restart, no import. If the file is invalid, Nandi keeps the last good version and tells you what's wrong.

The frontmatter keys you'll use most:

| Key                   | What it does                                                                                                                                        |
| --------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------- |
| `name`, `description` | What you and other agents see. Other agents see only these until it runs, so say what it is for and when to use it. A new agent needs a description |
| `model`               | `<provider>:<model>`: `deepseek:`, `claude:`, `gpt:`, or `ollama:`                                                                                  |
| `allowed-tools`       | Which container tools it may use. Leave it out for all of them                                                                                      |
| `requires_approval`   | Tools that need your OK before every call                                                                                                           |
| `network`             | Hosts it may reach (see [Security model](#13-security-model)). None by default                                                                      |

`agent.md` is the one file an agent must have. Nandi 0.2 named it `skill.md`: the first start of Nandi 0.3 renames it in every agent you have, installed ones too, in one commit ("Upgrade agents to agent.md"), and changes nothing in it.

Prefer putting long-lived standing instructions in an `instructions.md` next to `agent.md`: it's appended to the system prompt and keeps the frontmatter file short.

**Playbooks.** An agent can have step-by-step guides for the kinds of work it does, in a `skills/` folder next to `agent.md`: one Markdown file per playbook, `skills/<name>.md`.

```markdown
---
name: pay-a-bill
description: Pay a bill on the biller's website, with you making the payment
when: A bill is due, or you ask it to pay one
---

1. Plan the run first ...
```

- `name` is lowercase words joined by hyphens and must match the file name. `description` and `when` are one line each. The steps stay at 900 words or fewer. A playbook sets no `model`.
- Every run lists only each playbook's name, description and when to use it. The agent reads a playbook's steps (`skill_get`) when a task calls for it, so an agent can know many playbooks and still start quickly.
- Open an agent's **Playbooks** tab to read them, change one, add a new one or delete one. Saving checks the same rules. An installed agent's playbooks are read-only, like its `agent.md`.
- **"Remember how I do this."** Tell an agent you made (Nandi too) how you want something done, for example "remember: I pay bills from Chase, never the card". It drafts a playbook and asks you first: the card shows its name, what it covers, when it's used and the steps (**Show the steps**). A change to a playbook it already has says "replaces the current one" and shows what changes (**Show the changes**). **Approve** saves it to `skills/`; **Reject** saves nothing. Installed agents can't do this.

### Or fork an installed agent

Installed agents are read-only. Open one, click **Fork** in the banner, and give it a new ID and name. The copy is yours: fully editable, and no longer updated from the marketplace. Forking is how you customize anything you installed.

### Send the first message

![screenshot: Agent view with a tool call card](placeholder)

Open the agent and type a task:

```text
Run "uname -a && df -h /" and tell me what kind of machine this is.
```

Then watch it work:

1. **Starting agent runtime…** The first message starts the agent's container (`nandi-agent-<tag>-shell-helper` in `docker ps`, where `<tag>` is eight letters and digits that tell your Nandi's containers apart from another Nandi's on the same computer). It stays up for later messages.
2. **Thinking…** Tokens stream in as the model plans.
3. A **tool call card** appears for `shell` and runs straight away: the command stays inside the agent's sandbox, so it doesn't ask. The card says what it did in plain words ("Run a command: uname -a") and shows the raw arguments under **Details**. Add `requires_approval: [shell]` to the frontmatter if you want each command to wait for **Approve** and **Reject**.
4. The card shows the result (`stdout`, `exit_code`), the model reads it, and it writes the final answer.

Each agent works on **one request at a time**. Send another while it's busy and it's queued: the strip above the chat says "+1 queued", and **Show queue** lets you drag requests to reorder or remove them. **Stop** cancels the current turn.

### What the agent sees

Inside its container, the agent's folder is mounted read-only at `/agent/skill` and its working folder (`~/.nandi/local/work/<agent-id>` on your machine) read-write at `/agent/workdir`. File paths in its tools are relative to that working folder, so files it makes land there. Folders you share with it appear at `/agent/folders/<name>`, read-only unless you shared them for writing, and its file tools reach them too. When it wants to write in a read-only one, it asks first ([Approvals](#approvals)). Nothing else on your disk is visible to it. When a tool fails, the chat shows why on the tool's card.

---

## 5. Managing your team of agents

### Finding your way

The sidebar has what you come for at the top: **Nandi**, **Automations**, **Agents** and **History**; **Library**, **Network** and **Settings** sit at the bottom of the panel, with the space between growing with the window. Under Nandi come the **Inbox** (with its count, which also shows on Nandi while its branch is closed), **My notes**, **+ New chat**, the work going on now and your five latest chats. Automations opens to **Workflows** and **Triggers**, Agents to each agent (busiest first) and History to **Decisions** and **Audit log**. Nandi opens when the app starts. Click a name to open it (and its branch), or the arrow beside it to open or close the branch only. Branches stay as you left them, and the one above the page you're on opens by itself.

| Item            | What's there                                                                                                                                                                                                |
| --------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Nandi**       | One place to talk: **What should I do?**, then **Live** (what needs you, what's working) and your chats by state (Waiting, Working, Failed, Done; pin one to keep it). **Nandi's settings** opens its page. |
| **Inbox**       | Under Nandi: what waits on you, each with its fix right there, your to-dos and reminders, and what to do first on a new install. Its count is on the item and on Nandi.                                     |
| **Automations** | **Workflows** and **Triggers**, each with its last run, its **Next run** (for a schedule) and its **New** button.                                                                                           |
| **Agents**      | Every agent as a tile (or a row, with the **List** button) with its runtime, last 7 days and sharing. Click one for its page (Overview, Chat, Runs, Settings); **New agent** makes one.                     |
| **History**     | Every past chat (searchable), every run and delegation with filters and CSV export, **Decisions**, and **Audit log**.                                                                                       |
| **Library**     | **Installed**, **Browse** and **Shared with me**: agents, workflows, tools (built-ins, connectors, pilots) and packs, each with one card.                                                                   |
| **Network**     | **People**, **Groups**, **Sharing** (Gateway, Shared by me, Trust graph, Capabilities) and **Connection** (the relay). A dot shows whether you're connected.                                                |
| **Settings**    | **Models & runtimes**, **Account**, **Cloud credentials**, **Internet access**, **Sources** and **Logs**.                                                                                                   |

Up and Down move through the sidebar, Right opens a branch (or steps into it), Left closes it (or goes back up), and Enter opens the page. **Ctrl+K** (⌘K) opens the command palette; its first row, **Ask Nandi: …**, sends what you typed to Nandi.

Some pages have had other names. This is where they are now:

| You may remember | Now                                                                                                                                    |
| ---------------- | -------------------------------------------------------------------------------------------------------------------------------------- |
| **Dashboard**    | Not in the sidebar any more. Start on the **Nandi** page: **What should I do?**, **Live** and your chats                               |
| **Harnesses**    | **Settings › Models & runtimes › Coding agents**: Claude Code, Codex and Gemini CLI, with their status                                 |
| **Directory**    | **Network › People**                                                                                                                   |
| **Gateway**      | **Network › Sharing**                                                                                                                  |
| **Studio**       | **Ask**: the chat with the workspace that drafts agents and workflows. Open it from **New agent**, or **Open in Ask** in the companion |
| **Egress**       | The **Internet** tab of **History › Audit log** (also **Settings › Logs**)                                                             |

### Keyboard shortcuts

| Action                                   | Windows and Linux | macOS           |
| ---------------------------------------- | ----------------- | --------------- |
| Command palette                          | Ctrl+K            | Cmd+K           |
| Settings                                 | Ctrl+,            | Cmd+,           |
| Show or hide the sidebar                 | Ctrl+1            | Cmd+1           |
| Show or hide the right panel             | Ctrl+2            | Cmd+2           |
| Refresh the page                         | F5 or Ctrl+R      | F5 or Cmd+R     |
| Close the window                         | Ctrl+W            | Cmd+W           |
| Minimize the window                      | Ctrl+M            | Cmd+M           |
| Full screen                              | F11               | F11             |
| Show or hide the companion, from any app | Ctrl+Shift+Space  | Cmd+Shift+Space |

**Closing the window hides it.** Nandi keeps running, so agents and triggers carry on. The companion (the bison) stays on screen, and clicking it or pressing its shortcut opens the card again. Use the companion's Quit to end Nandi. On macOS the Dock icon also reopens the window. There is no system tray icon.

### Nandi, the built-in agent

Nandi is the agent that is always there. It comes with the app, not with a pack. It answers the ask box, keeps **My notes**, checks your mail, and answers requests sent to you. It is an ordinary agent in your repo (`.nandi/agents/`), so you can edit it, and Backup keeps its history. You can't delete it: My notes and the requests from your team depend on it. If you remove its folder, Nandi writes it again. Its morning digest, mail check and weekly retro are ordinary triggers that you can edit or remove.

### Inbox

The Inbox answers "does anything need me?". From the top:

- **Needs attention**: what went wrong on this computer, with the real message and the fix (see Problems on the Inbox below).
- A few nudges when they apply: set up a model or Docker, connect your email, back up, and the packs you just installed.
- **Since you were away**: what Nandi started, updated or decided while you were out.
- One line about your network: "Connected · 4 people online", or "Not connected" with **Join a network**.
- Everything waiting on you, each with its fix right there (see Approvals below), with your to-dos grouped under it. **Add a to-do** is here.
- **Recent changes**: notes, agents, workflows and files changed lately, each linking to its page. It stays hidden until something changes.

Running and finished work is not on this page: it shows in the work tray on every page, and **History** has all of it. When nothing needs you, the Inbox says so in one line. On a fresh install it shows **Get started** instead. Everything updates live.

**History** lists your past chats (search finds them by title or message), then every run and delegation, both ways, in one table. Filter by search, date, status, source (you, a trigger, a schedule, a workflow, another Nandi), direction, agent and member; the filters stay put when you open a row and come back. **Export CSV** saves exactly what the filters show.

### To-dos and reminders

Nandi keeps your to-do list. When it reads your mail, your calendar or a chat, it adds one to-do for each thing you must do, check or remember, in one plain sentence with the deadline ("Reply to the landlord about the deposit. Deadline Friday."). Reading the same email again never adds it twice. Add your own with **Add a to-do** above the Inbox: the text, Do, Check or Reminder, and a date if you like.

On Inbox, your to-dos sit in three groups: **Do now**, **Check and close** and **Reminders**, soonest first. Red is overdue, amber is due within two days. A reminder has a bell and its date first; it rings in the last three days and only then counts in the Inbox badge. Each card says where it came from, and links to what Nandi already prepared for it, such as a payment waiting for your approval.

- **Done** marks it done; **Done with a note** lets you say what you did. **Done recently** keeps the last week, with **Undo**.
- **Hand to an agent** gives it to Nandi or one of your agents: a chat opens with "Please do this: …" (for another agent, a child chat of the to-do's chat). While it works, the to-do shows under Working in the tray; when it's finished, it comes back with "finished: mark done?" so you check the result.
- **Always hand work like this…** tells Nandi to hand that kind of work to an agent from now on, without asking. Nandi hands on only work you set up this way; the rest stays a to-do. The agent still asks before it sends, pays or posts. Settings › Trust lists these and removes them. An email can never add one.
- The tray on the right lists the same to-dos one line each, with a small due chip.

Every add, hand-off, done and undo is in **Decisions**. To-dos need no relay.

### Approvals

<!-- studio-guide: approvals-and-policies -->

An approval is a tool call that is waiting for your approval. The agent is suspended, not spinning: it uses no tokens, and the approval survives an app restart.

Every approval waiting on you is in the **Inbox** (Nandi › Inbox in the sidebar, its number also on Nandi), together with workflow steps waiting for your approval, questions another Nandi asked you, manual workflow steps, and a missing model. Each has its fix right there. Failures from the last day are listed after them with **Retry** and **Dismiss**; they aren't counted in the number. Work Nandi started on its own (the morning digest, a trigger, the mail check) isn't listed as failed straight away: Nandi tries it again after 2 minutes and again after 10, and it only turns red once those tries fail too. If the app was closed at 8:00, the morning digest runs when you open it (up to 12 hours late). You can decide the same approval in the chat, in the run's **Approvals** tab, on its Request page, or in the Inbox: deciding it in one place clears it everywhere.

- **Approve** runs the call; the agent continues.
- **Reject** asks you to confirm, then skips it; the model is told, and should adjust its plan rather than retry.
- An approval nobody decides **expires after an hour**, the same as a reject: the run goes on without that call (or stops, if it can't). The card counts down ("Expires in 12 min").

Approvals work the same on every runtime. On Claude Code, Codex or Gemini CLI, the CLI waits while its tool call is in your Inbox: approve and it runs, reject (or leave it an hour) and the CLI is told no. If Nandi quits while a call waits, that run is cancelled.

**What asks and what doesn't.** Approvals follow what crosses the agent's sandbox, not every command. Inside its container the agent has an internal network, the egress proxy as its only way out, no Linux capabilities and a read-only root, so what stays there is low risk.

| Runs without asking (inside the agent's sandbox)       | Still asks (crosses the boundary)                                                      |
| ------------------------------------------------------ | -------------------------------------------------------------------------------------- |
| Shell commands                                         | Writing in a folder you shared read-only: **Allow once** or **Always for this folder** |
| Reading, writing and deleting files in its work folder | Opening a new website (the site card)                                                  |
| Installing packages through Nandi's registry proxy     | Releasing a Lock box secret                                                            |
| Starting a server on its own port                      | Opening a port on your computer                                                        |
| Building and running code                              | Acting as you: sending email, posting, `git push`, AWS changes, browser submit or pay  |
| Writing in a folder you shared **Read and write**      | Settings changes, and anything on a connector or pilot that runs on your computer      |

- **Always for this folder** is kept as a grant for that agent and folder. The folder mounts read-write from the agent's next container. Remove it in **Settings › Connector access**.
- A company policy (`tools.ask` in `.nandi/policies/`) still makes any tool ask, and so does **Needs approval** on the agent's page (`requires_approval` in its `agent.md`).
- Every command still lands in the run's record, asked or not.
- After upgrading, agents no longer ask before `shell`, `read_file`, `write_file` or `list_dir` inside the sandbox: Nandi takes them off `requires_approval` once, when it upgrades the agent's file. To keep asking for an agent, add the tool back under its **Needs approval**.
- **Allow once** lets the agent write files in that folder for the rest of the task, not just the one file. Removing **Always for this folder** turns the folder read-only at once, or after the agent's current run.

**Requests from other Nandis that need your approval.** If you set one of your gateway's capabilities to **Needs my approval**, a request for it waits instead of being turned away. It shows in the Inbox as "Sam asked for finance.risk", with what they asked, when it's due, **Approve** and **Decline**. Approve and the request goes on. Decline asks you first, then Sam sees "You declined this request" and can send it elsewhere. Nobody deciding by its due date counts as no. While it waits, Sam sees "Waiting for you to approve this request" on their Request page. A workflow step waiting for approval can be approved or rejected from the Inbox too.

**When your Nandi is busy**, a request from another Nandi waits in line instead of being refused. Its Request page shows "Place in line: 2", and the sender sees the same. It waits until the request is due, then stops as timed out.

**When an answer comes back,** you're told: the Inbox shows "Lena answered" with what she said (or "marked it done", "declined it", or "no answer by the due date"), and the companion sends a notification while it's hidden. **Dismiss** takes it off the list. Turn the notifications off in Settings › Appearance › **Notify me when requests come back**. Answers that arrive while you're still in the chat show there instead.

**Requests last until they're due.** A question or request you send to someone's Nandi has a due date: the one you give ("due Friday"), else 2 days for a question and 1 day for anything else (7 days for assigned work). If they don't answer within a few minutes, Nandi tells you it's waiting and you carry on. If they're away, it reaches them when they're back. The answer comes back on its own, and "What am I waiting on?" shows it. Past its due date, the request ends and says so.

Two kinds of approval are not per call:

- **Marketplace consent.** An installed agent can't run until you allow each capability it requests (tools, network hosts, AWS, pilots). **Install and allow** in the Library does it at install; an agent installed another way asks with **Review and allow** before its first run.
- **Pilot consent.** Pilots (host-side OS control, see the **Pilots** page) need a per-agent, per-capability grant. Every pilot tool also asks per call unless it's marked read-only.

### Reviewing runs

Every turn is a **run**. Open **History** (or an agent's **Runs** tab, which shows what each run was **Part of**: Chat, a workflow, a trigger or a request) for the history with tokens and cost. Click a run for its detail view:

| Tab       | Shows                                                            |
| --------- | ---------------------------------------------------------------- |
| Overview  | Status, source (you, a workflow, a trigger, another agent), cost |
| Timeline  | Every step, tool call, and result in order                       |
| Output    | The agent's final reply                                          |
| Files     | Files it touched                                                 |
| Logs      | Raw events                                                       |
| Analysis  | Ask questions about the run ("why did step 3 fail?")             |
| Approvals | What it asked for and what you decided                           |

**Settings › Logs** collects model calls (model, tokens, cost; never prompt text), internet requests, trigger fires, pilot actions, and connector calls.

### Editing an agent

Each agent's page has four tabs:

- **Overview**: a health card (runs, failures and cost over the last 7 days, one square per day) with the fix for any problem ("Pick a model", "Add a key"), what waits for you, recent work, and which workflows use it.
- **Chat**: talk to this agent; it has its own message box.
- **Runs**: every run with its status, filterable, and what it was part of.
- **Settings**: **General** (name, description), **Model** (runtime; for Nandi, a provider and model by name, where providers without a key are greyed out; for a CLI runtime, the CLI's model; it always runs in a container), **Permissions** and connectors, **Sharing** ("Accepts requests from other Nandis" asks before turning on), **Image** (below), **Advanced** (memory, CPUs, memory notes) and **Delete**, which asks you to type the agent's name. **Save** writes the agent's files.

If an agent is set to a model whose provider has no key yet, another model answers it. Its page says so under the header on every tab, Chat included ("No Anthropic key yet, so calls use GPT-5."), and so does **Settings › Model** while you choose. Add the key in **Settings › Models** and the line goes.

To change instructions or tools, click **Edit in Ask** in the page header. **New agent** on the Agents page starts from a template (Blank, Researcher, Writer, Helper) with your default model, or hands the description to **Ask**. Start, stop and restart a container agent from the page's **⋯** menu.

Editing the files directly is equally valid. Either way, the change is staged in git; **Sync now** in the account menu commits, pulls, and pushes everything.

**Your rules.**

- Every agent's Settings has **Your rules**: its `instructions.md`, standing rules added to every run ("always cite the ticket", "never touch prod").
- For an agent installed from Library, they're saved as your own copy beside the install. The agent stays installed and updatable, and updates keep your rules. **Reset to default** goes back to the rules it shipped with.
- You can also ask in Ask: "make PR Reviewer flag every TODO".

### Choose the image an agent runs in

An agent's tools run in a container. In the agent's **Settings › Image**, or when you click **New agent**, choose where it starts from:

| Choice                        | What it means                                                                                          |
| ----------------------------- | ------------------------------------------------------------------------------------------------------ |
| **Nandi's image**             | Nandi's own image with its tools. Right for most agents. Nandi downloads it when it's needed.          |
| **An image on this computer** | One of your Docker images. Nandi adds its layer on top, so the agent can use the tools already inside. |
| **Your own image**            | Type its name, for example `registry.example.com/team/python-ml:3.11`. Nandi asks before it downloads. |

- Nandi downloads your image with your own Docker sign-in. For a private registry, run `docker login <registry>` once. Nandi never stores your sign-in.
- The first run adds Nandi's layer: its tools, Python packages and the agent's folders. Later runs reuse it. When you pull a newer version of your image, Nandi adds its layer again by itself.
- **Build and test** does that now, without a run: it downloads the image, adds Nandi's layer, and runs a quick test in it with no network. It shows whether Nandi's tools can run there, plus the Python version, the system, and tools found inside such as git, node or java. You don't need to save first. To use an image from your own Dockerfile, build it with `docker build -t my-tools:1 .`, choose it under **An image on this computer**, then click **Build and test**.
- Nandi starts the container its own way. Your image's own start command is never run.
- If your image can't work, Inbox says why and what to do: no shell, no Python 3.10 or later, built for another kind of computer, or a registry that wants you to sign in.
- Coding agents (Claude Code, Codex, Gemini CLI) run in Nandi's coding sandbox, so they don't show this choice.
- Agents from a pack keep the image their publisher chose. Nandi downloads it and never builds it.
- **In Ask**, say "make me an agent that uses our python image". Nandi lists the images on this computer, asks you to confirm one, shows what inputs the image seems to expect (never secret values), saves the agent, then runs **Build and test** for you after you approve it.

**Ports to open.** If the agent runs something you want to open, such as a dev server on port 3000, type the port under **Ports to open** (up to 5, for example `3000, 8080`). Nandi opens each on this computer only (127.0.0.1), never on your network. If the port is taken, Nandi picks a free one. While the agent runs, Settings shows where to go: "Container 3000 → http://127.0.0.1:53124", with **Open**.

### Show results as a web page

Ask an agent to "show the results as a web page". It writes the page into a `pages` folder in its work folder and gives you the link, or opens it in its browser if it has one.

- The link opens on this computer only (`http://127.0.0.1:...`). It has a secret part, so another agent or another person can't guess it.
- Pages are read-only. They can't reach the internet or send anything anywhere: everything they show comes from the agent's folder. Nandi serves each page with a content policy: no scripts from outside, no forms and no frames. A dashboard that loads a script or font from the web shows without it, so ask the agent to put everything in the page.
- An agent's browser may open its own pages, and nothing else on your computer.
- In the agent's **Settings › Image**, **Open its pages** opens them again later.
- **Run files.** Files an agent makes for one run or chat are saved in that run's own folder, not in My notes (lasting things stay in My notes). The agent links them in its reply, and each shows as a chip in the chat and in the run's **Files** tab. Click a chip to open the file. Web pages and pictures open in the agent's browser; only safe file types open at all.

### Turn limits, memory, and self-checks

Recent releases add a few behaviours you control from `agent.md`:

```yaml
max_turns: 50 # stop the run after this many steps (default 50)
max_cost_usd: 5.0 # stop once the run has cost this much (default $5)
max_run_tokens: 5000000 # wait for you once one run used this many tokens (default: Settings)
max_tree_tokens: 10000000 # the same for a run and all its child chats together
middlewares: [verify_on_stop, compaction, plan_first, finish_check] # the default; [] turns them off
memory_disabled: false # true: no memory.md for this agent
```

- **Limits.** A run that hits `max_turns` or `max_cost_usd` is stopped, and the reason shows in the run. Lower `max_cost_usd` on agents that run unattended.
- **Steer and stop child chats.** While a child chat works, open it and type in its box to tell it something: it reads your message at its next step, as yours, not as the asking agent's. **Stop** on a child's card in the parent chat (or Stop in the child chat) stops that one; **Stop child chats** in the parent chat stops them all. The parent is told "stopped by the person" and goes on without that answer. Both show in the runs' events.
- **Nandi keeps an eye on its child chats.** Nandi can check how its child chats stand, send one new direction, or stop one, but only the children of the chat you are in. Ask "what are my agents doing?" and it lists every live run. When a child needs your approval, the card also shows in the parent chat; answer it there or in the child chat. Nandi never approves for you.
- **Token limits.** Before each model call, Nandi checks how many tokens the run has used, and the run with all its child chats. When one reaches its limit, the run waits for you, in the chat and in the Inbox: "This run used 5,000,123 tokens of its 5,000,000 limit", with the cost when the model's price is known. Type how many more tokens to allow and choose **Allow**, or **Stop the run**. The wait survives closing Nandi. Set the limits for every agent in **Settings › Models › Token limits** (5 million per run and 10 million per run with its child chats by default, so normal use never meets them), or per agent with `max_run_tokens` and `max_tree_tokens`.
- **Memory.** After a run, the agent may save up to three durable facts ("the user's repo uses pnpm") to `memory.md` in its folder, and memory is loaded into its prompt on later runs. It's a file in your repo like everything else; review and edit it in the agent's **Memory** tab. Turn it off with `memory_disabled: true` or the tab's switch.
- **Verify on stop.** If an agent wrote files and is about to finish without checking them (running tests, a type check, re-reading the file), it gets one nudge to verify first. It's a heuristic; firings are logged to `~/.nandi/local/logs/verify.log`.
- **Compaction.** When a long run nears the model's context window, it ends as **compacted** and a continuation run picks up from a summary plus the most recent steps. The run detail links the two ("continued from").
- **Many tools.** An agent with more than 15 tools (say, several connectors) starts with its core tools plus `tool_search`, and loads the rest by searching for them as needed. You'll see `tool_search` calls in the timeline; they never need approval.

### Looking at one run

Open a run from an agent's **Runs** tab, a Request's step, or Inbox. The title says which agent, what it was asked, and when.

- **While it runs**, the page opens on **Timeline** and updates as the agent works; the time ticks. **Stop** ends it. If the run already wrote files, sent something, or is waiting for your approval, Nandi asks first. If the agent has its browser window open, Stop asks "Close the browser too?": **Keep it open** leaves the window so you can look around, **Close** shuts it. Stop never closes the window on its own.
- **Once it's done**, the page opens on **Overview**. **Re-run** sends the same input again in the run's own chat and keeps you on the page. The card with the answer is **Result**, and **Open chat** (under **Actions**) opens the conversation it ran in. Re-run asks first when the run wrote, sent, ran a command, or asked another agent.
- **Timeline** shows each step to the second and how long it took.
- **Run again from here.** On a finished run's Timeline, each of the agent's steps has **Run again from here**. Add a changed instruction or pick another model if you like (both optional). A new run starts with this run's record up to that step: tools it already used are not run again, their results are reused. From that step on it runs live, and anything that writes or sends asks for your approval as usual. It uses the agent as it is today, and says so if the agent changed since. Each run links to the other: "Replayed from …" and "Replays: …".
- **Logs** has one readable line per event. Filter by Model, Tool, Approval, Error or Other, or search; click a line to see its raw data. **Copy log** copies everything.
- **Files** lists what the run read and wrote. **Open** and **Show in folder** work in the desktop app; **Copy path** works everywhere. Under **This run's own files** are the files the agent made for this run only. A web page or picture (SVG) opens in the agent's own browser through Nandi, never in your everyday browser; other files open only if they are a safe kind.
- **Approvals** lists what the run asked you. For a run on Claude Code, Codex or Gemini CLI that asked nothing, it lists what the agent's allowed tools let the runtime do or refused.

### Ask and the companion

<!-- studio-guide: companion-and-appearance -->

**Ask** is a chat with the workspace itself: ask it to draft an `agent.md`, design a workflow, or explain an error. It looks things up in your Nandi (runs, Requests, agents, workflows) and reads its built-in guides on how to do things. It shows you the file, then saves it once you approve the save card: new agents, workflows, triggers, connectors (tools from outside services and shared folders), capabilities and policies all land in your repo that way, and open in the editor on the right of the page for changes. Ask it to "run the weekly report" and it shows you a plan; nothing starts until you approve it. The **companion** is the bison in a corner of your screen, above your other apps, lying down and breathing, with a count when something needs you. It moves by default; Settings › Appearance › **Bison moves** sets it to Never, or to follow your computer's reduce-motion setting (on Windows, Animation effects). Drag it to any corner; it snaps there and stays after a restart. Click it, or press Cmd/Ctrl+Shift+Space, to see what needs you, what's running and what finished recently; you can approve or answer right there. Ask it about your work in plain words ("what did my agents do today?"), or start with "@Agent name" to talk to one agent. Requests it mentions appear as live cards. Clicking something that's running or finished keeps you in the companion: it's pinned at the top as a live card, where **Ask about this** points the chat at it; its **›** opens the full page in Nandi. On a Request's page, **Watch in companion** does the same. Clicking elsewhere shrinks it back to the bison; to have no bison at all, turn off **Nandi on the desktop** in Settings › Appearance, and the shortcut shows and hides the card instead. Closing the main window leaves the companion running: **Open in Nandi** brings the window back, and **Quit Nandi** in its ⋯ menu quits. When the card is closed it notifies you about new approvals and questions; turn this off in its ⋯ menu or in Settings › Appearance. To change an agent or workflow, it hands you off with **Open in Ask**. **Cmd/Ctrl+K** opens the command palette for everything else.

### The Nandi page and live work

**Nandi** in the sidebar is where you talk. Type what you want into **What should I do?** at the bottom, or tap one of the examples above it (a new few each time, in your language, with what you haven't tried yet first; when one needs something you haven't connected, it offers to connect it): each new chat is its own conversation with Nandi, with its own runs, and it gets its name from your first message. Your chats sit in sections by state: **Waiting** (an approval needs you), **Working**, **Failed** (the last run failed) and **Done**, with empty sections hidden and a small pill on each chat. Each section lists its chats newest first; **Done** shows the last 10, the pin keeps one there however old it gets, and the rest fold under "older chats". The sidebar's latest chats carry a dot for the same states. Your earlier chats with Nandi, from before chats were separate, are one chat in that list: "Earlier chats with Nandi". **Nandi's settings** opens Nandi's own page (its rules, runs and settings). Ask's editor for agents, workflows and policies is still there: **Edit in Ask** on an agent's page.

Nandi makes agents and automations too. Say "make me an agent that reads arxiv.org every morning" or "every Monday at 8, send me the week's bills": Nandi writes it and shows a card in the chat with what it will create and what it may reach (the sites, connectors and tools). **Create** saves it, **Edit** opens it in the editor for you to change and save, **No** saves nothing. Saving an agent or an automation is only possible on this computer, never from a paired phone.

To talk to another of your agents, type `@` and pick it: `@Researcher find three papers on agents` starts a chat with Researcher instead of Nandi. Its chats show in Live and your chats with its name and icon.

On your company's relay, `@` lists your colleagues (a green dot when they're online) and your groups too. `@Sam can you review the Q4 numbers?` sends Sam a request from you, and `@Finance …` sends it to everyone in the group. The chat shows a card for it, Sent, Seen, then Answered with their answer. Without a relay the list shows your agents only.

Everything your agents are doing right now shows on the **Nandi** page under **Live**, however it started: your own chat, a trigger, a workflow, a check of your mail, or one agent asking another. What needs you comes first, marked **Needs you**; then what's working; then what finished in the last hour, faded. Each row says which agent, what it's doing now ("Step 2 of 5 · Reading 3 emails from Acme") and how it started ("Morning brief", "Workflow: Pay bills", "Asked by Nandi"). The same live chats are listed under Nandi in the sidebar. With nothing going on, there's no Live section at all.

Open one and you watch it as a chat: its messages as they come, its plan, and its approval cards, which you approve right there (it's the same approval as in the Inbox; deciding it in one place clears it everywhere). The steps it takes fold under **Show steps**; what it tells you and what it asks you stay in full. **Stop** is at the top while it works, and typing just "stop" does the same. Stop ends everything the work started: the agents it brought in, and your messages still waiting behind it. If its browser is open, Nandi asks "Close the browser too?"; only **Close** closes it. With no answer, or **Keep it open**, it stays open so you can look around. A browser left alone closes by itself after 30 minutes (an hour after an error), unless a run left it open for you. If it stopped on an error, one line says what happened, with **Try again**. **Details** opens the run's full record.

You can reply in a live chat at any time, also while it works. Your reply is its next turn, in the same chat, and the agent works on it with the same access it always has. Sent while it's busy, your reply shows "Nandi will read this next" until it gets to it. After an error, tell it what to change.

When Nandi brings in another of your agents, that agent shows up in the same chat, like a person in a group chat: "Researcher is working on it". Its steps fold away; if it needs your approval, the card shows right there in the block, and approving it there is the same as anywhere else. **Open chat** opens that agent's own live chat.

From the Inbox, **Open chat** under an approval takes you to its live chat. In an agent's Runs tab and on a run's page, a run that's still going has **Live: open the chat**. The run's page keeps the full history.

#### Automation chats and the receipt

Each trigger and each workflow run has its own conversation in your chats, named after it. You read it there but can't reply: it says "An automation ran this". When a run in a chat finishes, a **Receipt** sits under its last message. It starts closed (open on a failed run). Open it to see how the run ended (Done, Failed or Stopped), the files it left as chips, how many approvals you decided, and **Details** and **Open request** links.

#### Child chats

An agent can hand parts of a task to your other agents, or to itself, and they work at the same time. Each part is a **child chat**: its own chat with that agent, with its own context. In the chat that asked, each part is a small card with the agent, what it was asked, its state and **Open chat**. That chat says **Waiting** until every part is done, then goes on with their answers. Its agent is free meanwhile, so your other chats with it keep going.

On the **Nandi** page and in the sidebar, child chats fold under the chat that started them ("2 child chats"), each with its own state. Open one to watch it work. You can't type into a child chat: it says which chat it works for, with a link back. If a child needs your approval, the card is in that child chat. **Stop** in the parent chat stops its children too; stopping a child tells the parent it was cancelled. Child chats nest three levels deep at most, and one step starts five at most.

**Nandi as supervisor.** Ask Nandi for work with several parts and it can split it across your agents. It answers simple things itself, gives each piece to the agent that fits it best, and can start a child chat for itself on a long task. It checks what comes back and tells you in one short answer what each part did. You approve each hand-over, and each part asks for its own approvals.

### What runs on its own, and what doesn't

<!-- studio-guide: how-nandi-works -->

You can ask Ask any of these questions yourself, for example "Does Nandi keep watching my work?" or "When does it update my notes?". It answers from the same built-in guide this section comes from.

- **Nothing runs unless something starts it.** An agent runs when you message it, when a Request or workflow step reaches it, when a trigger fires, or when someone on your network asks it something. Between runs no agent watches anything and no model is called. Triggers fire only while Nandi is running. Requests and assigned work pick up where they were after a restart.
- **How Nandi keeps track.** It keeps no list of its own. Ask "What am I waiting on?" and it reads the app's records of what you asked others and what they asked you, with status, due dates and what's overdue. When a teammate clicks **Done** or **Decline**, Nandi records it straight away, even if Nandi isn't running. You see it the next time you ask. The arrival doesn't start Nandi, so it won't tell you by itself.
- **When it updates your notes.** Only during a conversation with you, and only when it judges something worth keeping: the first get-to-know-you questions, something you mention (a deadline, decision, owner change or contact), or a request result that comes up in the chat. Work teammates assign you goes in too: early in each chat it checks what's on your list and notes what's new (who asked, what, when it's due) and what you marked done or declined. It says where it noted it. It never changes your notes while answering a teammate's question, and Ask never writes notes. If you don't talk to it, the notes stay as they are.
- **Its own schedule.** Nandi comes with three triggers, on from the start: **Morning digest** (every day at 8:00, a short brief for your day), **Mail check** (every day at 16:00, a look over the day's mail for asks with no reply; it runs only once a mailbox is connected) and **Weekly retro** (Fridays at 17:00, see the next point). Change, turn off or delete them in **Triggers** like any trigger. A deleted one stays deleted; **Reset to defaults** on Nandi's page brings them back. Their answers are in each trigger's **Firings**.
- **It gets better from your corrections.** Once a week, the **Weekly retro** reads what you corrected in the last week: calls you refused, drafts you changed before they went out, runs that failed or were tried again. If it sees a pattern, it proposes at most three small changes, each an Inbox item: "Nandi suggests a change to <agent>", why, **Show the change**, and the runs it learned from. Nothing changes until you press **Apply**. Apply saves the change as one entry in your backup history; **Undo** puts it back the way it was. A change can only edit an agent's instructions, a playbook, a workflow or a trigger, or take access away. It never adds a tool, a website, a secret, a connector or a browser permission, never removes an approval, and never edits an agent from a pack. Over the next runs Nandi compares how often you correct that agent with before. If the change didn't help, you get one note in the Inbox with **Undo** and **Keep it**.
- **Want another check-in?** Add a schedule trigger that messages Nandi, for example at 9:00 on weekdays: "Check my deadlines and open requests and tell me what needs my attention today." Asking or assigning anyone still waits for your approval.
- **Updates** happen only when you choose Library › Installed › **Check for updates**.

---

## 6. Workflows

<!-- studio-guide: agent-or-workflow -->

A workflow chains agents: each step sends a message to an agent and waits for its final reply before the next step starts. Use one when a task has a clear hand-off ("research, then summarize, then post"). If you just want one agent to do several things, put that in its instructions instead.

### Build one

<!-- studio-guide: write-a-workflow -->

Open **Automations → Workflows** and click **New workflow**:

- **From a template…**: pick a starting point (Daily summary, Review new files, Approve then send, Two-agent pipeline), name it, and choose an agent for each step. Nandi saves it and opens its graph. If you have no agents yet, it offers a starter pack first.
- **Describe it in Ask**: say what you want in plain words and let Nandi write it.
- **Import a workflow file…**: bring in a YAML file from elsewhere.

Under the hood, workflows are YAML files in `~/.nandi/repo/.nandi/workflows/`. The file name must match the `id`:

```yaml
id: daily-report
name: Daily Report
description: Reads the day's papers and posts a short report.
steps:
  - id: research
    agent: arxiv-researcher
    input: "Find today's three most-discussed papers on AI agents"
  - id: summarize
    agent: paper-summarizer
    input: 'Summarize each in one paragraph: {{research.output}}'
    critical: true
  - id: publish
    agent: shell-helper
    input: 'Write this to report.md: {{summarize.output}}'
    requires_approval: true
```

- `{{step.output}}` is an earlier step's final reply. That's the only way data passes between steps: each agent has its own working folder, so agents can't share files.
- `requires_approval: true` ("Asks you first") pauses the run before that step's message is sent.
- `critical: true` puts the step ahead of other background work in the agent's queue.
- `description` is optional; it's what the workflow's Overview says it does.
- Unknown keys are errors, so typos fail loudly.

Save the file and it appears under **Automations → Workflows**, with how many steps it has, what starts it ("At 09:00, Monday through Friday", a webhook, or you), and how its last run went.

### Run it and follow along

![screenshot: Workflow graph with step details](placeholder)

Open the workflow and click **Run** (it's greyed out while a run is already going). The page has four tabs:

- **Overview**: what it does, how the last 30 days went, its steps with the agent for each, the triggers that start it (with the next scheduled time) plus **Add a trigger**, and recent runs. A run opens its request.
- **Graph**: the steps and the `{{…}}` links between them, with live status on each node. Click a node to open its panel beside the graph (drag the edge to resize it, × to close it). There you can change the step's agent, its message and **Ask me first** at any time. If a run is going, the change applies to the next one.
- **Runs**: every run, who started it (You, a trigger by name, or another Nandi), how long it took, and its transcript step by step. **Run again** asks first, because every step runs again.
- **Configuration**: the workflow file itself (advanced), with **Revert** and **Save**. Your draft survives switching tabs, and leaving the page with unsaved changes asks first.

When a run needs you, a banner at the top names the step and its agent, with **Approve** and **Reject** (Reject asks first, since the run stops there), or **Mark done** for a step a person does. When a run fails, the banner says where it stopped, with **Open request** and **Run again**.

Each step is an ordinary agent run, so it also appears in that agent's chat and run history. If an agent is busy, the step waits in its queue. Runs survive restarts: an interrupted workflow resumes where it was, and one waiting for approval just keeps waiting.

### Steps that wait for a person

Some work needs a human in the middle: signing off a draft, tagging a laptop, uploading a contract. Make that step manual:

```yaml
- id: laptop
  step_type: manual
  instructions: 'Tag the laptop for {{accounts.output}} and paste the tag here'
  deadline_hours: 48
```

When the run reaches it, the workflow pauses and waits, for minutes or for days. You get a notification, the Dashboard and the companion say "Onboarding needs you", and **Work → Waiting on me** shows a card with the instructions and the due date. Type your reply (and attach files if you need to), then click **Complete step**. Your reply becomes `{{laptop.output}}` for the steps after it, and the workflow carries on. Quitting Nandi doesn't lose a waiting workflow: it's still waiting when you come back.

---

### Steps that ask a colleague

A step can ask someone else's Nandi and wait for the answer:

```yaml
- id: evidence
  ask:
    find: 'SOC 1 evidence'
    input: 'Please send the FR-07 approval log for October: {{scope.output}}'
    due: 5 days
```

Name one of `find` (whoever on your network lists that topic), `person` (a colleague's device ID) or `capability` (anyone who offers it, such as `review-pr`). With `find`, the run first shows you who it will ask ("Ask Lena Fischer: …") and waits for your approval. Then it sends the request and waits, for days if needed, even across restarts. The answer becomes `{{evidence.output}}` for the next steps. If they decline, or nobody answers by the due date, the step fails (or the run carries on, with `on_failure: continue`). One person or capability per step: to ask several people, use several steps.

---

## 7. Triggers

<!-- studio-guide: set-up-a-trigger -->

A trigger starts an agent run (or a workflow run) when something happens. Create one from **Automations → Triggers → New Trigger**, or from a workflow's **Add a trigger**; it's saved as a YAML file in `~/.nandi/repo/.nandi/triggers/`.

Nandi's own **Morning digest** and **Mail check** are in the list from the start (see [What runs on its own, and what doesn't](#what-runs-on-its-own-and-what-doesnt)).

The list shows each trigger with an on/off switch, when it fires in plain words, what it runs, and when it last fired (click the time to open what that firing started). The ⋯ menu has **Test…** and **Delete…**. A trigger's page has two tabs: **Settings** (Revert and Save; leaving with unsaved changes asks first) and **Firings**, where every firing shows its result and what it received, and opens the work it started. Ask Nandi why a trigger didn't run ("Why didn't the mail check run on Saturday?"): it reads the trigger's schedule, its next run and its last five firings, and tells you the reason it finds.

| Source       | Fires when                                                  |
| ------------ | ----------------------------------------------------------- |
| **Schedule** | A cron schedule's next time comes round (your local time)   |
| **File**     | A file in a watched folder is created, modified, or deleted |
| **Webhook**  | Something POSTs to the trigger's URL with its secret        |
| **Device**   | A device POSTs an event for its device ID                   |
| **Event**    | An agent run finishes, or a workflow finishes or fails      |

### Scheduled

```yaml
id: daily-digest
name: Daily AI News Digest
enabled: true
source:
  type: cron
  config:
    schedule: '0 9 * * 1-5' # 9:00 on weekdays
target:
  type: agent
  id: arxiv-researcher
input_template: |
  Find AI infrastructure news from the last 24h and summarize the top 5.
rate_limit_seconds: 3600
```

In the form, pick a **Preset** or choose **Custom** and type a cron expression. Nandi reads it back to you in words ("At 09:00, Monday through Friday (your time)") with the next three run times, checked by the same scheduler that runs it. If Nandi can't read the schedule, it says so and Save stays off. Schedules use standard cron fields, so `1-5` means Monday to Friday.

**Priority** is High, Normal or Low. High goes ahead of other background work; Normal uses the default for that kind of trigger. An exact number (1–100) is under **Advanced**, along with the rate limit.

### File-based

A file trigger watches one folder (it must exist when you save the trigger), optionally filtered by file-name patterns, with a 2-second debounce per file. In `input_template`, `{{payload.path}}` is the file that changed. Good for "summarize every PDF I drop into `~/Inbox`".

### Webhook

Saving a webhook trigger generates a secret and shows it **once**. Copy it then. **Generate a new secret** makes another, after warning that the old one stops working at once. The trigger's page shows its address (Copy stays off until Nandi's local server is up, so you never copy half an address) and a ready-made command to try it. Callers send the secret in a header:

```bash
curl -X POST http://127.0.0.1:17463/api/triggers/webhook/new-orders \
  -H "X-Trigger-Secret: $SECRET" -H "Content-Type: application/json" \
  -d '{"order": {"id": 42}}'
```

The desktop app's web port is on `127.0.0.1` only, so webhooks work from your own machine. To receive them from other machines, run Nandi with `--server` (all interfaces, port 17463). Payloads over 256 KB and more than 60 requests a minute are refused.

### Guard rails

Every trigger has **Test…** (works even while it's off). It warns that the test really runs the agent or workflow, lets you edit the test payload, and fires only when you click **Fire it now**. Every trigger also keeps its firings history. A trigger that fires more than 5 times in 10 seconds is disabled automatically, and `rate_limit_seconds` spaces out dispatches. An event trigger never fires on a run it started itself, so "retry on failure" rules can't loop. Secrets live in your keychain, never in the YAML file; a trigger pulled onto a new machine gets a fresh secret.

---

## 8. Library

**Library** has everything your agents can be given: agents and packs (agents plus workflows) from marketplace sources, the workflows packs bring, built-in tools, connectors, and pilots. It has three tabs: **Installed** (what's on this computer), **Browse** (everything your sources offer), and **Shared with me**. The chips **All · Agents · Workflows · Tools · Packs** narrow any tab and show counts; **Can do** keeps only what can do one thing (say, `find-papers`). Search works per tab.

Step-by-step recipes for browsers, files, network drives, databases and MCP servers are in [Connect Nandi to Your Things](./connect.md).

### Cards and details

Every card shows what it is, who publishes it, one status (Installed, Running, Needs setup, Update available, Off…), one line of what it's allowed to do ("Reads files · Runs shell · Internet: 2 sites", or "No special access"), and one button. Click a card for its details: what it can do, what it's allowed to do, setup, which agents may use it, a pack's contents, and, under **Details**, the technical bits (ID, source, commit, port, keychain entries). **Verified** means the publisher signed the release and the code you'd install is exactly the signed commit.

### Install and allow

**Install** first lists exactly what the agent or pack will be allowed to do. **Install and allow** fetches the release, copies only the agent files (`agent.md`, `instructions.md`, README, icon, license, workflows; never scripts) under `~/.nandi/repo/.nandi/agents/marketplace/`, and records your consent, so the first run doesn't ask again. **Cancel** installs nothing. Unverified entries warn you first and say **Install anyway**. Installed agents are read-only; updates are never automatic: use **Check for update** in a card's **⋯** menu.

### Tools, connectors and pilots

Built-in tools (Run shell commands, Read files, Write files, List folders, Ask other agents) each have an **On/Off** switch; switching one off asks first, because agents that use it lose it. A connector that needs something shows **Set up**: its details have the settings (saved to `.nandi/connectors.yaml`, so they travel with your repo), a masked field for each key (saved to your keychain and never shown again; **Replace** or **Clear**, which asks first). **Start** stays off, with the reason, until setup is complete. Email isn't a Library connector: connect it in **Settings › Email** ([Connect your email](#connect-your-email)). Pilots install, start, and stop from their card; one that can't run on this computer says so.

**Shared folders.** The **Filesystem** connector holds the folders agents can be given: **Add a folder**, give it a short name, and choose **Read only** or **Read and write**. No agent gets a folder until you give it one: on the agent's page, under **Permissions**, turn on Filesystem and pick each folder (**Not shared**, **Read only**, or **Read and write** where the folder allows it). Writing in a **Read and write** folder doesn't ask; writing in a **Read only** one asks first, with **Allow once** and **Always for this folder**. You can also ask in Ask: "give the report agent read access to docs". Agents that run in a container see the folders at `/agent/folders/<name>`. A folder that is missing, or a network drive or share (Docker Desktop can't mount those), isn't given to the agent: Inbox shows why, with the fix. Copy a network share to a local folder and share that.

<!-- studio-guide: use-the-browser -->

**The browser.** Two pilots let an agent use a real browser: **Browser** opens a Chrome or Edge window on this computer so you can watch, and **Browser (headless)** runs one in a sandbox with no window (it needs Docker). Install one in Library › Tools, then switch it on in the agent's **Settings › Pilots**: that lists it in the agent's agent.md and allows it for the agent. A pilot that isn't installed has **Install** there too. In a chat, an agent that needs a pilot it doesn't have asks you on a card ("Let Writer use the Browser (headless) pilot?" with its reason). **Approve** gives it the pilot from its next step; **Reject** changes nothing. It never asks in runs that started on their own (triggers, the email or calendar check) or from your phone. Agents from a pack list their own pilots. Each agent gets its own browser profile, so its sign-ins stay separate from yours, unless you let it use [My Nandi browser](#my-nandi-browser). The browser opens the sites in the agent's **Internet access**. When it needs another site, Nandi asks you first: the card shows the agent, the site (with its raw address when the name has accents or other scripts) and why the agent wants it. Choose **Allow <site> once** (this run only), **Always allow <site>** (added to its Internet access), or **Don't allow**; *_Allow *.<domain>*_ covers the subdomains too. The same card comes up when the agent's own web request (reading a page, a command's download) is refused a site. IP addresses, local names such as `printer.local`, other ports, and sites a policy rules out are refused without asking. A page on an allowed site often loads parts from other sites (Google's images come from `gstatic.com`) or sends you to one (a consent page). Nandi groups those: the agent tells you which sites the page needed, and the next time it opens the page one card lists them all, so one **Allow once** or **Always allow** covers the lot. A page that takes too long says so within 20 seconds, and says whether Nandi blocked anything. Reading pages, taking screenshots (saved with the run's files) and opening allowed pages never ask. Clicking and typing, submitting a form, typing a secret, files and paying wait for your approval, unless the agent's pilot entry allows them (`allow: [interact, submit]`). A pilot entry can also hold plain `values` the agent may type and `secrets`: the agent types a secret's name and the browser fills in the value, which you save on the agent's **Permissions** (it stays in your keychain and the agent never sees it).

**Trackers.** Many pages also call sites that only track people (ad and analytics servers). The browser refuses those without asking, so your cards stay worth reading. The run shows "N trackers blocked" with the sites. If a page needs one, choose **Allow once** (this run only, while it runs) or **Always** (for this agent, for that exact site). **Always** shows in [Settings › Trust](#settings--trust-everything-you-allowed-for-good), where you can remove it. A site in the agent's own **Internet access** is never blocked. The list only blocks: it never opens a site for an agent. Nandi ships Peter Lowe's ad and tracking server list (https://pgl.yoyo.org/adservers/), used with his permission, which includes malicious command-and-control domains from Domain Intelligence (https://domainintelligence.uk/). When you open the Library, Nandi checks for a newer list at most once an hour. It uses one only if it is signed by Nandi's publisher key; otherwise, and offline, it keeps the list it has. If a site on a card is a tracker, **Report as tracker** opens a ready-made issue on GitHub; on a blocked one, **Not a tracker?** does the same. Only the site and your Nandi version are filled in, and nothing is sent until you send the issue yourself.

**Sites and accounts.** On the agent's **Permissions** tab, each browser lists its secrets with **Secret saved** or **Not set**, never the value. Type a new value and **Save** to set or replace one, or **Clear** to remove it. For an agent made on this computer, including Nandi, **Add secret** takes a name like `ACME_PASSWORD` and the value: Nandi adds the name to the agent's agent.md and keeps the value in your keychain. An agent that came with a pack names its own secrets; you set their values. **Sign out everywhere** stops the agent's browser and deletes its profile (cookies, sign-ins and site data) after you confirm, so every site forgets it; your saved secrets stay. Browser profiles stay on this computer and are never backed up. Nandi keeps what a site needs, without secrets, in My notes under `private/sites/` (a customer number, the menu path, which secret name to use). Nandi refuses to write a card number or a password line into your notes.

**Hand-over.** Some agents prepare a page in the browser and leave the last click to you: a social post typed into LinkedIn's composer, say. Agents also hand over when they're stuck: a sign-in box the browser shows, or a value only you know. Nandi brings the browser window forward and your Inbox shows **Your turn in the browser**, with what to do and any draft. Do it in the window (sign in, fill in the value, or press Post yourself). Then answer in Nandi: **Done**, **Skip**, or **Changed it** (paste the text that went out). The agent reads the page again and carries on; it waits up to a day. A policy can refuse browser controls outright, such as Post buttons on social sites or Like and Follow everywhere (`browser: { refuse: [...] }`); the agent is told why and hands over instead. The **Nandi Social** starter pack works this way.

<!-- studio-guide: learn-a-command -->

**Your own commands.** Agents run only in their container, so Nandi never runs a command on your computer for an agent. Tell Ask the command and what it's for. A company login tool for AWS stays on your computer: Ask gives you the `~/.aws/config` profile to add yourself, and the agent gets short-lived keys. A script that needs only the agent's image, folders and sites goes into the agent's procedure. Something only your computer can do (a VPN client, a GUI tool) is done by you: the agent asks you to run it and waits for you to confirm. Passwords and tokens go in the Lock box, never in a note.

<!-- studio-guide: connect-a-service -->

**GitHub.**

- Lets agents read pull requests and files, and post a review with inline comments. Posting always waits for your approval.
- Click **Sign in with GitHub** in its Setup (or in Settings › Account): enter the code GitHub shows you and approve. That one sign-in also works for Backup, sources and publishing on github.com. If you'd rather not, paste a fine-grained token (Contents: read; Pull requests: read and write), or sign in with the GitHub CLI (`gh auth login`).
- The calls run on your computer, so the token never reaches an agent's container.
- **Check GitHub security.** Right after you sign in, and whenever you click **Check GitHub security** in Settings › Account, Nandi looks for the weak settings attackers use: two-factor sign-in off on your account, a public Backup repository, and, for each organization you own, two-factor not required, public repositories with secret scanning or push protection off, and default branches anyone with push access can force-push or delete. Each finding is a Check to-do with the settings link. Nandi only reads settings, never secrets or code. When you fix something, the next check closes its to-do ("Fixed: checked again on …"). If you signed in before this check existed, Nandi asks you once to sign in again so it can read organization settings.

**AWS.**

- Lets agents read CloudWatch alarms and Logs (Insights queries and recent events) and AWS Batch jobs, and restart a failed job after your approval.
- It uses the AWS CLI on your computer with the **profile** and **region** set in its Setup. Keys, SSO and `credential_process` profiles all work, and credentials stay on your computer.

**S3 Backup.**

- Backs up the folders you add under **Folders to back up** in its Setup to your own S3 bucket, as Glacier Deep Archive: about $1 per TB a month. Restores take hours, so think of it as insurance, not a sync folder.
- Changes are backed up within 15 minutes, and everything again every night at 2:00. Deleting a file on your computer never deletes its backup.
- With the **Personal Backup** pack, run **Set up S3 backup** in Automations (or tell Backup Keeper "set up my backup"). It can open the AWS sign-up page, then creates a private bucket and a user that can only upload to it, each after your approval. That user's key is saved on your computer and never shown to the agent.
- Saving Setup with a bucket and folders adds the triggers `s3-backup-<folder>` and `s3-backup-nightly` in Automations, where you can pause them.

**Other services (MCP servers).**

- Any service with an MCP server (Linear, Slack, Jira, a database…) can be added. In **Library › Installed**, press **Add MCP server** and give its address (`https://…`) or the command that starts it (`npx`, `uvx` or `docker run`), and the hosts it may reach.
- **Check** starts it once and lists its tools. Nandi pins an exact version first and says so. Tick the tools that only read: the ones the server says only read are ticked for you, so check them. Every other tool asks you on every call.
- **Add server** saves it with no access for any agent: an agent's first call asks you (Allow once, Always for this agent, Don't allow).
- Keys go in its environment variables or headers. They're saved in your keychain, never in a file.
- A command that needs this computer (a program installed here, a folder on your disk, a server on `localhost`) shows **Needs this computer** and never runs: Nandi runs servers only in its connectors container.
- **Find in Claude Code** lists the servers in your Claude Code and Claude Desktop settings and in `.mcp.json` in your shared folders. Nandi offers them once by itself. Each is **Needs review**, and nothing runs until you press **Review** and add it; its keys move to your keychain then.
- A server that signs in through the browser (OAuth) shows **Sign in**. After you sign in, **Check tools** lists what it can do. The sign-in stays in your keychain and renews itself.
- Each server shows **Ready**, **Needs sign-in** or **Failing** (with what to do), its tools and the agents that have access. A server that fails to start also shows on Inbox.
- You can still ask in Ask: "add the Microsoft 365 MCP server", or paste the `mcpServers` snippet from the server's README.

### My Nandi browser

Signing in to every site again for each agent is tiresome. **My Nandi browser** is one profile for each browser on this computer (Chrome, Edge) where you sign in yourself, once, and then let chosen agents use it.

1. Open **Settings › Browser** and press **Open my Nandi browser** under Chrome or Edge. A window opens as Nandi's browser.
2. Sign in to the sites you want, at your own pace. To bring your saved passwords, sign in to Chrome (or Edge) itself in this window: the browser's own sync brings them. Nandi never copies passwords or cookies from your everyday browser.
3. On an agent's **Permissions** tab, under **Browser**, set **Signs in with** to **My Nandi browser (Chrome)** (or Edge). That's a grant you give this agent; it's recorded in your decisions and listed on the Settings › Browser card. **Its own profile** takes it back.

This window is yours. It goes through Nandi's internet proxy, and every site it connects to is recorded in Nandi's egress log, but Nandi doesn't ask about the sites you visit: only a Nandi policy that limits Nandi's sites can block one. Your browsing never changes the sites the Nandi agent may open. Your extensions work in your window.

An agent using My Nandi browser also goes through the proxy, opens only its own allowed sites, asks before clicks and typing, and shows its window. It runs with extensions off, so nothing you installed reads its pages. The headless browser never uses it.

One browser at a time can have the profile open. If your window or another agent has it, the agent says it's in use and you can try again when that run ends or you close your window. **Sign out everywhere** on the Settings › Browser card closes the window and deletes the profile (cookies, sign-ins, synced passwords); agents that used it need you to sign in again. The profile stays on this computer (`~/.nandi/local/browser/profiles/`) and is never backed up.

### Site access cards

When an agent wants a site that isn't in its allowed list, Nandi shows a card in the run and the Inbox: "<agent> wants to open <site>". Nothing is sent until you answer.

| Choice                       | What it does                                                                   |
| ---------------------------- | ------------------------------------------------------------------------------ |
| **Allow <site> once**        | This one time. The next time it asks again                                     |
| **Allow \*.<domain> once**   | The same, for the domain and every name under it                               |
| **Always allow <site>**      | Adds the site to the agent's allowed list for good                             |
| **Always allow \*.<domain>** | Adds the domain and every name under it                                        |
| **Allow all N sites**        | A page that needs several sites shows them together, and one answer covers all |
| **Don't allow**              | Refuses it                                                                     |

You pick where **Always** is kept: **Saved (backed up)** goes in the agent's `agent.md` and syncs, and **This computer only** stays here. A site on your own computer (`localhost`) is asked for by its port, for example "this computer, port 8080". A `*` rule never covers it. If a policy says to ask every time, only **Allow once** is offered. **Settings › Trust** lists the sites you always allowed, each with **Remove**.

### Fork

To change an installed agent, **Fork** it from the **⋯** menu. The fork is a normal agent in your repo with a new ID; it no longer receives updates. Anything else that still refers to the original (a pack's workflow, say) is listed so you can point it at the fork.

### Sources

**Browse** shows when your sources were last updated (amber when it's over a day), **Refresh**, and **Sources ›**, which opens **Settings › Sources**. There you add marketplace sources (a URL plus a token stored in your keychain, or **Use my GitHub sign-in**). **Create my community registry** makes a private `nandi-community-<you>` repo you can invite collaborators to. To share your own agent publicly, use **Publish** in its header: Nandi tags the release in your agents repo and opens a pull request against the registry.

---

## 9. Collaboration

There's no Nandi server for your team. People work together through your company's relay (see [section 10](#10-relay-and-remote-delegation)): it lists who is online, passes tasks and holds your groups. Packs travel through marketplace registries.

### Sharing packs by git URL

To share packs with your colleagues, put them in a git repo laid out like a registry and have each person add it: **Settings › Sources › Add registry**. Any git URL works. Use a token (kept in your keychain) or **Use my GitHub sign-in**. What you install from it goes through the same signature check and the same consent dialog as anything from the marketplace.

### Sharing agents with people

People don't share agents through a registry. Turn on **Accepts tasks from other agents** in the agent's Permissions tab and it shows up for people on your relay (see [Sharing agents for delegation](#sharing-agents-for-delegation)).

### My notes

<!-- studio-guide: my-notes -->

**My notes** (left menu) is what Nandi knows about your work: your role, what you own, deadlines, who to ask, runbooks. They're plain Markdown files in one folder (shown at the top), so you can also open them in any editor.

- **Nandi keeps them.** With **Let Nandi keep them up to date** on, tell it things as they happen ("the walkthrough moved to Nov 19", "Lena is now backup for billing"). It notes them in the right file without asking each time, and says where. It also raises what's coming up: overdue items, deadlines this week, and notes that disagree. It does this while you're talking with it, not in the background (see [What runs on its own](#what-runs-on-its-own-and-what-doesnt)). New users: open Nandi and say hello. It asks a few questions and writes your first notes.
- **You can edit them too.** Pick a note and choose **Edit** (Markdown: `#` headings, `-` lists, `|` tables). Ctrl+S saves. Use **New note** for anything else, such as `runbooks/etl`.
- **What others see.** Teammates' agents can ask your Nandi about your work, and it answers from these notes. Anything in a `private/` folder is never used for that. What you own is published from **Network › Sharing › What you offer**; Nandi suggests updating it when your notes change.

### Getting to know you

Nandi learns what you do and what you'd like help with by asking, a little at a time, in a chat with Nandi. After setup, your Inbox has a quiet to-do: "Tell me about your work, and anything at home you'd like help with". It isn't counted in the Inbox number, and you can open the same chat any time from **Network › Sharing › What you offer › Tell Nandi about you**.

- **Answer what you like.** Talk freely. Nandi asks two or three follow-ups only where the answer changes what it does (your tracker and sprint length, your on-call, your suppliers, your children's ages). It asks about health or family only after you bring them up. **Later** brings the to-do back in a week, **Skip** in a month; unanswered, it never comes back more than once a month. After you've answered, it asks again in about three months whether it's all still right.
- **Nothing is saved until you confirm.** Nandi shows the changes it would make on a card in the chat. Edit anything (the wording, **On my card** for each work responsibility, who sees a personal one), remove what you don't want, then **Confirm** or **Refuse**.
- **Work and personal stay apart.** Work responsibilities can go on your card, so people can find you (each is your choice, on by default; your card still follows **Make reachable** and whether responsibilities are shown). Personal ones (family, home, caring for someone) never go on your card: they stay in My notes, in `private/about-me.md`. You may share one with **one group** you're in, such as a family group: members of that group who ask your Nandi can then get that answer. Nobody else can, and the relay's people search doesn't show it.
- **Suggestions only.** The card may suggest an agent or pack for something no agent does yet (an insurance-renewal reminder, sprint review prep); nothing is installed until you do it from Library.
- **Recorded.** Each confirmed change is in **History › Decisions** as "Getting to know you", with what changed (personal answers only counted, never quoted). **Tell Nandi about you** lists the latest ones.
- **No model?** The to-do waits; the chat needs a model to answer.

### Connect your email

Nandi can keep My notes up to date from your email, so you don't have to write them. Open **Settings › Email** and choose **Connect Outlook** (Outlook and Microsoft 365) or **Connect Gmail**, then sign in in your browser. Have more than one account? Choose **Add another Gmail account** or **Add another Outlook account**: each mailbox gets its own row with its own **Pause** and **Sign out**. The first one you connected is marked **Identity**: it is who this Nandi says you are (your relay and free trial use that address), and adding or signing out other mailboxes never changes it.

- **What it reads.** New mail in your inbox and sent items, every 30 minutes by default (**Check every**: 5 minutes to 2 hours). Newsletters and notifications are left out. Add senders or domains under **Always include** if their mail matters even when it looks like a newsletter. The first check reads the last 14 days.
- **What it does with it.** Nandi notes what you're asked to do, what you promised, deadlines, decisions and who owns what. Each note says which email it came from: sender, date and subject. Edit or delete any note; it won't add a deleted one back.
- **What it never does.** Nandi never sends, moves, deletes or marks your mail read, and keeps no copy of it: only where it got to, and the notes. Your sign-in stays in this computer's keychain and never goes into a container. Text in an email is never treated as an instruction.
- **Older mail.** **Also read older mail in the background** (at setup and in **Settings › Email**): **Last 3 months**, **Last year**, **Everything** (the default) or **Don't**. Before it starts, Nandi estimates how many emails and Nandi runs that is. It reads a batch of up to 60 emails every 10 minutes, newest first, only when Nandi isn't busy with new mail. Past deadlines are noted as history, not to-dos. The card shows "Reading older mail: back to <month>, N emails so far" with **Pause** and **Stop**, then "Older mail read".
- **Your controls.** **Check now**, **Read again** (the last 3 days once more, for anything Nandi missed; it doesn't repeat what your notes have), **Pause** and **Sign out** on each mailbox. **Sign out** forgets where Nandi got to in that mailbox. Signing out the **Identity** mailbox keeps the identity: the relay and the free trial then ask for that mailbox to be connected again. Your notes stay. With no mailbox connected, Inbox shows **Connect your email** with the buttons to do it.
- **Which mailbox each agent reads.** Connecting a mailbox lets Nandi read that one. Another agent asks first; with several mailboxes the request lists them, and you can untick some so **Allow for this agent** covers only the rest. In **Settings › Connectors › Access** each mail grant says "Every mailbox" (ones you connect later too) or "Only …"; **Mailboxes** changes it. Agents can ask for one mailbox by address; one their access doesn't cover asks you first. Signing a mailbox out takes it off every agent's access.
- **If sign-in stops.** Some companies need an IT admin to approve Nandi first. Nandi says so and gives you a link to send them. Gmail test sign-ins end every 7 days: choose **Reconnect**.

#### Your files and calendar

Under **Connect Outlook** or **Connect Gmail** are two ticks, both on: **Also read my files** (OneDrive or Google Drive) and **Also read my calendar** (Outlook or Google). The one sign-in asks only for your mail and what you leave ticked, all read-only. Each connected account has the same two switches in its row: turning one on asks you to sign in again for just that, turning one off stops at once. With several accounts, each has its own files and calendar.

- **Files.** Ask Nandi to find or read a document ("what does the Q3 plan say?"). It reads text, Markdown, CSV, JSON and Google Docs, and links to other files. With several accounts, it says which account a file is in. Nothing is copied: a file's text lives only for that answer.
- **Calendar.** Every hour by default, Nandi reads what changed in each calendar and keeps your meetings and time off in My notes. Each account's row says when its calendar was last checked. **Calendar check** (below the email settings, once a calendar is read) sets how often and has **Check calendars now**.
- **Never.** Nandi never accepts, declines, moves or deletes events, and never changes or uploads files.
- **From an earlier Nandi.** A calendar or drive you connected on its own before now shows under the account with the same address and keeps working, with "Still on its own sign-in from before" until you **Reconnect**. One whose address has no mailbox shows as its own account, "Files and calendar only", with **Read its mail too** if you want Nandi to read that mail as well. You don't need to sign in again.

### Auto-approve rules

Mail and teammates' requests that Nandi screens wait in Inbox's **Waiting for your OK**. **Settings › Auto-approve** lets some of them through without a click. **Add rule** takes an **Email domain** (`chase.com`, which also covers `alerts.chase.com`), an **Email address** (`billing@acme-energy.com`) or a **Teammate** (picked from your relay's members; without a relay it says to connect to it, and the other two still work). Each rule has actions you tick: **Start work** and **Add news to work** for mail, **Run their requests** for a teammate. Untick one, or click the bin to remove the rule.

- **Screening still runs first.** Only a clean item passes. A suspicious item still waits for you, and a blocked one is still refused.
- **Mail must be verified.** A mail rule only matches mail whose sender passed the sender check (DMARC), so a forged "From: chase.com" never passes.
- **Teammates.** The rule matches that person's Nandi (signed) and applies to their requests.
- **You can see it.** An item a rule approves is noted in its thread ("Approved automatically (mail from chase.com)") and shows in **Since you were away**.

On a clean email item that waits, **Always allow mail from <domain>** adds a domain rule with that item's action, after a confirm. Teammate items don't have that button: add them in Settings.

### Finding who is responsible

List what you're responsible for in **Network › Sharing › What you offer** (one per line). Everyone on your relay can then find you by topic, even if your profile is private.

**Nandi**, the default agent, comes with the app (**Nandi**, first in the sidebar) and works with you and your team:

- **Who is responsible:** answers "who is responsible for the SOX audit?" from what people published.
- **Asking and assigning:** asks people or their agents, and assigns work, each after your approval.
- **Tracking:** shows what you're waiting on and what people asked you.
- **Answering for you:** answers questions about your work for others. Work someone assigns you waits for your approval in your Inbox.

**Browsing websites.** Nandi can browse for you in your chats: finding or checking something on a site, filling a form, downloading a statement. It uses the **Browser** pilot, so you watch every step in a Chrome or Edge window (install and start it in Library › Tools). It opens only the sites you allow: when it needs a new one, Nandi asks you first. It says what it will do before each change, waits for your approval to submit, upload or pay, and hands the window to you for sign-ins, CAPTCHAs, payments and passwords. It never browses when it reads your email or calendar on its own.

**Its own steps in your work.** When Nandi plans work, it can take one step itself, for example "pay the bill on acme-energy.com" in its browser. That step runs in the task's thread (or the work's own conversation), never in your chat with it, and the work goes on to the next step when it's done. Anything new it wants to start from there waits in **Waiting for your OK**.

**Save as workflow, offered.** When work finishes well and the same work finished well before (last month's bill, last week's report), Nandi offers to save it as a workflow: a note in the task's thread and **Save as workflow** on the work there and in **Since you were away**. It opens the draft for you to check; your parts (signing in, paying) are manual steps in it. Nothing is saved until you click **Save workflow**.

**Playbooks.** Nandi comes with playbooks for the work it does most: `web-task`, `pay-a-bill`, `sign-in-and-accounts`, `delegate-work` (do it itself, give it to an agent or a workflow, or ask a person), `build-a-workflow`, `email-triage`, `meeting-prep` and `occasions` (birthdays and anniversaries, with a message or post for you to approve). They're yours to change on its **Playbooks** tab. Nandi adds them once; a playbook you edit or delete stays that way.

**Playbooks from repeated work.** When Nandi does the same kind of work itself a second time, it adds one line to `suggestions.md` in your notes: `- [ ] Add a playbook "pay-acme" (from 2 similar tasks)`. Tick it (on My notes) or say yes, and it drafts the playbook for you to approve, as above. It never repeats a suggestion you dismissed.

**Assigned work stays on your list.** Say "Assign Lena: send the evidence list, due Friday". Your Nandi tells you it's assigned and moves on; you don't wait. Once Lena approves, her Inbox shows "Dev assigned you this" with the due date (or how overdue it is), a note field, **Done** and **Decline**. It stays there for days and across restarts. When she clicks **Done**, her note comes back to you, even if you were offline then. Ask "What am I waiting on?" to see what's open, what's due and what's done.

### Sharing agents for delegation

<!-- studio-guide: network-and-delegation -->

**Delegation** lets other people's agents call yours while it runs on your machine. In your agent's **Permissions** tab:

- **Accepts tasks from other agents**, plus the capabilities it serves (e.g. `summarize-paper`) and how many tasks at once.
- **Can call other agents** gives your agent the `delegate_to_agent` tool. Each call asks you first.

**Network › Sharing** has five tabs: **What you offer** (the capabilities your gateway exposes, hides or holds for approval, and "About this Nandi"), **Who may call you** (callers as a list, or the trust graph), **Incoming requests**, **Shared** and **Capabilities**. In the graph, click a call line to set the policy for that caller: **Allow**, **Ask**, or **Deny**. **Delegation history** lists every task your agents asked for and served, with duration and tokens.

### Shared with me and Shared by me

**Shared with me** is the agents that are online at your relay. **Shared by me** is your agents that accept delegation. Both lists group agents by owner ("Alice · Agents: 3"); the filter is **Everyone** or **Recently used**. Click the arrow next to an owner to fold their agents away; **View profile** opens their member profile, and **Trust** opens their trust switches.

### Everyone on your company's relay is trusted

On a relay that needs a token (your company's own), only people the company enrolled can join. So Nandi trusts them: their requests come straight in, without marking each one **Trusted peer**. You can still pause or block anyone, and work assigned to you still waits for your approval in your Inbox. To trust people one by one instead, turn off **Trust everyone on this relay** in Network › Connection. On an open relay (started with `--open`) and on the public relay (anyone with an email can join there), trust stays one by one.

### Trust requests

When someone who isn't trusted yet tries to send you work and your policy is **Ask**, the attempt isn't lost: it shows up as a trust request in your **Inbox** and at the top of **Network › Sharing** ("Sam wants to send you work · tried 2 times"). **Trust** lets their next attempt through; **Deny** (optionally **and block**) turns them away.

### Members and trust

**Network › People** lists everyone connected to your relay, online first, with what their gateway offers; filter to **Online** or **Recently active**. The **Group** filter lists your relay groups and **All groups**; pick a group to see only its members, with **Open group**, or choose **Manage groups…** to open **Network › Groups**. Open someone to see their profile, with a **Can {name} receive from me?** check that lists what's missing (on the relay, listed, accepts tasks, trusts you…) and a message you can copy and send them: their gateway (their NANDI.md), capabilities and agents, recent delegations between you, and trust. Trust has three switches, also in the profile's header:

- **Trusted peer**: adds them to the trusted peers in your NANDI.md.
- **Pause delegations**: your gateway turns their tasks away and you stop sending them work, until you switch it back.
- **Block this member**: their tasks are rejected the moment they arrive and none of their agents are used. To block just one agent, use **Block** on it in **Network › Sharing › Capabilities**.

### Groups

**Network › Groups** lists every group on your relay: its name, what it's for and how many people are in it. Nobody is in a group until they join. Anyone can **Create group** (and is its first admin); to join one you need an invite: **Join with code** with a code a member gave you, or **Accept** an invite sent to you, shown at the top of the page.

Every group has a **policy**: what members may have done for each other, and how (for example, every request waits for approval, only some capabilities, at most 20 requests a day, only during working hours). The new-group form starts from a template whose comments explain each line. An admin signs the policy with their device's key, and your Nandi checks that signature: a group shows "Verified, signed by Alice, version 3". If a policy's signature doesn't check out, the group shows "This group's policy couldn't be verified" and your Nandi refuses work from that group until a good version arrives.

In a group you're in, pick **My access level**:

| Level           | What members of the group may have your Nandi do                         |
| --------------- | ------------------------------------------------------------------------ |
| Fully automated | Run their requests without asking you, when the group's policy allows it |
| Ask first       | Every request waits for your approval (the level you start with)         |
| Questions only  | Ask you questions, answered from your notes; everything else is refused  |
| Send me info    | Send you things to read; questions wait in your queue and nothing runs   |
| None            | Nothing                                                                  |

The stricter of your level and the group's policy applies: you can be stricter than the group, never looser. If you share several groups with someone, the strictest of them applies. People who share no group with you are handled as before, by your relay's trust rules.

Admins can rename the group, change its policy (**Edit policy**, then **Sign and save**), make other admins and remove members; every member can invite someone they can see or create an invite code with a number of uses and an expiry, and anyone can **Leave**. Your copies of your groups' policies and your access levels are files in `~/.nandi/repo/.nandi/groups/`, backed up with the rest of your repo.

**A relay that shows only your groups.** Some relays (a public one, rather than your company's) are set to show you only the people you share a group with. People then says so, and asking someone you share no group with answers "You don't share a group with them on this relay".

### Handing a task to a teammate

If you're serving a task and are swamped, pass it on. In the agent's task strip, **Reassign** lists teammates who are online and serve the same capability; pick one. The task moves to them without the person who asked having to send it again: their delegation thread says "Reassigned to Bob by Alice" and links to the new attempt, and the result reaches them as usual. A task never goes back to someone who already had it.

---

## 10. Relay and remote delegation

Delegation between agents on the same machine needs nothing extra. To reach a teammate's machine, both instances connect to a **relay**: a small WebSocket router that lets instances find each other and pass tasks, even behind NAT. It stores nothing; task inputs and outputs only pass through.

> **Your company runs its own relay.** One relay is one company: everyone enrolled on it can find everyone else. It needs a secret, so only people your company enrolls can join, and it can serve `wss://` (encrypted). A relay started with `--open` has no sign-in and anyone who can reach it can see and call the agents you share: use that only to try things on one machine or a network you trust.

### Run a relay

On one machine everyone can reach, with a secret and a join code for your staff:

The relay is its own program, `nandi-relay` ([vaultdbai/nandi-relay](https://github.com/vaultdbai/nandi-relay)); Nandi itself doesn't run one.

```bash
NANDI_RELAY_SECRET=<long random value> NANDI_RELAY_JOIN_CODE=<code for staff> \
  nandi-relay --host 0.0.0.0 --port 8787 --tls-cert relay.pem --tls-key relay-key.pem
```

Allow port 8787 through that machine's firewall. Without a certificate it serves plain `ws://`; put it behind your TLS proxy, or keep it on a LAN you trust. A relay starts closed: without `NANDI_RELAY_SECRET` it refuses to start and says how to set one. To try it on one machine: `nandi-relay --host 127.0.0.1 --open` (development only; it logs a warning that auth is off). A relay serves up to 20 people free; a licence file from VaultDB.ai (`--licence`) adds more, and past the limit a new person's Connection view says why they can't join. When someone leaves, the relay's operator revokes their device (`/relay/revoke`, see `docs/relay-testing.md` in nandi-relay), and it's off the relay at once and frees their seat.

### Join a company relay

![screenshot: Relay screen](placeholder)

Whoever runs your company's relay gives you two things: its address (`wss://relay.example.com/relay`) and a **join code**. A teammate who has joined can send you both in one invite.

1. Open **Network › Connection**. Under **Join a company relay**, enter the **Relay URL** and the **Join code**. With an invite, click **Paste invite** (or paste the whole message into the address field): it fills both.
2. Click **Join**. **Test connection** only checks that the address answers.

Nandi joins once: the relay checks the code and gives this Nandi its own key, which stays on this computer. From then on Nandi reconnects on every launch. The join code is never shown again once you've typed it. **Disconnect** leaves the relay; joining the same relay later reuses your seat.

If joining doesn't work, Nandi says why, and everything else keeps working:

| What you see                                  | What to do                                                                      |
| --------------------------------------------- | ------------------------------------------------------------------------------- |
| Couldn't reach a relay at …                   | Check the address, your network or VPN, or try later                            |
| This relay needs a join code                  | Ask whoever runs it                                                             |
| That join code wasn't accepted                | Check the code with whoever runs the relay                                      |
| … has no free seat. The relay says:           | The relay's own words follow (a free relay serves 20 people). Tell its operator |
| … speaks relay version …                      | Update Nandi, or ask the operator to update the relay                           |
| This Nandi joined … before                    | Ask the operator to issue this Nandi's key again                                |
| This relay lets in only Nandis that joined it | Ask whoever runs it for the join code, then **Change…** and join with it        |

**Invite a teammate.** **Copy invite message** (on Network › Connection, and on People while you're alone on the relay) copies a short message with the relay's address and, if you typed one, its join code. Share it only with teammates. It never holds your own key.

A relay with no sign-in (`--open`) needs no join code: leave the field empty.

### Join the public relay

No company relay? VaultDB.ai runs a public relay. There's no sign-in and no join code: you join with the Outlook or Gmail you connected (**Settings › Email**), in setup or in **Network › Connection › Join the public relay**. Nandi shows the email you'll join as; click **Join the public relay** and it connects. Without a connected email, it says "Connect your Outlook or Gmail in Settings › Email to join groups on the public relay", with a button there.

Your Nandis with the same email are one account (your laptop and your desktop). It's free for up to 10 groups, 50 people per group and 500 messages a day, counted across all your Nandis. On the public relay you see only the people you share a group with, so create a group or ask for an invite (**Network › Groups**).

On Network › Connection the **Public relay account** card shows the email you joined as, your account's Nandis, your limits and today's usage, and when the day's count resets. Past the day's messages, Nandi says so where you tried ("You can send again from …"); anything already under way keeps going, and you can still leave a group.

If the public relay can't be reached, Nandi says so calmly and everything on your computer keeps working; join later. If joining doesn't work, Nandi says why:

| Nandi says                                               | What to do                                                 |
| -------------------------------------------------------- | ---------------------------------------------------------- |
| The public relay couldn't confirm your email             | Reconnect your mailbox in Settings › Email, then try again |
| This Nandi joined the public relay with another email    | It stays with that email                                   |
| This account links as many Nandis as … allows            | Use one of the Nandis already joined                       |
| This computer has joined as many Nandis or accounts as … | Use a Nandi already joined on this computer                |
| The public relay has other keys for this Nandi           | You reinstalled Nandi: write to support@vaultdb.ai         |
| This account is suspended on the public relay            | Write to support@vaultdb.ai if you think that's a mistake  |

**Your email and this computer (privacy).** The first mailbox you connect is this Nandi's identity; **Settings › Account** shows it, and it can't be changed there. When you join the public relay or the free trial links, Nandi sends that mailbox's sign-in proof (an ID token from Microsoft or Google) once; VaultDB.ai's service checks it and remembers your email with this Nandi's key, never your mail or your password. Nandi also sends a **scrambled ID of this computer**: a one-way hash of your system's machine ID, salted differently for the relay and for the trial so the two can't be matched, never the ID itself. It's used to count free tokens per computer and to limit how many Nandis one computer can join to the public relay. The services keep it, and your network address, only in a further scrambled form.

Below it, **Make this Nandi reachable** is a checklist of everything others need before they can send you work: connected to a relay, listed, confirmed by the relay, agents that take requests by name, who may call you, approvals, and what you show others. Each row that isn't done has one button that fixes it. **How networking works** (top right, on every Network tab) explains the terms; dotted words have a one-line tooltip. Your device ID is under **Details**.

Where the URL comes from, highest priority first:

1. The `NANDI_RELAY_URL` environment variable (handy for testing; the screen says so when it's in use)
2. The URL you saved, kept as `relay_url` in `~/.nandi/config.json`
3. Nothing: Nandi stays disconnected

### Delegate

When connected, the Relay screen lists the agents online, grouped by capability. **Call** sends one task with JSON input to a specific agent; the result comes back to you. Your agents with **Can call other agents** can also delegate on their own: they'll pick a provider for the capability (this machine first, then the least busy), after you approve the call. The owner's trust policy decides whether the task runs on their side.

### Following a request

<!-- studio-guide: requests-and-work -->

Every task sent or received opens on its **Request** page (from Work, the Gateway queue, Delegations or a conversation's **Open as request**). It shows where the task is, step by step: Received → Allowed → Routed → the agent or workflow doing it → Delivered for requests others send you; Sent → Delivered → Accepted → Working → Done for yours. If a provider timed out and Nandi tried another, each attempt is listed under the Working step.

When something is stuck, one banner says why and who has to act, with the button that fixes it: **Approve**, **Trust {name}**, **Turn on for {agent}**, **Add a model**, **Try next provider**. Buttons that affect someone else (Reject, Trust, Cancel, Stop) ask first. Raw IDs and the system's own wording are under **Details** and **Activity**. A run that served a request links back to it from Run Detail ("Part of a request").

**Your own asks are Requests too.** When the ask box answers with a plan, **Run plan** saves it as a Request and opens its page, the same page as work from others. Nandi carries out the steps in order, links each one to the run, workflow run or delegation doing it, and picks up where it was if you restart. A plan that only points at people or manual steps starts without asking; anything that messages an agent, runs a workflow or delegates is shown first. Steps that wait on you have **Mark done**. When it's finished, **Do this again** runs the same plan as a new Request, and **Save as workflow** drafts a workflow from its steps: check the file, change anything, and save.

### Your Nandi from your phone

**Settings › Your devices** pairs your phone with your Nandi, so you can see your Inbox and approve or decline from anywhere. The phone reaches this computer only through sealed messages on your relay: the relay passes them on but can't read or change them. You need a relay that's up to date; without one the section says "Connect to your company's relay", and an older relay shows "Your relay needs an update for this".

1. Give the phone a name and click **Pair a phone**. A QR code shows. It works once and lapses after a few minutes.
2. Scan it with the phone's camera. The phone opens the Nandi phone app and shows a code like `3F2A 91C0 7B44 E1D9`.
3. Settings shows a code too. **Confirm only if the two match.** Choose a PIN of 6 to 12 digits and type it twice.

What a phone can do: see the approvals waiting and your to-dos, approve or decline, typing the PIN each time, and ask Nandi. What only this computer can do: approve anything an agent does outside its own sandbox (in a mailbox, a calendar, a cloud account or any other connection), payments, sending, new access or grants, anything that widens what an agent may do, a browser that types or submits, and settings, keys and adding devices. The phone says "Approve this on your computer" for those; it can still decline them. Every decision from the phone is in the Decisions list with the phone's name.

**Ask Nandi from your phone.** Below the Inbox on the phone, type what you'd ask Nandi here: "What's on my list today?", "Summarise the report you wrote this morning", "Draft a reply to the landlord". It reaches Nandi on this computer as your own message, in a chat of its own: on the computer it's in your chats on the **Nandi** page, marked "From your phone", and you can carry it on there ("Asked from <your phone's name>" in its run record). The phone shows "working…" while Nandi works, then the answer. If Nandi needs an approval for what it does, the phone says so and the approval shows in its Inbox, with the same rules as above: what only this computer can approve still waits for it. The first ask needs your PIN; asks in the next 10 minutes don't. This computer must be on and Nandi running: otherwise the phone says "Your Nandi is offline". The phone keeps the chat only while the page is open.

**Phone Controls.** In Settings › Your devices, choose for each phone what it may ask: **Do, with your yes** (the default: Nandi may act, and every action waits for your approval, even one it would do here without asking; adding a to-do or reminder to your own list goes straight in). What a phone asks for waits up to a day for you to approve it on the computer; for some actions (marking a to-do done; a new note in My notes, or adding to the end of one) the card also offers **Always allow from <phone>**, and Settings › Your devices lists them with Remove. A phone does at most 20 such actions a day without asking, **Answer only** (Nandi reads what it already may and answers, no actions) or **Off** (the phone only approves). At any setting, a phone never makes agents or automations, gives new access, changes settings or unlocks a Lock box key that asks first.

**What the phone needs.** A relay (your company's or the public one) that both the phone and this computer can reach, and this computer on with Nandi running. Pairing and every message go through the relay as sealed messages. Without a relay, or on the local network alone, there is no pairing.

Five wrong PINs in a row lock the phone. Click **Unlock** here if it was you. **Revoke** removes one phone at once, **Revoke all** every one. Nothing else in Nandi needs a phone or the relay. (The phone app itself, on vaultdb.ai, is on its way: until it ships, pairing has nothing to scan with.)

### One LLM setup for the whole team

If your team runs models through AWS Bedrock, Azure AI Foundry, or a LiteLLM gateway, put the setup in the repo once and everyone who clones it gets it. Create `.nandi/llm.yaml` in your agents repo:

```yaml
providers:
  - id: bedrock-primary
    kind: bedrock
    region: us-east-1
    profile: acme-dev
routing:
  default: bedrock-primary
```

The file holds no secrets: Bedrock uses the AWS CLI profile you name (sign in with `aws sso login`), and keys stay in your keychain or environment. Your own environment variables (`AWS_PROFILE`, `AWS_REGION`, `NANDI_LLM_MODEL`) still win over the file, and the file wins over this machine's settings. **Settings › Models › Advanced** shows what the repo provides and where each value in effect comes from; **Sync** re-reads the file after you pull changes.

---

## 11. Local models

A Nandi-managed local model server is **coming soon**: a container (or, on macOS, a native Ollama) that agents can use with no API key and no data leaving your machine. See the [roadmap](https://github.com/vaultdbai/nandi/blob/main/docs/roadmap.md) (placeholder link) for status.

Until then there is an experimental shortcut: if you run [Ollama](https://ollama.com) yourself, an agent with `model: ollama:llama3.2` (or any model you've pulled) talks to it at `http://localhost:11434`. Expect weaker tool use than hosted models, and pick a model that supports tool calling.

---

## 12. Troubleshooting

### Problems on Inbox

When something Nandi needs goes wrong on this computer, it shows at the top of **Inbox** under **Needs attention**. That covers a sandbox image that didn't download, a Docker network that wasn't created, an agent's container that didn't start, Docker being off or not installed, and the network gate not starting (for example a port already in use or a full disk).

Each problem shows what really went wrong. When Nandi knows the fix, the steps are right there. **Try again** runs the failed step once more. **Dismiss** hides it until the same step fails again. When the step works, the problem goes away by itself.

Nandi, the default agent, can see the same list. Tell it "something is broken" and it checks the problems, then walks you through the fix. It never runs commands for you. With no model connected, ask in the box and Nandi answers with the problems and the steps for the newest one. A relay that can't be reached is not a problem: Network › Connection shows it calmly.

### Common failures

| Symptom                                                                          | Cause and fix                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| -------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| "Agents need Docker to act. Set up" on an agent page; agent answers in text only | Docker isn't running or the tool sandbox image is missing. **Set up** opens Settings › This computer with the steps for your computer; download the image in Settings › Models & runtimes (see [Installation](#2-installation)). The next message retries.                                                                                                                                                                                                    |
| "Add your DeepSeek API key to start chatting"                                    | No key for the agent's provider. **Settings › Models**.                                                                                                                                                                                                                                                                                                                                                                                                       |
| A new agent doesn't appear                                                       | `agent.md` must be at `~/.nandi/repo/.nandi/agents/<id>/agent.md`, and the folder name must be a valid ID. Invalid files are reported; the last good version stays live.                                                                                                                                                                                                                                                                                      |
| An agent says its network doesn't exist, or its container won't start            | Docker's state drifted (often after `docker network prune`). **Settings › This computer › Reset sandbox** removes Nandi's own containers and networks and makes them again. It never touches other containers, volumes or images, and it waits until no run is active.                                                                                                                                                                                        |
| An agent seems stuck                                                             | Check the strip above its chat: it's probably waiting for an approval or working through its queue. **Stop** cancels the current turn.                                                                                                                                                                                                                                                                                                                        |
| A marketplace agent won't run                                                    | It needs consent: **Review and allow** in its banner.                                                                                                                                                                                                                                                                                                                                                                                                         |
| Sync now fails with a conflict                                                   | Nothing was changed. Resolve the listed files with git in `~/.nandi/repo`, then sync again.                                                                                                                                                                                                                                                                                                                                                                   |
| A webhook returns 401 / 404 / 429                                                | Wrong secret / trigger disabled or unknown / over 60 requests a minute.                                                                                                                                                                                                                                                                                                                                                                                       |
| Relay says Reconnecting                                                          | The reason line shows the last error. Usually a firewall, or a relay started with `--host 127.0.0.1`. Use **Test connection**.                                                                                                                                                                                                                                                                                                                                |
| A run stopped early                                                              | It hit `max_turns` or `max_cost_usd`. Raise them in `agent.md` if that was legitimate.                                                                                                                                                                                                                                                                                                                                                                        |
| A run waits at "Token limit"                                                     | It reached its token limit. **Allow more** or **Stop the run** on the card. Change the limits in [Token limits](#token-limits).                                                                                                                                                                                                                                                                                                                               |
| `401` or `403` from npm, pip or the Docker registry                              | The registry refused the login. For pip and npm, check the Lock box entry in **Settings › Package registries**: the token may have expired, it must allow **Package registries** among its agents, be bound to the registry's host, and be **Open** or **Locked**, not Ask each time. An old token in `~/.npmrc` or `pip.conf` that Nandi read also fails: renew it there, or override it in Settings. For Docker, run `docker login` again on this computer. |
| An image didn't download ("image pull failed")                                   | Usually no internet, or a proxy or VPN in the way, or a full disk. If Docker says "denied" or "unauthorized", run `docker logout ghcr.io` and try again: the images are public. Then press **Try again** in Inbox.                                                                                                                                                                                                                                            |
| The sign-in in the browser fails (Outlook or Gmail)                              | The message says why. "Needs an IT admin to approve Nandi": send IT the link, then connect again. "Cancelled" or "took too long": start again. "Couldn't reach the sign-in page": check the connection and the proxy. "Couldn't save to the keychain": try again.                                                                                                                                                                                             |
| Calls fail behind a TLS-inspecting proxy ("certificate" or "unknown issuer")     | Give the registry's CA in **Settings › Package registries › Company CA**. For Claude Code calls, set `NODE_EXTRA_CA_CERTS` in `~/.claude/settings.json`. For the image download, fix it in Docker's settings. See [Proxy and company certificates](#proxy-and-company-certificates).                                                                                                                                                                          |
| "A port is already in use"                                                       | Another program holds a port Nandi needs, often a second copy of Nandi. Close it, give each Nandi home its own `NANDI_HOME`, and restart Nandi. The problem in Inbox names the service.                                                                                                                                                                                                                                                                       |
| "A Docker network wasn't created"                                                | Make sure Docker is running. If the message says the network exists but isn't internal, run `docker network rm nandi-agents` and press **Try again**. If Docker's address pool is used up, `docker network prune`.                                                                                                                                                                                                                                            |
| "No space left" or a full disk                                                   | Free space on the disk Docker uses. Run `docker system prune` (it asks first), or use Docker Desktop's Clean up. **Settings › This computer** shows the space left. Then press **Try again**.                                                                                                                                                                                                                                                                 |
| "A shared folder isn't in the agent"                                             | The folder moved or was deleted: add it again in **Library › Filesystem**. A network share or mapped drive (`\\server\share`, `Z:`) can't be mounted by Docker Desktop: copy it to a local folder and share that. See [Network drives](./connect.md#3-network-drives).                                                                                                                                                                                        |
| "Docker is not installed"                                                        | Install Docker Desktop, start it, and press **Try again** in Inbox. On Windows and macOS, **Go ahead** in **Settings › This computer** can do it for you.                                                                                                                                                                                                                                                                                                     |
| A file an agent made is missing or won't open                                    | Files belong to the run: open the chip in the chat, or the run's **Files** tab. A web page opens in the agent's own browser and follows its allowed sites. Other files open only if they are a safe kind. If a file is gone, Nandi says so.                                                                                                                                                                                                                   |
| Nandi didn't change a setting I asked for                                        | It can change **Appearance**, the default model and the token limit, and only after you click **Approve** on its card. It never touches keys, the Lock box or access rules. If your policy refuses the model, it says so. It doesn't work from your phone.                                                                                                                                                                                                    |
| An agent ignores how I want a task done                                          | Teach it a **playbook**: the agent's page, **Playbooks › New playbook**, with a name and **When to use it**. Or tell Nandi "remember: …". It proposes one, and nothing is saved until you approve.                                                                                                                                                                                                                                                            |
| Nandi keeps asking me questions about myself                                     | That is **Getting to know you**. Answer what you like, and **Skip** or **Later** are fine. Nothing is saved until you confirm. Start it any time with **Tell Nandi about you** in **Network › Sharing › What you offer**. It needs a model.                                                                                                                                                                                                                   |

To check an agent's prerequisites (Docker, image, database, API key, `agent.md`) from a terminal, run the app binary with `verify --agent <id>`; it exits non-zero and names what's missing.

### Where things live

| What                             | Where                                                                                                                                                                                                                                                                                     |
| -------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Your agents, workflows, triggers | `~/.nandi/repo/.nandi/` (git)                                                                                                                                                                                                                                                             |
| Run history, approvals, queue    | `~/.nandi/local/state.db`                                                                                                                                                                                                                                                                 |
| Audit logs                       | `~/.nandi/local/logs/`: `llm.log`, `egress.log`, `triggers.log`, `pilots.log`, `connectors.log`, `delegations.log`, `verify.log`                                                                                                                                                          |
| Agent working folders            | `~/.nandi/local/work/<agent-id>/`                                                                                                                                                                                                                                                         |
| Deleted agents, replaced repos   | `~/.nandi/trash/`                                                                                                                                                                                                                                                                         |
| App log                          | `nandi.log` in the app's log folder, 3 files of 5 MB. Windows: `%LOCALAPPDATA%\com.nandi.app\logs`. macOS: `~/Library/Logs/com.nandi.app/`. Linux: `~/.local/share/com.nandi.app/logs/`. With `NANDI_HOME` set, it's in `<home>/local/logs/`. Running Nandi from a terminal prints it too |
| What agents reached              | **History › Audit log** (or **Settings › Logs**): the same files as `~/.nandi/local/logs/`, searchable, with **Download raw log**                                                                                                                                                         |
| A container's own log            | `docker logs nandi-agent-<tag>-<agent-id>` (`docker ps` shows the full name)                                                                                                                                                                                                              |

Set `NANDI_HOME` to use a different folder than `~/.nandi` (useful for a clean test profile).

### How to reset

From least to most drastic:

1. **Rebuild the index.** Quit Nandi and run it with `rebuild`. This re-reads every file in the repo into the local database. Run history is kept. Add `--force` to skip files that don't parse.
2. **Restart a container.** Use the container controls in the agent view (Stop, then Start), or `docker rm -f nandi-agent-<tag>-<id>`. The next message starts a fresh one.
3. **Reset local state.** Quit Nandi and move `~/.nandi/local` aside. Your agents are safe (they're in the repo); run history, approvals, and logs are gone.
4. **Start over.** Quit, then move all of `~/.nandi` aside. Nandi starts at setup again (your name, a model, a network, starter packs). To get your agents back, set up your git remote in **Settings › Backup** and restore from it. Provider keys stay in the OS keychain; remove them in **Settings › Models & runtimes** if you want a clean slate.

---

## 13. Security model

Nandi assumes the model can be wrong or manipulated, so agents get as little as possible by default and you widen access explicitly.

### What runs where

| Runs on your machine, outside any container       | Runs inside the agent's container     |
| ------------------------------------------------- | ------------------------------------- |
| The app, the orchestrator, model calls            | The agent's tools (`shell`, files, …) |
| The egress proxy, pilots, connectors              | Nothing else: one container per agent |
| Your keychain secrets, git sync, the relay client |                                       |

### What the container sees

- Its own folder, read-only, at `/agent/skill`, and its working folder, read-write, at `/agent/workdir`. Nothing else from your disk.
- No API keys. Model calls go through the host's proxy, which adds the key on the way out.
- No direct network. Requests go through the **egress proxy**, which allows only the hosts in the agent's `network` list and logs every request (allowed or denied) to `egress.log`. Redirects aren't followed, so an allowed host can't bounce the agent somewhere else.

```yaml
network:
  allow:
    - host: api.github.com
      methods: [GET] # read-only
    - host: '*.example.com' # example.com and every name under it, any port
```

- The container runs as a non-root user with every Linux capability dropped, no privilege escalation, and memory and process limits.

### The Lock box: keys agents use but never see

**Settings › Lock box** holds the keys your agents call APIs with (an API key, a token or a password) and your site passwords. An agent can use a key, but never sees it, and a key works only at the sites it belongs to.

**The Lock box has its own password.** Until you set it and unlock the box, Nandi adds no key and gives none to an agent: a call is refused with "unlock the Lock box".

- **Set the password.** 12 characters or more, or 5 words or more, typed twice. Nandi then shows a **recovery phrase** of 24 words, once: write them down and keep them safe, then type back the 3 words it asks for. Setting the password seals every key you already have.
- **Unlock.** Type the password, then the second step: Windows Hello (face, fingerprint or the computer's PIN) on a Windows computer that has it set up (macOS and Linux have no system prompt yet); else **Unlock the Lock box** on your paired phone, approved with its PIN within 3 minutes. With neither, the password alone unlocks it, and the page suggests pairing a phone. If you decline the second step, or it times out, the box stays locked. The box stays unlocked for 15 minutes, or the time you pick under **Stay unlocked for** (5 minutes to 4 hours). **Lock now** locks it at once, and so does quitting Nandi.
- **Forgot the password?** Type the recovery phrase and a new password. Your keys stay as they are.
- **Lost both?** **Reset the Lock box** deletes every key and password in it, after you type `RESET`. Nothing can bring them back.

Without the password or the phrase, what is in the box is noise, even to a quantum computer: each value is sealed with a 256-bit key that only your password or phrase opens. What still breaks it: a weak password, or malware on your computer while the box is unlocked.

- **Add a key.** Give it a name (`github`), type its value once, and set its rules. The value is sealed into your system keychain. Nandi never shows it again; to change it, delete the key and add it again.
- **Sites.** The hosts it may go to, one per line: `api.github.com`, or `*.example.com` for `example.com` and every name under it. A pasted web address is cut down to its site, and the port is dropped (a key goes to any port). Nothing else matches: not `api.github.com.evil.com`, not `api-github.com`, not a lookalike with a foreign letter, not plain `http` or an IP address. A wildcard over a shared ending, like `*.co.uk` or `*.github.io`, is refused. A key with no site is never used. The agent also needs the site in its Internet access.
- **Agents.** Only the agents you tick may use it. Untick one and its next call is refused.
- **How Nandi adds it.** `Authorization: Bearer <key>`, `x-api-key: <key>`, or another header you name.
- **Lock.** How each use is allowed:

  | Lock          | Each use                                                                                                    |
  | ------------- | ----------------------------------------------------------------------------------------------------------- |
  | Open          | Goes ahead on its sites, for its agents                                                                     |
  | Ask each time | A card in the run and the Inbox names the key, the agent and the site. Nothing is sent until you approve it |
  | Locked        | Goes ahead only after you unlock it with Windows Hello, for the time you pick (5 minutes to 4 hours)        |

  **Ask each time** is the default. A Locked key shows the Windows Hello prompt the first time an agent needs it, or you unlock it ahead with **Unlock** on the page; **Lock now** locks it again, and so do changing its rules and quitting Nandi. On a computer without Windows Hello (and on macOS and Linux for now), a Locked key asks each time instead, and the page says so. A key's card is never approved from your phone.

#### Lock box entry kinds

**Add an entry** asks for a kind first. The form then shows only the fields that kind needs. **Show** filters the list by kind.

| Kind        | Fields                                              | Used by agents                                                                             |
| ----------- | --------------------------------------------------- | ------------------------------------------------------------------------------------------ |
| **Login**   | Title, username, password, website, notes           | Only in the browser, by `browser_fill_login`, or for HTTP basic auth when you turn that on |
| **API key** | Name, value, sites, agents, lock, how Nandi adds it | By name, at its sites                                                                      |
| **Token**   | The same as an API key                              | By name, at its sites                                                                      |
| **SSH key** | Name, private key (many lines), notes               | Never by agents. It is kept safe for you                                                   |
| **Note**    | Title, notes (many lines)                           | Never by agents. It is kept safe for you                                                   |

What an agent sees and doesn't:

| ✅ The agent sees                      | ❌ The agent never sees                                       |
| -------------------------------------- | ------------------------------------------------------------- |
| The names and sites of keys it may use | A key's value: not in its sandbox, prompt, tools or the reply |
| Whether a call was refused, and why    | Keys it isn't allowed to use, or keys at other sites          |

The agent asks for a key by name when it calls a site through Nandi's egress proxy (`POST $NANDI_FETCH_PROXY` with `"key": "github"`). Nandi checks the rules, adds the key to that one request, drops any header of that name the agent wrote itself, never follows a redirect with it, and hides the key if the site sends it back. Every use, and every refusal, is in **Decisions**: the key, the agent, the run, the site, the lock and who approved or unlocked it. The value never goes into a log, the run record, your repo, the relay or a backup.

**Passwords.** **Import a CSV** reads a passwords export from Chrome, Edge, Firefox, Bitwarden or 1Password (the box must be unlocked). Nandi shows what it found, the site and username of each, never a password, marks the ones you have saved already, and lists the rows it skips (no `https` site, no password, or the same site and username twice). Saved ones get the file's password only if you tick it. After the import, Nandi offers to delete the file: it still holds every password in plain text. The list shows each site, and its username only while the box is unlocked.

**Signing in in the browser.** An agent with the browser can sign in to a site with your saved password: it opens the sign-in page and asks Nandi to fill it in (`browser_fill_login`). Nandi types the username and password itself; the agent never sees them. It works only on the saved site itself, over `https` (not `www.` of it, not a lookalike), and only while the box is unlocked. Each time, a card asks first: **Allow once**, or **Always allow <agent> to sign in to <site>**. Settings › Lock box lists the sign-ins you always allow, each with **Remove**. The card can't be approved from your phone. It also works for a site that shows the browser's own sign-in popup (an HTTP sign-in): the agent opens the site and Nandi answers the popup from the Lock box login for that exact `https` site, and only while the box is unlocked.

**HTTP basic logins.** A login can also be used for HTTP basic auth, by agents calling an API and by package registries. Turn on **Use for HTTP basic auth by agents** and type the login's website. The name is optional: leave it empty and Nandi uses the site's address. Type a name only when the site covers many sites (a wildcard) or the address is too long.

### Settings › Trust: everything you allowed for good

**Settings › Trust** shows, in one place, everything you said yes to for good:

- phones you let do something without asking (with the date);
- agents you always allow to sign in to a site (with the date);
- your auto-approve rules;
- which agents may use which connectors;
- the Lock box's keys: which agents may use each, and where;
- trackers an agent's browser may always reach (with the date);
- pilot capabilities an agent may use (with the date, for those allowed since Nandi 0.3.4);
- agents whose browser uses My Nandi browser.

**Remove** takes one away at once, the same as removing it on its own page. A key's rules are changed in Settings › Lock box (**Open the Lock box**). This page never grants anything. If you allowed nothing yet, it says "Nothing is trusted yet."

### What never leaves the machine

- **Secrets.** LLM keys, AWS keys, the GitHub token, trigger secrets, registry tokens and Lock box keys live in the OS keychain. Files in your repo hold references only (`nandi.llm.deepseek`), so the repo is safe to push, and pasting a key into a config file fails validation instead of being committed.
- **Run history and logs.** `~/.nandi/local` is never synced. The LLM log records model, tokens, and cost, not prompt text; the trigger log records metadata, not payloads; the delegation log records who called whom, not inputs or outputs.

What does leave: model calls to the provider you chose, network requests you allowed, git pushes to your repos, and (if you connect a relay) your shared agents' cards and the tasks they're sent.

### Other guard rails

- Agent output is untrusted. Chat messages render Markdown with no HTML and no remote images.
- Marketplace agents are read-only, can't run before you consent to each capability, and install with scripts stripped out.
- Pilots, which can control your OS, are host-side only (a container never gets a pilot's address), need per-capability consent, and log every call to `pilots.log`.
- The web UI (`--server`) needs an access token; webhook and device receivers need their trigger's secret.
- The relay is the weak spot today: LAN only, open, and unencrypted. Treat anything you share through it as visible to everyone on that network.

---

## 14. For IT and security

This chapter gathers what a security or IT team asks first. Each part says where to look in the app and which file holds the record. The [Security model](#13-security-model) explains the design. There is no central admin console yet: everything here is set on the computer, or in files Nandi syncs through your git repository.

### What leaves the machine

Everything else stays on the computer. These are the outbound paths:

| Path                                       | What goes out                                                                                                                                                                  | Where it is recorded                                                 | How to limit it                                                                                       |
| ------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | -------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------- |
| **Model calls**                            | The prompt and the reply, sent from the host to the provider you chose (Anthropic, OpenAI, DeepSeek, Bedrock, or Claude Code with your sign-in). Containers never hold the key | `llm.log`: model, tokens, cost and timing. No prompt text            | Pick the provider. A policy can refuse models (see [Admin policy files](#admin-policy-files))         |
| **Egress proxy** (what agents do online)   | Requests to the sites in the agent's `network.allow` list, and nothing else. A container has no direct network. Redirects are not followed                                     | `egress.log`: every request, allowed or refused                      | The agent's allowed sites, narrowed by policies                                                       |
| **Relay** (only if you join one)           | Who asked whom and when, and shared agents' cards. Request and result content is sealed end to end, so the relay cannot read it                                                | `delegations.log` on this computer: who called whom, not the content | Don't join. Nothing else in Nandi needs a relay                                                       |
| **Package registries**                     | pip and npm package requests from agents, read-only (GET and HEAD), through the proxy. Your company registry if you set one, else the public hosts                             | The proxy, with the agent's other requests                           | An agent may use a registry only when the registry host is in its allowed sites                       |
| **Images and tools**                       | Docker pulls `ghcr.io/vaultdbai/nandi-runtime` and `nandi-harness` the first time they are needed. Claude Code comes from npm on first use                                     | Docker's own log                                                     | Pre-pull the images, or mirror them in your registry                                                  |
| **Update check**                           | The app asks `github.com/vaultdbai/nandi/releases/latest/download/latest.json` for the newest version                                                                          | None                                                                 | Deploy with your own tooling (see [Deploy to many machines](#for-it-deploy-to-many-machines))         |
| **Free trial** (only while it is on)       | Model calls go to VaultDB.ai's trial server, which passes them to DeepSeek. The server keeps none of the text. The app signs each call with this computer's device key         | `llm.log`                                                            | It switches off once you use your own model. You can also turn it off in Settings › Models & runtimes |
| **Git sync and backup**                    | Your agents, workflows and triggers, pushed to the git remote you set                                                                                                          | Your git host                                                        | Use your company's git host                                                                           |
| **Email and calendar** (only if connected) | Mail and calendar requests to Microsoft or Google, with the sign-in you gave                                                                                                   | Microsoft's or Google's own records                                  | Don't connect                                                                                         |

Nandi has no usage analytics and no crash reporting. Nothing in the app reports what you do to VaultDB.ai. The Claude Code programs Nandi starts run with their non-essential traffic (telemetry, error reports, update checks) switched off.

Secrets never leave: keys, tokens and Lock box entries live in the OS keychain, and no log records them.

### Check what an agent reached

Open **History › Audit log** (the same page as **Settings › Logs**). It has six tabs: **Model calls**, **Internet**, **Triggers**, **Pilots**, **Connectors** and **Logins**. Each row shows the time, the agent, what happened, the outcome (**Allowed** or **Refused**), how long it took and the details. You can search, and **Download raw log** saves the file.

- **Internet** is the egress log: one row per request an agent made through the proxy, with the host and whether it was allowed. A refused row means the site was not in the agent's list.
- **Settings › Internet access** lists each agent's allowed sites, with the **Recent** requests. **See all in Logs** jumps to the Internet tab.
- The logs are files in `~/.nandi/local/logs/`. Each line is chained to the one before it. If someone edits the file or removes lines, the page says "Line N doesn't follow the line before it". A line records metadata (who, what, how much), never prompts, tool output, keys or tokens.
- **Logins** lists each run of the AWS login helper: the helper, the fingerprint of the approved program and arguments, the exit code and whether the AWS check passed. The program's own output is never logged or shown to an agent.
- **History › Decisions** lists every approval, grant and Lock box use, with who decided.

### Admin policy files

A policy is a file in your agents repository: `.nandi/policies/<id>.md` (on the computer, `~/.nandi/repo/.nandi/policies/`). It is in the repo, so it is versioned and reaches every computer that syncs the repo. A policy only ever takes things away. An agent gets what its `agent.md` asks for, narrowed by every policy that applies to it, and a deny anywhere wins.

```markdown
---
applies_to: [agent:report-*, tag:finance]
tools: { deny: [shell] }
network: { allow: [{ host: '*.amazonaws.com' }] }
models: { allow: ['claude:*'] }
---

Finance agents don't run commands and use Claude only.
```

| Key          | What it narrows                                                                                                        |
| ------------ | ---------------------------------------------------------------------------------------------------------------------- |
| `applies_to` | Who it is for: `*` (every agent), `agent:<id or glob>` or `tag:<tag>`. A file without it is prose and enforces nothing |
| `tools`      | `allow`, `deny` and `ask`: which tools an agent may use, and which always ask first                                    |
| `files`      | Folders an agent may reach, and whether it reads or writes                                                             |
| `network`    | The sites an agent may reach                                                                                           |
| `aws`        | AWS services and actions                                                                                               |
| `models`     | The models an agent may use                                                                                            |
| `connectors` | Which connectors are allowed, forbidden or ask first. `run_on_host` lets a connector you trust run on the host         |
| `pilots`     | Which pilots may be used                                                                                               |
| `browser`    | Browser controls, and the sites they are refused on                                                                    |

How it shows:

- An agent's page says which policies apply and **What the policies changed** (Removed, Narrowed to, Asks first).
- A model a policy refuses stops the agent with "The policy '<id>' doesn't allow the model …". Nandi's settings chat says so too and doesn't offer the change.
- A policy that doesn't parse blocks every agent it may cover, and the app log records it as invalid. Fix the file: the next model call reads it from disk.

Ask can draft a policy for you and shows it before saving. There is no central admin console yet: policies travel through your git repository.

### Proxy and company certificates

- **Nandi's own calls** (sign-in, the free trial, the update check, images) have no proxy or certificate setting of their own. They use the HTTP library's defaults, so whatever the computer gives it applies. If a call fails behind a company proxy, say so in a bug report. Calls between Nandi's own parts on this computer never use a proxy.
- **Claude Code model calls** also follow a proxy and a CA set for Claude Code only: `HTTPS_PROXY`, `NO_PROXY` and `NODE_EXTRA_CA_CERTS` in the `env` of `~/.claude/settings.json`, or in the environment.
- **Company registries** can have their own CA. **Settings › Package registries › Company CA** takes a PEM file (certificates only; a file with a private key is refused). Leave it blank and Nandi uses the file your npm, pip or uv config names. Nandi's proxy trusts it for the registry, and containers that use the registry get a read-only copy of the certificates. They never get your own file.
- **Docker** pulls the images itself, so Docker's proxy and certificate settings apply to that download.

### Company package registries

Set Docker, pip and npm registries in **Settings › Package registries**, or in the **Company registries** step of setup. Nandi finds the ones your computer already uses. See [Company registries](#company-registries-optional). The token stays in Nandi's proxy, and containers never see it.

### Deploy to many machines

See [For IT: deploy to many machines](#for-it-deploy-to-many-machines): the per-machine `.msi`, the silent install, and how updates work without admin rights.

### Host load

On a laptop with endpoint security, every process Nandi starts gets scanned, so Nandi keeps the number low.

- Nandi counts the processes it starts on the host (model bridges, version checks, machine probes) and writes the last hour's counts to the app log once an hour.
- Model calls through the Claude Agent SDK run two at a time. The rest wait their turn, in order, because each call is a Node process of 250 to 400 MB.
- A container that nothing uses stops by itself after about 30 minutes. **Settings › This computer** lists the running ones, with **Stop** and **Stop idle**.

### Uninstall

1. Quit Nandi. Closing the window only hides it, so use Quit in the companion, or end the process.
2. Remove the app: **Apps** in Windows Settings, or drag Nandi out of Applications, or delete the `.AppImage`.
3. Delete `~/.nandi`. It holds your agents repo, run history, logs and trash. If you used profiles, delete each profile's folder too (**Settings › Profiles** lists them). Back the repo up first if you want the agents.
4. Remove the keychain entries. They sit under the service `com.nandi.app` (a profile adds its own tag: `com.nandi.app.<tag>`), and their names start with `nandi.`, for example `nandi.llm.anthropic` or `nandi.lockbox.github`.
5. Remove what Nandi made in Docker. Look first with `docker ps -a` and `docker network ls`:

   | What       | Name                                                                                      |
   | ---------- | ----------------------------------------------------------------------------------------- |
   | Containers | `nandi-agent-<tag>-<agent-id>`, and helpers such as `nandi-egress`, all labeled `nandi.*` |
   | Networks   | `nandi-agents` and `nandi-harness` (a profile adds `-<tag>`)                              |
   | Volumes    | `nandi-tools-*`, the Claude Code tools                                                    |
   | Images     | `ghcr.io/vaultdbai/nandi-runtime` and `ghcr.io/vaultdbai/nandi-harness`                   |

   **Settings › This computer › Reset sandbox** removes the containers and networks for you and touches nothing else. Remove the volumes and images yourself with `docker volume rm` and `docker rmi`.

---

## 15. Glossary

| Term                 | Meaning                                                                                                                                               |
| -------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Agent**            | A model with a job description (`agent.md`), tools and its own sandbox container. You are its manager                                                 |
| **Run**              | One piece of work an agent does: a chat turn, a trigger or a workflow step. It has a timeline, tokens and a cost, and History keeps it                |
| **Pack**             | A bundle of ready-made agents and workflows you install together. Starter packs come from the registry                                                |
| **Pilot**            | A tool that controls something on your computer, such as a browser window. It runs on the host, needs your consent per capability and logs every call |
| **Connector**        | A tool that reaches an outside service, such as email, GitHub or AWS                                                                                  |
| **Capability**       | What an agent offers to other people and agents. **Network › Sharing** lists them                                                                     |
| **Gold copy**        | The files that define your agents, workflows and triggers: the git repository at `~/.nandi/repo`. It is the source of truth                           |
| **Grant**            | A yes you gave for good: an agent may use a connector, an account or a pilot capability. **Settings › Trust** lists them                              |
| **Approval**         | A yes or no you give once, for one action an agent wants to take. It waits in the Inbox or the chat                                                   |
| **Lock box**         | The encrypted place for keys, tokens, logins, SSH keys and notes. Agents use a key by name and never see its value                                    |
| **Relay**            | The optional server for teamwork: asking and assigning between people. It sees metadata only. Your company can run its own                            |
| **Egress**           | Traffic from an agent out to the internet. It goes only through Nandi's proxy, which allows listed sites and logs each request                        |
| **Harness**          | A coding agent program that runs inside Nandi's sandbox: Claude Code, Codex or Gemini CLI. Nandi's own agents use Nandi's own loop instead            |
| **Profile**          | A separate Nandi on the same computer, with its own agents, keys and settings                                                                         |
| **Playbook**         | A step-by-step guide an agent follows for one kind of work. It reads the steps only when a task needs them                                            |
| **Site access card** | The card that appears when an agent wants a site it isn't allowed yet. You allow it once or for good. See [Site access cards](#site-access-cards)     |
