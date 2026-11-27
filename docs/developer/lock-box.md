# Lock box

Keys and passwords agents can use but never see. **An agent can use a key, but never sees it, and a key works only at the place it belongs to.** The rules are enforced in code when a key is released, never in a prompt. The box has its own password: until it is set up and unlocked, nothing is added or released.

## Where things live

| What                                                                           | Where                                                                                                   |
| ------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------- |
| A key's value, a password                                                      | The OS keychain only, entry `nandi.lockbox.<name>`, sealed with the box key (`services/secrets`)        |
| Kind, sites, agents, lock level, unlock time, header, last use                 | `state.db` table `lock_box_keys` (migration 012)                                                        |
| The box's header: Argon2id cost, the box key wrapped twice, the unlock time    | `state.db` table `lock_box_vault`, one row once set up (migration 016)                                  |
| A password's site and title, its username sealed                               | `state.db` table `lock_box_passwords` (migration 016)                                                   |
| The box key while unlocked, open unlocks of Locked keys                        | Memory only (`LockBoxState`): a restart locks the box and every key                                     |
| Every add, change, delete, unlock, release and refusal (key name, never value) | The decision record, kind `keyRelease` (`inbox::audit`); the box's own events under the item `lock box` |

The rules stay on this computer with the value, so they are not in the gold copy. A key's name is checked (`[a-z0-9][a-z0-9._-]{0,63}`) before it names a keychain entry.

## Code map

| Module                              | What it does                                                                                     |
| ----------------------------------- | ------------------------------------------------------------------------------------------------ |
| `services/domain/lock_box.rs`       | Pure: `KeyRules`, `LockLevel`, `KeyHeader`, bound host normalizing and matching                  |
| `services/domain/lock_box_vault.rs` | Pure: the box key, Argon2id, wrapping, `seal` and `open`, the recovery phrase, the password rule |
| `services/domain/password_csv.rs`   | Pure: a CSV export read into sites, usernames and passwords, and the rows skipped                |
| `services/lock_box/mod.rs`          | The service (add, update, delete, unlock), `release`, the record, the agent's prompt lines       |
| `services/lock_box/vault.rs`        | The box's own lock: set up, unlock for a time, lock, recover with the phrase, reset              |
| `services/lock_box/passwords.rs`    | Passwords: the list, the CSV preview and import, delete                                          |
| `services/lock_box/approvals.rs`    | Ask each time: the approval card and the waiting request                                         |
| `services/lock_box/unlock.rs`       | `SystemUnlock`: Windows Hello (`UserConsentVerifier`); none on macOS and Linux yet               |
| `services/lock_box/store.rs`        | The `lock_box_keys`, `lock_box_vault` and `lock_box_passwords` rows                              |
| `services/egress/http_proxy.rs`     | `POST /fetch` with `"key"`: the release, the header, the reply scrub                             |
| `rpc/lock_box.rs`                   | The Settings commands                                                                            |

## A release

```text
POST /fetch { url, key } ─▶ proxy token ─▶ network.allow ─▶ not an internal address
  ─▶ lock_box::release(agent, key, url):
       known key?                               no ─▶ refused
       agent on its list?                       no ─▶ refused, recorded
       https, port 443, no user info, a name,
       covered by a bound host?                 no ─▶ refused, recorded
       a header to put it in?                   no ─▶ refused
       the box set up and unlocked?             no ─▶ refused ("unlock the Lock box"), recorded
       Open    ─▶ released
       Ask     ─▶ card (key, agent, host), waits ≤ 10 min ─▶ yes ─▶ released
       Locked  ─▶ unlocked now ─▶ released
                  else the OS prompt ─▶ unlocked for its time ─▶ released
                  no OS prompt here ─▶ the card, and `noSystemUnlock: true`
       still unlocked? the value read from the keychain only now,
       opened with the box key ─▶ recorded ─▶ last use
  ─▶ the agent's headers of that name dropped, the key's header added (sensitive)
  ─▶ sent with no redirects followed ─▶ the value replaced by `[key hidden]` in the reply
```

## The box's own lock

The owner's rule (2026-11-27): a password, and nothing a quantum computer can break. Only symmetric crypto with 256-bit keys: Grover's search halves it to 128 bits of work, and Shor's attack breaks only public-key crypto, which the box doesn't use.

| Layer               | What                                                                                                                               |
| ------------------- | ---------------------------------------------------------------------------------------------------------------------------------- |
| The box key         | 32 bytes from the OS RNG, made once at set-up. Never stored in plain form; in memory only while unlocked (`Zeroizing`)             |
| The password        | Argon2id (256 MiB, 3 passes, 1 lane, a 16-byte salt) makes a 256-bit key that wraps the box key (XChaCha20-Poly1305)               |
| The recovery phrase | 24 English words (BIP-39, 256 bits), shown once. Argon2id makes a key of it that wraps the box key too                             |
| Each value          | `v1.<nonce>.<ciphertext>` (base64url): XChaCha20-Poly1305, a random 192-bit nonce, associated data `nandi.lockbox\|<name>\|<kind>` |

`<kind>` is what the sealed value is: `key`, `password` or `username`. The associated data ties a value to its entry, so a value copied to another name, or a username read as a password, doesn't open. Argon2id's cost is kept in the header, so a box opens with the cost it was made with; tests use the smallest cost (`KdfParams::current`).

What still breaks it: a weak password, or malware on the computer while the box is unlocked. The password rule (12+ characters or 5+ words) and the Settings text say so.

```text
set up:    password (twice, the rule) ─▶ start_setup: box key + phrase, kept in memory
           the phrase shown once ─▶ 3 of its words back ─▶ finish_setup:
             every key's plain value sealed in place (a failure puts them back)
             ─▶ the header saved ─▶ the box unlocked
unlock:    password ─▶ open_with_password ─▶ (slice 2: the second step) ─▶ keep_open
           for the unlock time (15 minutes, 1 to 240), then a timer drops the key
lock:      Lock now, the time running out, and quitting (`AppState::shutdown`) drop it
forgot:    the phrase opens the box key ─▶ a new password wraps it ─▶ unlocked
lost both: Reset (typed `RESET`) deletes every key, password and the header
```

`vault::open_with_password` returns the box key and keeps nothing: it is the seam for the second step (slice 2), which goes between it and `keep_open`.

## Passwords

A password is a site (its exact host, kept like a key's bound site), a username and a password. The site is plain in `lock_box_passwords`, so the list shows it while the box is locked. The username is sealed in the same row and shown only while unlocked. The password is sealed in the keychain entry `nandi.lockbox.login.<32 hex>`. Nothing releases a password yet: browser sign-in is slice 3.

**CSV import** (`passwords::preview_import`, then `import`): the file is read on the host into memory (10 MiB at most), never copied or logged. Columns are found by header, ignoring case:

| What     | Header names                          |
| -------- | ------------------------------------- |
| Site     | `url`, `login_uri`, `website`         |
| Username | `username`, `login_username`, `email` |
| Password | `password`, `login_password`          |
| Name     | `name`, `title` (optional)            |

That reads Chrome, Edge, Firefox, Bitwarden and 1Password exports. A row without an `https` site on its default port (an `http://` or `android://` address, an IP), without a password, or repeating a site and username, is listed as skipped by its line, never with its contents. The preview shows sites and usernames, never a password, and marks the ones saved already; importing updates those only when the person ticks it. After an import, Settings offers to delete the file: `delete_imported_password_file` deletes only the file imported last, so no other path can be named.

## Host matching

`normalize_bound_host` keeps a site as lowercase ASCII (punycode for an international name, as a URL carries it), with no scheme, port, path, user info or trailing dot. `*.example.com` covers one or more whole labels before `example.com`, never `example.com` itself. `*`, `*.com` and IPs are refused.

A `*.<base>` rule is also refused when `<base>` is itself a public suffix (`*.co.uk`, `*.com.au`, `*.github.io`, `*.s3.amazonaws.com`): every name under it belongs to someone else. The check uses the [`psl`](https://crates.io/crates/psl) crate, pinned with `=` in `Cargo.toml`. It compiles Mozilla's Public Suffix List (ICANN and private sections) into the binary, so it needs no file or network at run time, and it follows the list closely. `publicsuffix` reads the list at run time instead, which would mean shipping and updating a data file. Update the pin on purpose, with the domain tests. Exact hosts are not checked against the list: binding `myorg.github.io` is fine.

| ✅ Bound `api.github.com` matches | ❌ Never matches                                                        |
| --------------------------------- | ----------------------------------------------------------------------- |
| `https://api.github.com/user`     | `api.github.com.evil.com`, `api-github.com`, `x.api.github.com`         |
| `https://API.GitHub.com/`         | `http://api.github.com`, `:8443`, `user@api.github.com`, `140.82.112.6` |
| `https://api.github.com:443/`     | `api.github.com.` (trailing dot), Cyrillic `аpi.github.com` (punycode)  |

The URL parser lowercases and punycode-encodes the destination first; matching is exact string comparison after that, never "contains" or "ends with" without a label boundary.

## Lock levels

| Level         | Enforced by                                                                                                                                                                                                           |
| ------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Open          | The rules alone                                                                                                                                                                                                       |
| Ask each time | `approvals::ask`: an approval row (`tool_call_id` `lockbox:<id>`, tool `lock_box_key`) in the agent's active run. `chat::approve_action` hands the decision to the waiter, never to the orchestrator. No run: refused |
| Locked        | `LockBoxState::unlocked` (memory, with its end time), else `SystemUnlock::verify` (one prompt at a time). A cancelled prompt refuses and never falls back. No prompt on this computer, or it can't be shown: the card |

Changing a key's rules, Lock now and a restart end an unlock.

### Each run's memory

`lock_box::end_run`, called from `EventBus::turn_done`, clears what the Lock box keeps for a run (in memory, `RUNS`):

| What                             | In the run                                                             | At its end                                        |
| -------------------------------- | ---------------------------------------------------------------------- | ------------------------------------------------- |
| A card declined or expired       | That key and host are refused without a card (from the approval rows)  | A new run asks again                              |
| An OS unlock cancelled or failed | That key and host are refused without raising the prompt again         | A new run may prompt again                        |
| The same refusal again           | Recorded once; repeats (same key, agent, host and reason) only counted | One summary line: "the same refusal N more times" |

Outside a run nothing is remembered, so each refusal is recorded. The card is desktop only (`own_devices::desktop_only`). The card's args hold the key's name, the agent and the host: never the value.

## The agent's side

The agent's system prompt lists the keys it may use (name and sites only, `lock_box::prompt`) and how to call `POST $NANDI_FETCH_PROXY` with `"key"`. A key with no site or no header isn't offered. `CONNECT` tunnels can't carry a key: the proxy can't add a header inside TLS.

## Testing

- `domain/lock_box.rs`: names, bound hosts, matching (lookalikes, IDN, ports, case, trailing dots), headers.
- `lock_box/tests.rs`: every rule at release time, each lock level (with a fake `SystemUnlock` and a clock that moves), relock, the record, the prompt. `add_key` sets the box up and unlocks it for 240 minutes first (`open_the_box`).
- `domain/lock_box_vault.rs`: seal and open round trip, a wrong password or phrase, a changed byte, another entry's name or kind, a new password from the phrase, the password rule.
- `domain/password_csv.rs`: Chrome, Edge, Firefox, Bitwarden and 1Password exports, skipped rows by line, a file without the columns.
- `lock_box/vault_tests.rs`: set-up seals every key in place, the 3 words, nothing added or released while not set up or locked, the unlock time, quitting, recovery, reset, the CSV import (sealed, never in the record or the logs).
- `db/migrations_tests.rs`: `a_0_3_4_database_keeps_its_keys_and_waits_for_the_lock_box_to_be_set_up`.
- `http_proxy.rs`: the header is replaced, a redirect isn't followed, a refused key sends nothing, and a whole run's release leaves the value nowhere (the reply, every `state.db` table, the decisions file, every gold-copy file, the logs through `test_log`).
- `secrets_suite.rs`: the value is never in the repo or its git history.
- Windows Hello itself: `cargo test system_unlock_here -- --ignored --nocapture` (is it set up) and `real_system_unlock -- --ignored` (shows the prompt).
