# Corporate Laptop Test (0.3.7)

A hand test of the 0.3.7 corporate fixes on a company laptop: a proxy, a company package registry, company AWS sign-in and a company Docker image. Anyone can run it. It takes about two hours.

For each step, write **pass** or **FAIL** with a short note and a screenshot of any error. Send the notes and the app log (**Settings › This computer › Open logs folder**, or `~/.nandi/logs/`) back to the team.

## Before You Start

| Need                                                                | Check                                                                                  |
| ------------------------------------------------------------------- | -------------------------------------------------------------------------------------- |
| Windows, macOS or Linux laptop                                      | The one people really use at work                                                      |
| Docker Desktop (or another engine) running                          | `docker info` answers                                                                  |
| Node 22+, pnpm, Rust (from `rust-toolchain.toml`)                   | Only for building from source                                                          |
| A company package registry token (JFrog or similar)                 | A read token for pip and npm                                                           |
| The company AWS sign-in tool                                        | It works in a terminal on the laptop (`aws sts get-caller-identity` with your profile) |
| A company Docker image                                              | One you can `docker pull`                                                              |
| An internal site that asks for a username and password (basic auth) | Optional                                                                               |

Use a throwaway home so your real data stays untouched: set `NANDI_HOME` to an empty folder before starting (PowerShell: `$env:NANDI_HOME = "D:\nandi-test"`).

## The Tests

### 1. Build and start

1. `git pull` on `main`, then `pnpm install` and `pnpm run tauri:dev`.
2. **Expected:** the app starts. No `spawn EINVAL` anywhere. If something fails (a download, an install, a container), an error shows on screen with what to do, not only in the log.

### 2. Agent with a company image and a folder

1. Create an agent. Under **Image**, choose **Your own image** and type your company image. Add a folder.
2. Press **Build and test**, then save. Close the agent and open it again.
3. **Expected:** the image and the folder are still there. The test says the image works. A chat with the agent can run a command from your image (for example `python --version`).

### 3. Install and test Claude Code

1. **Settings › Models & runtimes › Coding agents**: install Claude Code, sign in, press **Test**.
2. **Expected:** it installs through the company proxy or registry and the test passes. Antigravity shows a note (no headless CLI yet). Gemini shows "Not supported yet".

### 4. Company package registry

0. In first-run setup (or **Settings › Account › Run setup again**) the **Company registries** step comes after Computer. **Expected:** the fields hold your company's addresses from `~/.npmrc`, `pip.conf` and `~/.docker/config.json`, each with a "Found in" hint, no token or password shown; Skip for now continues with nothing saved. Needs relay: no.

1. On a laptop already set up for the company registry (`~/.npmrc`, `pip.conf` or `pip.ini`, or `uv.toml` with the registry and a token), open **Settings › Package registries** without changing anything.
2. **Expected:** "Found on this computer" lists pip and npm with their addresses and the file each came from. A token is mentioned only as "used by Nandi's proxy only", never shown.
3. In an agent's chat, ask it to `pip install requests` and `npm install left-pad` (also a `@scope/` package if your `.npmrc` has `@scope:registry`). The agent's `network.allow` may name only `pypi.org` and `registry.npmjs.org`.
4. **Expected:** both install from your registry with no setup in Nandi. Ask the agent to print its environment and its `pip.conf` and `.npmrc`: the token is not in any of them. A `curl https://pypi.org` from the agent is refused ("this computer uses the company pip registry; Nandi sends pip there").
5. Now add the pip and npm addresses in the form and put a token in the Lock box as a **Token**. **Expected:** the form wins over the found settings, and the found list says "Overridden by the registry below."
6. Run `uvx` and `yarn` (2 or later) commands through a connector or agent. **Expected:** they use the same registry.
7. If your registry's certificate is signed by a company CA, make sure `cafile` (npm), `cert` (pip) or `SSL_CERT_FILE` (uv) names its PEM file, or type the path in **Company CA** in the form. **Expected:** "Found on this computer" shows "Company CA: <path>, from <file>". In an agent, `curl https://<your registry host>/` and `pip install` work with no certificate error, and `node` installs too (`NODE_EXTRA_CA_CERTS` is set). `/etc/nandi/company-ca.pem` is there and read-only.
8. Point the CA at a file that holds a private key. **Expected:** Settings says why it isn't used ("It holds a private key"), saving it in the form is refused, and agents don't get it.
9. For a registry whose token came from a file ("A token is used by Nandi's proxy only"), unlock the Lock box and press **Move to Lock box**. **Expected:** a toast names the new entry (for example `npm-artifactory.example.com`); the Lock box lists it for Package registries only, on that registry's site; the form now names it; the file on disk is unchanged; the token is not shown anywhere. **Test** on the registry passes.
10. With public npm blocked and the npm registry set, start a chat on a `claude:` model for the first time. **Expected:** the Claude Agent SDK installs through the company registry (no direct npm traffic); if it fails, the message names the company registry and points to Settings › Package registries › Test.
11. Set the npm registry to `https://registry.npmjs.org/` and save. **Expected:** it saves (a company may keep private packages there). **Test** with a failing login says: "This is the public npm registry. If your company uses Artifactory or Nexus, put its URL here; otherwise clear it." With a wrong entry on a company registry, **Test** says how the entry was sent (HTTP basic, or the header and prefix) and the usual fix.

### 5. Lock box

1. Add one entry of each kind: **Login**, **API key**, **Token**, **SSH key**, **Note**. Give the Login a username, password and website.
2. Reveal one, then lock the box.
3. **Expected:** the list is clear, the reveal hides again when the box locks, and an agent never sees the values.

### 6. Basic-auth login (optional)

1. Save a **Login** for an internal site that asks for a username and password. Allow the agent to use it, and add the site to its allowed sites.
2. Ask the agent to open the site and read the page title.
3. **Expected:** it gets in. The password never shows in the chat, even if the site prints it back. The same login is not sent to any other site.

### 7. Settings for each agent's container

1. In the agent's settings, under **Environment variables**, add `DEVELOPMENT=true`. Then try to add `PATH=/tmp`.
2. **Expected:** the agent sees `DEVELOPMENT=true`. `PATH` is refused with a reason.

### 8. AWS with your company sign-in

1. Sign in with the company AWS tool in a terminal on the laptop.
2. In the agent's settings, under **AWS**, pick your profile, set **How this agent reaches AWS** to **Short-lived keys**, and set a role. Leave **Allow changes** off.
3. Ask the agent to run `aws s3 ls` and `aws sts get-caller-identity`. Then ask it to create an S3 bucket.
4. Switch to **Proxy** and ask it to list CloudWatch log groups, Batch jobs and this month's cost.
5. **Expected:**
   - The read commands work.
   - The bucket creation is refused, or shows an approval card with the full request.
   - Denying the card stops it.
   - No AWS keys or SSO cache files are inside the container. Check `~/.aws` in the container and the agent's environment.

### 9. Browser research

1. Allow an agent the browser and a few sites. Ask it to research something across several pages.
2. **Expected:** you approve once (or press **Always allow**), not on every click.
3. Ask it to open an internal site that shows the browser's own username and password box (basic auth), or a form that needs a value you haven't given it.
4. **Expected:** it doesn't guess. Nandi brings the browser forward and the Inbox says "Your turn in the browser" with exactly what to type. You sign in or fill it in and press **Done**; the agent reads the page again and carries on. **Skip** makes it stop and say what's left.

### 10. Child chats and "where am I"

1. In one long chat, ask the agent to hand part of the work to another agent, then ask a follow-up about that part.
2. Ask: "Which chat is this, who started it, and what are you allowed to do?"
3. **Expected:** the follow-up continues the same child chat instead of making a new one. The agent answers the question correctly and briefly.

### 11. New folders on disk

1. With a chat open, create a folder inside a mounted folder (in Explorer, or by `git pull`).
2. Ask the chat to list it straight away.
3. **Expected:** the new folder is found without restarting.

### 12. Docker trouble

1. Quit Nandi. Run `docker network rm nandi-agents` (only if no other Nandi is running), then start Nandi and run an agent.
2. **Expected:** Nandi creates the network again, or shows the "network" help with the steps. It never shows a bare "network doesn't exist".

### 13. Token use

1. Run a long chat (20 or more turns, with tools).
2. **Expected:** answers stay short. A tool that fails the same way three times in a row is stopped, not retried forever.

### 14. AWS connector: whoami, read and write

1. Add the **AWS** connector with your profile and region, and give it to an agent.
2. Ask the agent: "Who am I on AWS?" Then: "List my EC2 instances" and "Describe the log groups that start with /aws/lambda".
3. Ask it to read a Secrets Manager secret, then to run `aws configure`.
4. Ask it to add a tag to one S3 bucket.
5. **Expected:**
   - `aws.whoami` shows the account and role you signed in with.
   - The reads answer with no approval card.
   - The secret read and `configure` are refused with a clear reason.
   - The tag change shows an approval card with the full request and the agent's reason, every time. Denying it stops it.

### 15. Load on the laptop

1. Open Task Manager (or Activity Monitor). Run a chat with several tool calls.
2. Leave Nandi minimised for 10 minutes.
3. **Expected:**
   - With a Bedrock, gateway or API-key sign-in, no `node` or `claude` processes start for the chat.
   - With a Claude subscription sign-in, at most two `claude` processes run at once.
   - While minimised, no `docker`, `claude --version` or PowerShell processes keep appearing.

### 16. Writing files: work folder, shared folders, My notes

Before this step, get the new runtime image: `docker pull ghcr.io/vaultdbai/nandi-runtime:sandbox-7` (the one from step 2's day may be older).

1. Give an agent two folders: one **Read and write**, one **Read only**. In its chat ask, one at a time: "Write hello.md in your work folder", "Write hello.md in <the writable folder>", "Write hello.md in <the read-only folder>". The first two don't ask. On the read-only folder's card press **Allow once**; ask again for another file and press **Always for this folder**.
2. In a chat with Nandi, say "Remember: I prefer short answers".
3. **Expected:**
   - The work folder file is in `~/.nandi/local/work/<agent-id>/`, and the writable folder's file is in that folder on disk.
   - The read-only folder's writes land after the card. After **Always for this folder**, Settings › Connector access lists "Shared folder <name>", and a new run writes there without asking. **Don't allow** fails the write with the reason on the tool card.
   - Nandi's note shows on **My notes**.
   - Any tool that fails shows its reason in red in the chat, never only "Failed" or nothing.

### 17. Internal sites by name (retest)

Use an internal site whose name points to an office address (`10.x`, `172.16-31.x`, `192.168.x`), like `wiki.corp.example`.

1. In the agent's allowed sites, add the exact name only (`wiki.corp.example`), not its IP. Ask the agent to read a page on it.
2. Replace the rule with a wildcard (`*.corp.example`) and ask again.
3. Put the exact name back. Save a **Login** for the site with **Use for HTTP basic auth by agents** on, allowed for this agent. Ask the agent to read a page that needs the login.
4. Lock the Lock box and ask again.
5. Ask a second agent, not on the login's list, with the same allowed site.
6. Ask the first agent to read `http://localhost:<port>` or a name that points to `127.0.0.1`.
7. **Expected:**
   - Step 1 works without adding the IP.
   - Step 2 is refused: "… an internal address. Add the exact name … or name the IP in network.allow".
   - Step 3 gets in. The password never shows in the chat, even if the site prints it back. The decision log shows the login used for that agent and site.
   - Step 4 reads the page without the login and says a saved login exists but the Lock box is locked.
   - Step 5 reads without the login and says nothing about it.
   - Step 6 is refused unless the allowed sites name `127.0.0.1:<port>` itself.

## Reporting

| Step | Result | Note |
| ---- | ------ | ---- |
| 1    |        |      |
| 2    |        |      |
| 3    |        |      |
| 4    |        |      |
| 5    |        |      |
| 6    |        |      |
| 7    |        |      |
| 8    |        |      |
| 9    |        |      |
| 10   |        |      |
| 11   |        |      |
| 12   |        |      |
| 13   |        |      |
| 14   |        |      |
| 15   |        |      |
| 16   |        |      |
| 17   |        |      |

Never paste tokens, passwords or AWS keys into the notes. Redact company names and hosts if the report leaves the company.
