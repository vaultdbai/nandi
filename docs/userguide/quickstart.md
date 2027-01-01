# Nandi Quickstart: your first 10 minutes

From nothing to an agent that runs a command for you, with you in control. Tick each box as you go. The full [User Guide](./userguide.md) explains each step. Using Nandi at work? The [For IT and security](./userguide.md#14-for-it-and-security) chapter answers what leaves the computer.

## Before you start (2 minutes)

- [ ] **Docker is installed and running** ([Docker Desktop](https://docs.docker.com/get-docker/) on Windows and macOS, Docker Engine on Linux). Without it Nandi still chats, but agents can't run commands or touch files.
- [ ] **You have a way to reach a model.** Any one of these works: a Claude Team, Enterprise or Pro sign-in through Claude Code, an Anthropic, OpenAI or DeepSeek key, Ollama on this computer, or the free tokens Nandi gives each computer (100,000 on DeepSeek Flash, no key).
- [ ] **Nandi is installed** from the [downloads page](https://vaultdb.ai/downloads/nandi) (placeholder link: Windows `-setup.exe`, no admin rights needed, or `.msi` for IT; `.dmg`; `.AppImage`), or from source with `pnpm install && pnpm run tauri:dev`.
- [ ] **Nothing to build.** Nandi downloads its sandbox images from `ghcr.io/vaultdbai` when an agent first needs them, and gets Claude Code from npm the first time an agent runs in it. If your company blocks `ghcr.io`, ask IT first (see the [Common failures](./userguide.md#common-failures) table, "image pull failed").

## Set up Nandi (3 minutes)

The first launch is a short list of steps. Each one saves as you leave it, and **Skip the rest of setup** jumps straight in.

- [ ] **Email.** Connect Outlook or Gmail, or **Skip for now**.
- [ ] **Name.** Type your name.
- [ ] **Connect a model.** Paste a key and click **Test**, or click **Use …** if Nandi found one on this computer. Keys go into your OS keychain. At work, use your company sign-in instead of a key: see [Sign in with your company](./userguide.md#sign-in-with-your-company). Change it later in **Settings › Models & runtimes**.
- [ ] **Computer.** Read what Nandi found about Docker. If a row says **Missing** or **Not running**, follow its steps, or click **Go ahead** on Windows and macOS. You can skip it and come back in **Settings › This computer**.
- [ ] **Registries.** **Skip** unless your company has its own Artifactory or Nexus.
- [ ] **Network.** Choose **Not now**. You don't need a relay.
- [ ] **Agents.** Pick a starter pack or two (Research and Engineering are good first choices), or **Skip**.
- [ ] **Ready.** Let the downloads run in the background, or click **Finish**: anything not done goes on by itself.

## Create an agent (2 minutes)

- [ ] Save this as `~/.nandi/repo/.nandi/agents/shell-helper/agent.md`:

```markdown
---
name: Shell Helper
description: Runs commands in its sandbox and explains the output
model: deepseek:deepseek-flash
allowed-tools: [shell, read_file, write_file, list_dir]
requires_approval: [shell, write_file]
---

You are a careful assistant with a Linux sandbox. Before running a command,
say what it does. After running it, summarize the output in two sentences.
```

- [ ] **Shell Helper** appears in the sidebar under **Agents** within a second. If it doesn't, check the folder: its name is the agent's ID. Nandi reports invalid files and keeps the last good version.

## Give it a task (2 minutes)

- [ ] Open **Shell Helper** and send:

```text
Run "uname -a && df -h /" and tell me what kind of machine this is.
```

- [ ] The container starts and the model plans. A `shell` call waits for you. Read the command and click **Approve**.
- [ ] Read the answer.
- [ ] Open **History**: the run's timeline, tokens and cost are there.

## Look at what happened (1 minute)

- [ ] Open **History › Audit log**. The **Model calls** tab shows the call: model, tokens and cost, never the prompt text. The **Internet** tab shows every request an agent made. Shell Helper made none, because it has no allowed sites.
- [ ] Open **Settings › Internet access** to see each agent's allowed sites. Agents reach only what you list.

## If something went wrong

| You see                                       | Do this                                                                           |
| --------------------------------------------- | --------------------------------------------------------------------------------- |
| "Agents need Docker to act. Set up"           | Start Docker, or click **Set up** to open **Settings › This computer**            |
| "Add your DeepSeek API key to start chatting" | Connect a model in **Settings › Models & runtimes**                               |
| Something is broken and you don't know what   | **Inbox › Needs attention** says what failed and how to fix it. Or ask Nandi      |
| An image won't download                       | Check the internet, the proxy or VPN and the disk space, then press **Try again** |

More in [Troubleshooting](./userguide.md#12-troubleshooting).

## Next steps

- **Share it:** account menu → **Sync now** commits and pushes the agent to your repo.
- **Back it up:** **Settings › Backup** sets a git remote.
- **Automate it:** **Triggers → New Trigger** with a schedule like `0 9 * * 1-5`.
- **Connect it to things:** browsers, files, network drives and MCP servers are in [Connect Nandi to Your Things](./connect.md).
- **Store a key safely:** **Settings › Lock box** holds keys agents use but never see.
- **Chain agents:** a workflow YAML in `~/.nandi/repo/.nandi/workflows/`.
- **Learn the words:** the guide's [Glossary](./userguide.md#15-glossary).
