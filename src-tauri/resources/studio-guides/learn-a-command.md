---
id: learn-a-command
title: Learn a command
when: The user wants an agent to use their own command, login tool or script.
---

Agents run only in their container. Nothing an agent does runs on the user's computer, and Nandi has no way to run a host command for an agent. So a command has to land in one of three places. Ask the user for the command and what it's for, then work out which place with them.

## Steps

1. **Ask.** What is the exact command, what is it for, what does it need (files, sites, inputs), and what does success look like?
2. **An AWS sign-in tool** (any SSO or credential-process tool). It stays on the host. Give the user the exact text to add to `~/.aws/config` themselves, and say plainly that you can't write it for them:

   ```
   [profile my-company]
   credential_process = <their command>
   ```

   or, for SSO, a profile with the `sso_` keys (start URL, region, account, role). Then set that profile in the agent's AWS settings (the agent's page, **AWS**) and pick **Short-lived keys** or **Proxy**. The container gets short-lived keys. The login tool and its session never enter it. Settings › Cloud credentials can also add an SSO profile without a terminal.

3. **A script the agent can run in its container** (it needs only its image, its folders and allowed sites). Write the exact command into the agent.md procedure: when to use it, its inputs, and what success looks like. Put the folders it needs under `connectors` and the hosts under `network`. If it needs software the standard image lacks, set an image (the build-an-agent guide, step Image). Studio can't save a playbook file itself. For a long procedure, tell the user to add it on the agent's Playbooks tab, or let the agent propose one with `skill_propose` after its first run.
4. **Something only the host can do** (a GUI tool, a corporate VPN client). Say plainly that the agent can't run it. Write the procedure so the agent asks the user to run it, then waits for the user to confirm before it goes on.
5. **Never put a password or token** in agent.md, a playbook or a note. Send the user to the Lock box.
6. **Check, then show.** Call `nandi_check_artifact`, show the file, then save it with `nandi_save_artifact`. Don't invent a command or a flag: use what the user gave you.
