# Connect Nandi to Your Things

A how-to cookbook. Each recipe says where to click, what the agent can do afterwards, and which approvals you will see. For the full story behind each feature, follow the links to the [User Guide](./userguide.md).

**Contents**

1. [Turn on the browser for an agent](#1-turn-on-the-browser-for-an-agent)
2. [Give an agent your files](#2-give-an-agent-your-files)
3. [Network drives](#3-network-drives)
4. [Pilots and connectors from Settings and the Library](#4-pilots-and-connectors-from-settings-and-the-library)
5. [Databases](#5-databases-oracle-postgres-mysql-sql-server)
6. [Add an MCP server](#6-add-an-mcp-server)
7. [Other common setups](#7-other-common-setups)

**Every agent starts with nothing.** It has no browser, no folder, no site and no connector until you give it one. Each recipe below is one of those gives, and each can be taken back.

---

## 1. Turn on the browser for an agent

Two pilots give an agent a real browser:

| Pilot                  | What it does                                                             | Needs          |
| ---------------------- | ------------------------------------------------------------------------ | -------------- |
| **Browser**            | Opens a Chrome or Edge window on this computer so you can watch          | Chrome or Edge |
| **Browser (headless)** | Runs a browser in the sandbox with no window. Good for runs on their own | Docker         |

Both go through Nandi's internet proxy, so the agent can open only the sites you allow.

### Steps

1. Open **Library › Tools**. On the **Browser** or **Browser (headless)** card, press **Install**. A browser needs no Start: the agent's first use turns it on.
2. Open the agent, then **Settings › Pilots**, and switch on the browser. Nandi lists the pilot in the agent's agent.md and allows it for the agent, with all its capabilities. What each action asks is still set on **Permissions**. An agent that came with a pack is read-only here: it lists its own pilots. A pilot that isn't installed shows **Install** on the same row.
3. Open **Settings › Internet access** on the agent. Choose **Only these sites** and add the sites it may open, such as `www.example.com`. `*.example.com` covers `example.com` itself and every name under it, on any port. A site with a port, like `localhost:8080`, covers only that port. You can paste a whole web address: it is cut down to its site.
4. Ask the agent to open a page.

**Let the agent ask instead.** In a chat, an agent that needs a pilot it doesn't have can ask. A card says "Let Writer use the Browser (headless) pilot?" with its reason. If the browser isn't installed, the agent offers a setup card with **Install** first. **Approve** gives it the pilot from its next step. **Reject** changes nothing. It never asks in runs that started on their own (triggers, the email check) or from your phone.

### What the agent can then do

- Open pages on allowed sites, read them and take screenshots. These never ask.
- Click, type, submit forms, type a secret, use files and pay. These wait for your approval, unless the agent's pilot entry allows them (`allow: [interact, submit]`).

### Approvals you will see

| Card                                      | Choices                                                                                                   |
| ----------------------------------------- | --------------------------------------------------------------------------------------------------------- |
| The agent wants a site it isn't allowed   | **Allow once** (this run), **Always allow for** the agent (added to its Internet access), **Don't allow** |
| A page needs sites that only track people | **Allow once** or **Always** for that exact site. Trackers are blocked until you choose                   |
| A click, a typed value or a form          | **Approve** or **Reject**                                                                                 |

The site card gives you one click each way: **Allow example.com once**, **Always allow example.com**, or the same for `*.example.com` to cover its subdomains too (not offered for a whole public suffix such as `co.uk`). When a page needs several sites, one answer covers them all ("Allow all 3 sites"). The same card appears in the chat when an agent's own web request (reading a page, a command's download) is refused a site.

**Its own dashboard on this computer.** When an agent runs a dashboard or dev server and wants to open it, the card says "wants to reach this computer, port 3000" and offers **Allow this computer, port 3000 once** or **Always allow this computer, port 3000**. It covers `localhost` and `127.0.0.1` on that one port. Local ports are always asked: nothing on your computer opens until you click. You can also add a port ahead of time under **Allow a port on this computer** in the agent's **Settings › Internet access**. Other IP addresses and local names such as `printer.local` are refused without asking.

**Sites that show the browser's own sign-in popup** (an HTTP sign-in) are answered from your Lock box. The agent opens the site and Nandi fills the popup from a saved login for that exact `https` site. The agent never sees the username or password. The box must be unlocked.

**Stop and the window.** Stop never closes the visible browser window on its own: it asks, and you can keep it open. The window also stays open after an error so you can see what happened. An idle window closes later, after about 30 minutes (about an hour after an error).

Signing in to sites: give the agent a secret on its **Permissions** tab (the agent types the secret's name, the browser fills in the value), or let it use [My Nandi browser](./userguide.md#my-nandi-browser). More in [Tools, connectors and pilots](./userguide.md#tools-connectors-and-pilots).

---

## 2. Give an agent your files

Agents run in a container and see none of your disk. Two kinds of folder reach them:

| Folder            | Where the agent sees it          | Who sets it                                                       |
| ----------------- | -------------------------------- | ----------------------------------------------------------------- |
| **Work folder**   | `/agent/workdir`, read and write | Automatic. On your machine it is `~/.nandi/local/work/<agent-id>` |
| **Shared folder** | `/agent/folders/<name>`          | You, in the steps below                                           |

The agent's file tools are relative to its work folder. It writes its own output there.

### Steps

1. Open **Library**, find the **Filesystem** connector and open its **Setup**.
2. Press **Add a folder**, pick the folder (or type its path), and give it a short name. The name is lowercase letters, digits, `-` and `_`.
3. Choose **Read only** or **Read and write**, then save.
4. Open the agent, then **Permissions**. Turn on **Filesystem** and set each folder to **Not shared**, **Read only** or **Read and write**.

You can also ask in Ask: "give the report agent read access to docs".

| Setting            | The agent can                                                  |
| ------------------ | -------------------------------------------------------------- |
| **Read only**      | Read and list files. The container mounts the folder read-only |
| **Read and write** | Also create and change files, without asking                   |
| **Not shared**     | Nothing. This is the starting point for every folder           |

An agent's own setting can narrow a folder to read-only. It can never widen it past what the folder allows.

### Approvals you will see

If an agent asks for files it doesn't have yet, a card reads "<agent> wants to read your files (docs)". Choose **Allow once**, **Allow for this agent** or **Don't allow**.

If an agent wants to write in a folder it has **Read only**, a card reads "<agent> wants to write files in your shared folder docs for this task". Choose **Allow once** (any file in the folder, for this task), **Always for this folder** (kept for that agent, and the folder mounts read-write from then on) or **Don't allow**. A policy that keeps the folder read-only wins: no card, the write is refused.

- ✅ Share a folder made for the agent: `~/agent-share`.
- ❌ Share your whole home folder.

A folder that can't be mounted is left out and shows on Inbox. See [section 3](#3-network-drives).

---

## 3. Network drives

**A network share can't be mounted in an agent today.** Docker Desktop can't mount network drives, and Nandi checks for them and leaves them out. Network shares are planned. Until then, work from a local copy.

### What Nandi does with each path

| Path                     | Result                                                                                                                                                                                 |
| ------------------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Local folder, `D:\work   |
| eports`                  | Works                                                                                                                                                                                  |
| Mapped drive letter, `Z: |
| eports`                  | Not mounted. Inbox shows the problem                                                                                                                                                   |
| UNC path, `\server\share |
| eports`                  | Not mounted. Inbox shows the problem                                                                                                                                                   |
| Mac or Linux mount point | Expected to work like a local folder if Docker can see the path. Nandi's network-share check only looks for Windows UNC paths <!-- verify: not tested on a real Mac or Linux mount --> |

When a shared folder can't be mounted (it is missing, or it is a network share or mapped drive), the agent still runs, without that folder. **Inbox** shows "A shared folder isn't in the agent" with the folder's name and the reason, and links to the help topic `shared-folder-unavailable`. The problem goes away when the folder mounts on a later run.

### The workaround: a local copy

1. Copy what you need from the share to a local folder. On Windows, `robocopy Z:
eports C:gent-share
eports /E`, or use your sync client.
2. In the Filesystem connector's **Setup**, press **Add a folder** and pick the local folder, as in [section 2](#2-give-an-agent-your-files).
3. For a result the agent writes, copy it back to the share yourself.

Mapping the drive is still the right way to get to the share from Windows: in a terminal `net use Z: \server\share`, or File Explorer **Map network drive**. **Credentials stay with Windows.** Nandi never stores or sees them. Use the mapped drive for your copy step, not as the shared folder.

If you moved or renamed a local shared folder, open **Library**, find **Filesystem**, and add the folder again at its new place.

---

## 4. Pilots and connectors from Settings and the Library

| What          | It is                                                                                         | Examples                                        |
| ------------- | --------------------------------------------------------------------------------------------- | ----------------------------------------------- |
| **Pilot**     | Controls something on this computer, called from the host: a browser, the desktop             | Browser, Browser (headless)                     |
| **Connector** | Reaches a service or your files, with its keys kept on the host, not in the agent's container | Filesystem, GitHub, AWS, S3 Backup, MCP servers |

### Steps

1. Open **Library**. Pilots and connectors are under the **Tools** chip; **Browse** lists what your sources offer.
2. Open a card. It shows what it can do, what it is allowed to do ("Reads files · Internet: 2 sites") and its status.
3. Press **Install and allow** (it lists exactly what you allow first) or **Install**. **Cancel** installs nothing.
4. If the card says **Set up**, open its details: the settings are saved in `.nandi/connectors.yaml`, and each key goes in a masked field that saves to your keychain and is never shown again. **Start** stays off, with the reason, until setup is done.
5. Open the agent and set what it gets: **Permissions** for connectors, **Settings › Pilots** for pilots.

### Grants and approvals

- **Marketplace consent.** An installed agent can't run until you allow each capability it asks for (tools, network hosts, AWS, pilots). **Install and allow** covers it at install.
- **Pilot consent.** A pilot needs a grant for each agent and capability. Every pilot tool also asks per call unless it is read-only.
- **Connector access.** An agent's first use of a connector asks. A card reads "<agent> asks for access to GitHub".

| Choice                                                        | Means                                                  |
| ------------------------------------------------------------- | ------------------------------------------------------ |
| **Allow once**                                                | This one use                                           |
| **Allow for this agent** (or **Always allow for** for a site) | Kept. Remove it later in **Settings › Trust**          |
| **Don't allow**                                               | Refused. The agent is told, and should change its plan |

An approval nobody answers expires after an hour and counts as no. All of them show in the Inbox and in **Decisions**. See [Approvals](./userguide.md#approvals) and [Settings › Trust](./userguide.md#settings--trust-everything-you-allowed-for-good).

---

## 5. Databases (Oracle, Postgres, MySQL, SQL Server)

**Short answer: an agent cannot open a database connection today.** Here is why, and what works instead.

### Why a driver can't connect

Agent containers sit on a Docker network with no route out. The only way out is Nandi's egress proxy, and it speaks HTTP:

| Route out                  | What it carries                                                                    | Port                            |
| -------------------------- | ---------------------------------------------------------------------------------- | ------------------------------- |
| `/fetch`                   | HTTP and HTTPS requests to hosts in the agent's allow list                         | Any port the rule names         |
| `CONNECT host:port` tunnel | A TCP stream, but only for a program that asks the proxy for it with `HTTPS_PROXY` | 443, or the port the rule names |

A database driver (`psycopg`, `oracledb`, `mysql`, `pyodbc`) opens its own TCP socket straight to the database. In the container that socket has no route, so it fails, whatever the allow list says. These drivers don't read `HTTPS_PROXY`, and Nandi has no tested path for a driver through a tunnel. Two more rules apply to any tunnel: a host that resolves to a private address (your office network, `10.x.x.x`) is reached only when the rule names that host exactly (`db.corp.example`, not `*.corp.example`) or names the IP address itself, and a rule with a `methods` limit never allows tunnels.

<!-- verify: Source: src-tauri/src/services/egress/tunnel.rs, capabilities.rs (allows_tunnel, names_address), address.rs, runtimes/nandi-runtime/relay.py, and sandbox_suite.rs (a probe shows no direct route from a container). A program that does the CONNECT handshake by hand and then speaks the database protocol over that stream would pass the proxy, but this has not been tried. -->

### How a secret reaches an agent

There is no way to give an agent a database password today.

| Mechanism                                                             | Works for a database?                                                                                                           |
| --------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------- |
| [Lock box](./userguide.md#the-lock-box-keys-agents-use-but-never-see) | **No.** Nandi adds a key to one HTTPS request on port 443. A tunnel can't carry a key, and a password never leaves the Lock box |
| Browser pilot secrets                                                 | No. They fill a browser form only                                                                                               |
| Connector keys                                                        | Only for an MCP server. The key goes to that server's process, not to the agent                                                 |
| Writing it in `agent.md` or the chat                                  | **Don't.** It lands in your repo, the run record and the model's context                                                        |

I found no setting that passes a secret into an agent's container as an environment variable. That is a gap. <!-- verify: grep found no such path in sandbox.rs or runtime.rs -->

### Routes that work today

**Route A: an HTTP API in front of the database.** Run something that exposes the database over HTTPS, such as PostgREST for Postgres, Oracle REST Data Services (ORDS) for Oracle, or a small service your team already has. Give it a read-only database user.

1. Make the agent: **New agent**, then choose its image. Nandi's image is enough for HTTP calls. See [Choose the image an agent runs in](./userguide.md#choose-the-image-an-agent-runs-in).
2. Open **Settings › Internet access** on the agent, choose **Only these sites**, and add the API's host, for example `data.example.com`. It must be a name, not an IP address.
3. Open **Settings › Lock box**, unlock it, and press to add a key. Name it, paste the API token once, list the host under **Sites**, tick the agent, and leave the lock on **Ask each time**.
4. Put `shell` in the agent's `requires_approval`. Run it a few times before you relax anything.

What the agent can then do: send requests to that host with the key added by Nandi (`POST $NANDI_FETCH_PROXY` with `"key": "<name>"`). It never sees the token.

Approvals you will see: a card each time the agent uses the key ("Ask each time"), naming the key, the agent and the site. The first request to a site not in its list asks too.

The API must be `https` on port 443 and must have a host name. Lock box keys are refused for plain `http`, other ports and IP addresses.

**Route B: a database MCP server that speaks HTTP.** An MCP server that you run next to the database (or one your vendor hosts) can sit behind an HTTPS address. Nandi calls an HTTP server from your computer, so the agent never opens a connection itself, and the server reaches the database. Add it as in [section 6](#6-add-an-mcp-server). Its token goes in the connector's masked key field. Reads and writes are granted separately, and a tool not marked read-only asks on every call. <!-- verify: from connector-hub.md (an HTTP server's client runs in Nandi on the host); not tried with a real database server -->

A database MCP server that connects with a raw driver (most local ones do) hits the same wall as an agent. Nandi runs a stdio server in its connectors container, which has the same single way out.

### Not yet

Database connectors and network shares are planned, with no date.

- ❌ Raw database ports from an agent or a stdio MCP server.
- ❌ A database password given to an agent without going through HTTP.
- ❌ A database connector with its own SQL approval card ("this query changes data").

When these arrive, a specialized agent will follow the shape below. The image step is the same today:

| Part               | Choice                                                                                                                                              |
| ------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------- |
| Base image         | **Your own image**, for example `python:3.12-slim` with `psycopg` installed, or an image with `oracledb`. It needs a shell and Python 3.10 or later |
| Network allow list | `db.example.com:5432` (the port is part of the rule)                                                                                                |
| Credentials        | Not available yet. Do not work around it                                                                                                            |

---

## 6. Add an MCP server

An MCP server is a program that gives an agent tools: Linear, Slack, Jira, a database. A stdio server runs in Nandi's connectors container and reaches only the hosts you list. An HTTP server is called by Nandi on your computer.

### Add one by hand

1. Open **Library › Installed** and press **Add MCP server**.
2. Give it a **Name**. Choose **How it runs**: **Address (HTTP)** or **Command (npx, uvx, docker run)**.
3. For an address, type it (`https://...`). If the server signs in with OAuth, tick **It signs in with OAuth**. For a command, type the command. Nandi pins an exact version before it runs it and tells you which.
4. Under **Hosts it may reach**, list one host per line. Everything else is blocked. An address's own host is added for you.
5. Add **Environment variables** or **Headers** the server needs. The values go to your keychain, never into a file.
6. Press **Check**. Nandi starts the server once and lists its tools.
7. Tick the tools that only read. Ticks the server suggested are on: check them. Every other tool asks on every call.
8. Press **Add server**.

A program installed on this computer, a folder on your disk, or a server on `localhost` shows **Needs this computer** and never runs.

### Import from Claude Code

1. Press **Find in Claude Code** (Nandi also offers it once by itself). It lists servers from your Claude Code settings, Claude Desktop's settings and `.mcp.json` in your shared folders.
2. Each one is **Needs review**. Press **Review**, check it, and press **Add server**. Its keys move to your keychain then.

Nothing found this way runs or gets access until you review it and add it.

### Sign in

- **API key or header.** Type it in the masked field. It is saved to your keychain.
- **OAuth.** A server that signs in through the browser shows **Sign in** in the list. Finish signing in in your browser, then press **Check tools**. The sign-in stays in your keychain and renews itself. It works only with a server that offers dynamic client registration; for any other, Nandi says it can't sign in to it yet.

### What the agent can then do

No agent has the server when you add it. Each server in the list shows **Ready**, **Needs sign-in** or **Failing**, its tools and the agents that have access. A server that fails to start also shows on Inbox.

### Approvals you will see

An agent's first call asks: "<agent> asks for access to <server>". Choose **Allow once**, **Allow for this agent** or **Don't allow**. A tool you didn't mark read-only asks on every call, unless you grant it.

- ✅ Add a server with only the hosts it needs.
- ❌ Paste a token into the chat or into the command line. Use the masked field.

How it works: [Other services (MCP servers)](./userguide.md#tools-connectors-and-pilots).

---

## 7. Other common setups

| Setup                  | Where                                                                                                                                         | Read                                                                                       |
| ---------------------- | --------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------ |
| **GitHub**             | **Sign in with GitHub** in the connector's Setup, or **Settings › Account**                                                                   | [GitHub](./userguide.md#tools-connectors-and-pilots). Posting a review always asks         |
| **AWS (SSO)**          | Run `aws sso login`, then set the profile and region in the AWS connector's Setup. **Settings › Cloud credentials** holds the account sign-in | [AWS](./userguide.md#tools-connectors-and-pilots). Credentials stay on your computer       |
| **Email**              | **Settings › Email**, **Connect Outlook** or **Connect Gmail**                                                                                | [Connect your email](./userguide.md#connect-your-email). Nandi never sends or deletes mail |
| **Calendar and files** | The two ticks under **Connect Outlook** or **Connect Gmail**                                                                                  | [Your files and calendar](./userguide.md#your-files-and-calendar). Read-only               |
| **Backups to S3**      | The **Personal Backup** pack and the S3 Backup connector                                                                                      | [S3 Backup](./userguide.md#tools-connectors-and-pilots)                                    |

AWS and GitHub calls run on your computer, so their tokens never reach an agent's container.

An agent can ask the AWS connector who it runs as, make read-only AWS calls (list, describe, get), and make any other call. Every call that is not read-only waits for your approval, and the agent must say why. Nandi refuses calls that would hand a secret or a login token to an agent, such as reading a Secrets Manager value.
