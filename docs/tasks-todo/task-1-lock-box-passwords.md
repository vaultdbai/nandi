# Lock Box: Passwords From a CSV, Its Own Lock, Browser Sign-in (0.3.4)

Owner ask (2026-11-27): import passwords from a CSV into the Lock box, give the Lock box its own password to unlock before use, and let the browser sign in with them. Serves **trust** (secrets the agent uses but never sees).

## Today

The Lock box holds API keys. The egress proxy adds one as an HTTP header to a request for its bound site (`lock_box::release`). Nothing types a password into a page. Values live in the OS keychain (`nandi.lockbox.<name>`), rules in `state.db`.

## What Is New

| Piece                  | What it does                                                                                                                   |
| ---------------------- | ------------------------------------------------------------------------------------------------------------------------------ |
| **Passwords**          | A login kind: site, username, password. Bound to its site like a key                                                           |
| **Import a CSV**       | Chrome, Edge, Firefox, Bitwarden and 1Password exports (`url,username,password`). Read on the host, never kept as a file       |
| **The box's own lock** | A Lock box password, asked to unlock the box for a set time. Locked: no release at all (see Encryption)                        |
| **Browser sign-in**    | A browser tool `fill_login {site}`: the host types the username and password into the page's fields. The model never sees them |

## Encryption (owner, 2026-11-27: "a password, and nothing a quantum computer can break")

Only symmetric crypto with 256-bit keys, which stays safe against quantum computers (Grover's search halves it to 128 bits of work; Shor's attack breaks only public-key crypto, and the box uses none).

| Layer             | What                                                                                                                                                  |
| ----------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------- |
| The box key       | 32 random bytes, made once. Never stored in plain form                                                                                                |
| Your password     | Argon2id (256 MiB, 3 passes, a random salt) turns it into a 256-bit key that wraps the box key (XChaCha20-Poly1305)                                   |
| A recovery phrase | 24 words (256 bits), shown once, wraps the box key too. The only way back from a forgotten password                                                   |
| Each secret       | Sealed with the box key (XChaCha20-Poly1305, a random 192-bit nonce, the name and site as associated data)                                            |
| Where             | The sealed secrets in the keychain or `state.db`; without the password or phrase they are noise. Unlocked: the box key only in memory, zeroed on lock |

What still breaks it: a weak password (it needs 12+ characters or 5+ words), or malware on the unlocked computer. No design protects against those, so the doc and the Settings screen say so.

Existing API keys move into the sealed box on the first unlock (a migration, with its upgrade test).

## Owner Decisions (2026-11-27)

- **Unlocking takes the box password, then a second step:** Windows Hello (face, fingerprint or the computer's PIN; `lock_box::unlock::SystemUnlock`) when this computer has it, else Approve with the PIN on a paired phone (A). B (the phone holds half the key) is not planned.
- **Unlocked for 15 minutes**, changeable in Settings.
- **Sign-in asks first**, on the computer: Allow once, or Always allow <agent> to sign in to <site>. Granted trust is listed and removable.
- Neither Windows Hello nor a paired phone: the password alone unlocks, and Settings says pairing a phone adds the second step (proposed, owner to confirm).

## Questions for the Owner (answered above)

1. **The box's password vs Windows Hello.** Replace the OS prompt, or ask both (password, then Hello)?
2. **How long it stays unlocked:** 15 minutes, until Nandi closes, or a choice?
3. **Forgotten password and lost phrase:** the secrets are gone for good (the price of nothing being able to break in). Agreed?
4. **Sign-in approval:** every `fill_login` asks first (like Ask each time), or follows the password's lock level?
5. **A second factor: your paired phone** (owner, 2026-11-27: "maybe 2FA with the paired phone to unlock"). Two ways:
   - **A. The phone approves.** Password on the computer, then Approve with the PIN on the phone. Simple; the phone check is in code, so malware that has your password could skip it.
   - **B. The phone holds half the key.** The box key is wrapped by your password **and** a 256-bit share kept only on the phone; unlocking sends the share, sealed. Real 2FA in the math. Costs: the phone pairing's key exchange is classic (X25519), so it needs a quantum-safe hybrid (X25519 + ML-KEM-768) first; and unlocking needs the phone and the relay, so the recovery phrase is the way in without them (the relay stays optional).

## Rules That Don't Change

- A value never reaches the model, a log, a run record, the gold copy, the relay or a backup.
- A password fills only on a page whose host matches its site exactly (the same matching as keys: no lookalikes).
- The CSV is deleted from memory after import; Nandi offers to delete the file.

## Slices

1. Passwords in the Lock box (domain, store, Settings), CSV import with tests on each export format.
2. The box's own lock: set, unlock for a time, lock now; release refused while locked.
3. `fill_login` in the browser pilot: host match, approval, a live test against a local sign-in page.

## Build Spec (2026-11-27)

### Slice 1: the sealed box and passwords

**Done (2026-11-27).** Built as specified: `domain/lock_box_vault.rs`, `domain/password_csv.rs`, `lock_box/vault.rs`, `lock_box/passwords.rs`, migration 016, Settings › Lock box (`LockBoxVault.tsx`, `LockBoxPasswords.tsx`). Choices made while building:

- `<kind>` in the associated data is what the sealed value is: `key`, `password` or `username` (not a key's kind, so changing a key's kind doesn't need the box open).
- The username is sealed in `lock_box_passwords.username`; the password in the keychain entry `nandi.lockbox.login.<32 hex>`.
- The phrase's 256 bits go through Argon2id too, with their own salt, so the header keeps one cost.
- Reset deletes keys' rules too, not only values: a key without its value can't be used.
- Adding a key needs the box set up and unlocked, like a release.
- The second step goes between `vault::open_with_password` and `keep_open`.

- **Crates:** `chacha20poly1305` (XChaCha20-Poly1305), `argon2` (already in), `zeroize`, `bip39` (English wordlist, 24 words). RustCrypto or MIT/Apache only.
- **Header** in `state.db` (migration 016, `lock_box_vault`, one row): Argon2id salt and parameters (256 MiB, 3 passes, 1 lane; lower only in tests), the box key wrapped by the password key and by the phrase key, each with its nonce, `created_at`. Never a key in plain form.
- **Values** stay in the keychain entry `nandi.lockbox.<name>`, now sealed: `v1.<nonce b64>.<ciphertext b64>`, associated data `nandi.lockbox|<name>|<kind>`. Setting up the box seals every existing key in place.
- **Unlocked state:** the box key in memory only (`Zeroizing`), for 15 minutes (a setting, 1 to 240), then dropped. Lock now and quitting drop it.
- **Release** (`lock_box::release`) refuses while the box isn't set up or is locked, with a calm "Unlock the Lock box" reason. The per-key lock levels (Open, Ask each time, Locked) still apply after that.
- **Setup:** Settings › Lock box asks for a password (12+ characters, or 5+ words), shows the recovery phrase once and asks for 3 of its words back.
- **Forgotten password:** the phrase sets a new one. Lost both: Reset deletes every Lock box value (it says so, typed confirm).
- **Passwords:** a new kind beside keys: site (bound host, same matching as keys), username, password. The username is sealed too.
- **CSV import:** columns found by header, case-insensitive: `url`/`login_uri`/`website`, `username`/`login_username`/`email`, `password`/`login_password`, optional `name`/`title`. Chrome, Edge, Firefox, Bitwarden and 1Password exports. Read on the host into memory, preview (site, username, never the password), then import; duplicates by site and username are updated after a confirm. Rows without a valid https site are listed as skipped. Offers to delete the file after.
- **Tests:** seal and open round trip, wrong password, tampered ciphertext and swapped associated data fail, phrase recovery, each CSV format, release refused while locked, the migration's upgrade test.

### Slice 2: the second step

After the password: Windows Hello (`unlock::SystemUnlock`) if available; else Approve with the PIN on a paired phone (an approval only the phone answers, `own_devices`); else the password alone, and Settings suggests pairing a phone.

**Done (2026-11-27).** `lock_box/second_step.rs`; the phone's item through `own_devices::inbox::AppInbox`. Choices made while building:

- The phone's item lives in memory, not in `approvals`: the computer's Inbox never lists it, so only the phone can answer. It waits 3 minutes.
- A phone with no relay connection: the unlock is refused at once (no fallback to the password alone), and the message points to the recovery phrase.
- Setting up and recovering with the phrase open the box without a second step.
- The phone page needs no change to answer it: it is listed as an ordinary approval (title `lock_box_unlock`). A friendlier label on the phone is in [own-devices.md](../developer/own-devices.md#unlocking-the-lock-box), for `vaultdb-web`.

### Slice 3: browser sign-in

A browser tool `fill_login {site}`: the host fills the page's username and password fields when the page's host matches the password's site exactly. The model never sees either value. Each fill asks first on the computer: Allow once, or Always allow <agent> to sign in to <site> (kept per agent and site, removable). A live test signs in to a local test page in the headless browser.

**Done (2026-11-27).** `pilots/fill_login.rs`, `lock_box/sign_in.rs`, `lock_box_sign_ins` in migration 016 (not released yet). Choices made while building:

- The tool is `browser_fill_login`, beside Playwright's `browser_*` tools, in both browser pilots.
- Its card is the Lock box's, asked while the call runs (like a key's Ask each time), not the call gate's: `Action::SignIn` needs no approval before the call.
- Several passwords saved for one site: refused ("keep one"); the agent can't pick a username it never sees.
- A phone's run: refused unless always allowed (like a key that asks first).
- The live test (`fill_login_check`, ignored) uses the visible `browser` pilot, like `browser_launch_check`: the headless one needs Docker. It serves https with a self-signed certificate (`rcgen`, dev only) that a test-only switch lets the browser accept. A local page can't be a saved https site on port 443, so after checking the tool refuses it, the test drives the fill on the page directly (`browser::fill_page`). It passes on this machine.
