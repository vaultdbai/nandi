# Build Nandi for Your Company

Build Nandi with your company's own sign-in apps for Outlook, Google and GitHub, and your own relay, then share the installer inside your company.

A plain build from source works without any of this. It just leaves Outlook and Google sign-in off.

## What a Build Can Carry

Each value is baked in at build time (`option_env!`). Leave one empty to leave that feature off.

| Setting                      | Turns on                                                          | Get it from                                            |
| ---------------------------- | ----------------------------------------------------------------- | ------------------------------------------------------ |
| `NANDI_MICROSOFT_CLIENT_ID`  | Outlook mail, calendar and OneDrive                               | [Microsoft Entra](#outlook-microsoft-entra)            |
| `NANDI_GOOGLE_CLIENT_ID`     | Gmail, Google Calendar and Drive                                  | [Google Cloud](#gmail-calendar-and-drive-google-cloud) |
| `NANDI_GOOGLE_CLIENT_SECRET` | The same; Google asks for it even from desktop apps               | The same Google client                                 |
| `NANDI_GITHUB_CLIENT_ID`     | GitHub sign-in with your own app. Empty uses Nandi's own          | [GitHub](#github-optional)                             |
| `NANDI_DEFAULT_RELAY_URL`    | Your relay, offered on first run                                  | Your `nandi-relay` server                              |
| `NANDI_RELAY_JOIN_CODE`      | The code a fresh install joins your relay with                    | Your relay's join code                                 |
| `NANDI_ORG_POLICY_PUBKEY`    | Pinned Ed25519 public key that verifies `managed-policy.yaml.sig` | `nandi keygen --key keyring:org-policy`                |

The full list is `BUILD_ENV` in `src-tauri/build.rs`. Leave `NANDI_TRIAL_GATEWAY_URL` and `NANDI_PUBLIC_RELAY_URL` unset: they are VaultDB's.

**API keys are never baked in.** Each person adds their own model key in Settings, and it goes to their OS keyring. Better still, they sign in with your company's identity (Claude Team or Enterprise, AWS SSO through Bedrock). A key inside an installer can be read by anyone who has the installer.

| ✅ Do                                            | ❌ Don't                                                 |
| ------------------------------------------------ | -------------------------------------------------------- |
| Client IDs in `.env.local`                       | API keys, passwords or `NANDI_RELAY_SECRET` in any build |
| Each person's key in their app, or company SSO   | One shared key for everyone                              |
| Your own updater key, or updates off (see below) | Your build updating itself to the public release         |

## Steps

1. Register the apps you need (below).
2. Copy `.env.example` to `.env.local` at the repo root and fill it in. Git ignores `.env.local`. A value set in the environment wins over the file. If you built before the file existed, run `cargo clean -p nandi --manifest-path src-tauri/Cargo.toml` once. After that, every change to the file is picked up.
3. Turn the public updater off, or point it at your own (next section).
4. Build:

   ```powershell
   pnpm install
   pnpm tauri build --config src-tauri/tauri.company.conf.json
   ```

5. The installers are in `src-tauri/target/release/bundle/`: `nsis/*.exe` and `msi/*.msi` on Windows, `dmg/` on macOS, `appimage/` on Linux. Build on each OS you need. Share them on your intranet, a file share, or through Intune or Jamf.

Check it: open the build, then **Settings › Email**. A provider whose ID the build lacks says "Not available in this build".

## Updates

The public build updates itself from `github.com/vaultdbai/nandi`. Left as it is, your build would replace itself with the public one, and lose your IDs. Make `src-tauri/tauri.company.conf.json` (your own file; it is merged over `tauri.conf.json`):

**Updates off.** You ship each new version yourself:

```json
{
  "bundle": { "createUpdaterArtifacts": false },
  "plugins": { "updater": { "endpoints": [] } }
}
```

The app's update check then fails quietly and never offers anything.

**Your own updates.** Make your own key with `pnpm tauri signer generate -w company-updater.key`, and keep it in a vault, never in the repo. Put its public key and your own address here:

```json
{
  "plugins": {
    "updater": {
      "endpoints": ["https://intranet.example.com/nandi/latest.json"],
      "pubkey": "<the contents of company-updater.key.pub>"
    }
  }
}
```

Build with `TAURI_SIGNING_PRIVATE_KEY` (and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`) set to that key. Then publish the installers, their `.sig` files and a `latest.json` at that address. `.github/workflows/release.yml` shows how VaultDB builds `latest.json`.

The installer isn't code-signed unless you sign it. Windows then says "unknown publisher". Sign it with your company's certificate, or tell people to choose **More info › Run anyway**.

## Outlook (Microsoft Entra)

An Entra admin, or anyone allowed to register apps, does this once:

1. [Entra admin center](https://entra.microsoft.com) › **App registrations › New registration**. Name it `Nandi`.
2. **Supported account types:** _this organizational directory only_ for your company alone, or _any directory and personal accounts_ for both.
3. **Register.** Then **Authentication › Add a platform › Mobile and desktop applications** › `http://localhost`. Not Web, not Single-page application.
4. **Authentication › Allow public client flows: Yes › Save.**
5. **API permissions › Microsoft Graph › Delegated:** `User.Read`, `Mail.Read`, `Calendars.Read`, `Files.Read`, `Files.Read.All`, `offline_access`. **Grant admin consent** so nobody is asked one by one.
6. **Overview** › copy **Application (client) ID** into `NANDI_MICROSOFT_CLIENT_ID`. No secret is needed.

Sign-in errors and their fixes: [email.md › When sign-in fails](email.md#when-sign-in-fails).

## Gmail, Calendar and Drive (Google Cloud)

1. [Google Cloud console](https://console.cloud.google.com) › a new project.
2. **APIs & Services › Library:** enable **Gmail API**, **Google Calendar API** and **Google Drive API**.
3. **OAuth consent screen:** **Internal** (Google Workspace, your company only) needs no review. Add the scopes `gmail.readonly`, `calendar.readonly` and `drive.readonly`.
4. **Credentials › Create credentials › OAuth client ID › Desktop app.**
5. Copy the client ID into `NANDI_GOOGLE_CLIENT_ID` and the secret into `NANDI_GOOGLE_CLIENT_SECRET`. Google treats a desktop app's secret as public, so it may sit in the build. Nandi signs in with PKCE.

An **External** consent screen works too, but until Google verifies it, only the test users you list can sign in.

## GitHub (Optional)

1. GitHub › your organization › **Settings › Developer settings › OAuth Apps › New OAuth App**.
2. Any homepage and callback URL (device flow doesn't use them). **Register**.
3. **Enable Device Flow** › **Update application**.
4. Copy the **Client ID** into `NANDI_GITHUB_CLIENT_ID`. No secret is needed.

Details: [github-auth.md](github-auth.md).

## Your Own Relay (Optional)

Run `nandi-relay` for your team, then set `NANDI_DEFAULT_RELAY_URL` (for example `wss://relay.example.com/relay`) and `NANDI_RELAY_JOIN_CODE`. A fresh install offers to join it, and never joins without the person's yes. How the build's relay is used: [relay-defaults.md](relay-defaults.md). Nandi works fully without any relay.

## Managed Policy Document (Admin-Forced)

When `NANDI_ORG_POLICY_PUBKEY` is set in `.env.local`, every build fails closed unless an IT-signed `managed-policy.yaml` and `managed-policy.yaml.sig` sit in the OS-protected directory:

| OS      | Location                                                            |
| ------- | ------------------------------------------------------------------- |
| Windows | `%ProgramData%\Nandi\managed-policy.yaml` (+ `.sig`)                |
| macOS   | `/Library/Application Support/Nandi/managed-policy.yaml` (+ `.sig`) |
| Linux   | `/etc/nandi/managed-policy.yaml` (+ `.sig`)                         |

1. Create an org policy signing key once (keep it in your vault or OS keychain):

   ```powershell
   nandi keygen --key keyring:org-policy
   ```

2. Put the printed `ed25519:...` public key in `.env.local` as `NANDI_ORG_POLICY_PUBKEY`.
3. Write `managed-policy.yaml`:

   ```yaml
   version: 1
   org: Acme Corp
   expires_at: '2027-12-31T00:00:00Z'
   features:
     companion: false
     personal_notes: false
   pilots:
     visible_browser: false
   approvals:
     phone_pairing: deny
     auto_approve: deny
     delegation_automations: deny
   models:
     trial: false
   registries:
     public: false
   secrets:
     lock_box_phrase: optional
     always_allow_signin: deny
   dependencies:
     install:
       docker:
         windows: https://portal.acme.example/docker-desktop
         macos: https://portal.acme.example/mac/docker-desktop
       wsl:
         windows: https://portal.acme.example/wsl
   rules:
     tools:
       ask: [shell, write_file]
   ```

4. Sign it (writes `managed-policy.yaml.sig` next to the file):

   ```powershell
   nandi sign --kind policy --file managed-policy.yaml --key keyring:org-policy
   ```

5. Deploy both `managed-policy.yaml` and `managed-policy.yaml.sig` read-only to standard users with Intune, Jamf, or SCCM alongside the `.msi`/`.exe`.
6. Verify local audit logs at any time with `nandi audit verify`.

Lock the folder down before any user can create it. On Windows, run as an administrator (your Intune or SCCM script can do the same):

```powershell
New-Item -ItemType Directory -Force "$env:ProgramData\Nandi"
icacls "$env:ProgramData\Nandi" /setowner Administrators /T
icacls "$env:ProgramData\Nandi" /inheritance:r /grant:r "Administrators:(OI)(CI)F" "SYSTEM:(OI)(CI)F" "Users:(OI)(CI)RX"
```

Run the `/setowner Administrators /T` line again after every policy update: on client Windows, a file an elevated admin copies in is owned by that admin's own account, and Nandi refuses it. Nandi also refuses the folder or a file when an access rule lets Users, Authenticated Users, Everyone, INTERACTIVE or the person running Nandi write, append, delete, or change its permissions or owner.

On macOS and Linux, the folder and files belong to `root` and only `root` can write them.

Nandi refuses, and blocks runs with the reason:

| Refused                                                         | Why                                       |
| --------------------------------------------------------------- | ----------------------------------------- |
| A folder or file not owned by Administrators or SYSTEM (`root`) | A standard user could have written it     |
| A link or junction for the folder or a file                     | It could point at a file the user made    |
| A policy without `expires_at`                                   | A leaked old policy would work forever    |
| A `version` lower than the highest this computer used           | An older, looser signed policy swapped in |

Raise `version` with every change you sign. The highest version is kept in the user's own `state.db`, so it is a tripwire behind the locked folder, not a guarantee: the folder's permissions are what stop an older policy being swapped in.

`registries.public: false` is one switch: it hides the public pack registries and refuses public pip and npm (`pypi.org`, `registry.npmjs.org`) to agents. With a company registry set on this computer, those public hosts are refused anyway. `.nandi/policies/managed-org-policy.md` is reserved: a user file with that name is refused.

A build without `NANDI_ORG_POLICY_PUBKEY` never reads the file: anyone can create a folder under ProgramData, so an unsigned file proves nothing.

Any missing, unsigned, tampered, or expired file blocks agent runs and explains why until IT fixes it. Admins can tighten or update the policy without rebuilding the installer.
