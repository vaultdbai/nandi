# Lock box

Keys and passwords agents can use but never see. **An agent can use a key, but never sees it, and a key works only at the place it belongs to.** The rules are enforced in code when a key is released, never in a prompt. The box has its own password: until it is set up and unlocked, nothing is added or released.

## Where things live

| What                                                                           | Where                                                                                                                                                                                     |
| ------------------------------------------------------------------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| A key's value, a password                                                      | The OS keychain only, entry `nandi.lockbox.<keychain id>` (a new entry's ID is `<kind>.<uuid>`; the name is only the handle `key:"<name>"`), sealed with the box key (`services/secrets`) |
| Kind, sites, agents, lock level, unlock time, header, last use                 | `state.db` table `lock_box_keys` (migration 012)                                                                                                                                          |
| The box's header: Argon2id cost, the box key wrapped twice, the unlock time    | `state.db` table `lock_box_vault`, one row once set up (migration 016)                                                                                                                    |
| A password's site and title, its username sealed                               | `state.db` table `lock_box_passwords` (migration 016)                                                                                                                                     |
| "Always allow <agent> to sign in to <site>"                                    | `state.db` table `lock_box_sign_ins` (migration 016)                                                                                                                                      |
| The box key while unlocked, open unlocks of Locked keys                        | Memory only (`LockBoxState`): a restart locks the box and every key                                                                                                                       |
| Every add, change, delete, unlock, release and refusal (key name, never value) | The decision record, kind `keyRelease` (`inbox::audit`); the box's own events under the item `lock box`                                                                                   |

The rules stay on this computer with the value, so they are not in the gold copy. A key's name is checked (`[a-z0-9][a-z0-9._-]{0,63}`) before it names a keychain entry.

## Code map

| Module                              | What it does                                                                                          |
| ----------------------------------- | ----------------------------------------------------------------------------------------------------- |
| `services/domain/lock_box.rs`       | Pure: `KeyRules`, `LockLevel`, `KeyHeader`, bound host normalizing and matching                       |
| `services/domain/lock_box_vault.rs` | Pure: the box key, Argon2id, wrapping, `seal` and `open`, the recovery phrase, the password rule      |
| `services/domain/password_csv.rs`   | Pure: a CSV export read into sites, usernames and passwords, and the rows skipped                     |
| `services/lock_box/mod.rs`          | The overview, unlock, `release` (API keys and tokens only), the record, the agent's prompt lines      |
| `services/lock_box/vault.rs`        | The box's own lock: set up, unlock for a time, lock, recover with the phrase, reset                   |
| `services/lock_box/entries.rs`      | Entries (login, API key, token, SSH key, note): add, update, reveal (person only), delete, CSV import |
| `services/lock_box/approvals.rs`    | Ask each time: the approval card and the waiting request                                              |
| `services/lock_box/unlock.rs`       | `SystemUnlock`: Windows Hello (`UserConsentVerifier`); none on macOS and Linux yet                    |
| `services/lock_box/store.rs`        | The `lock_box_entries`, `lock_box_vault` and `lock_box_sign_ins` rows                                 |
| `services/egress/http_proxy.rs`     | `POST /fetch` with `"key"`: the release, the header, the reply scrub                                  |
| `rpc/lock_box.rs`                   | The Settings commands                                                                                 |

## A release

```text
POST /fetch { url, key } ─▶ proxy token ─▶ network.allow ─▶ resolved and judged (egress/address.rs)
  ─▶ lock_box::release(agent, key, url):
       known key?                               no ─▶ refused
       agent on its list?                       no ─▶ refused, recorded
       https, any port, no user info, a name,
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

### A page read with the site's login

`web_search__read_page` runs on the host, so the agent never names a key: the site picks it. `connector_call` hands the connector a `ToolCaller` (the agent and `Releaser`), and the release is the same `lock_box::release` as above.

```text
read_page(url) ─▶ allowed site ─▶ resolved and judged (egress/address.rs), pinned
  ─▶ https on 443? no ─▶ read without a login
  ─▶ lock_box::site_login(agent, url): HTTP basic logins on the agent's list whose bound host covers url
       none ─▶ read without a login
       two equally specific ─▶ refused, naming them (exact name beats *.)
  ─▶ box locked? ─▶ read without it, the result's `note` says a login exists
  ─▶ lock_box::release(agent, name, url) ─▶ refused ─▶ read without it, `note` says why
  ─▶ Authorization on the first request only; every redirect judged again, never with the login
  ─▶ `wire_secrets` replaced by `[key hidden]` in the title, text and url (`egress::hide_in_text`)
```

An Ask login's card has to be answered within the connector call's 60 seconds (`connectors::CALL_TIMEOUT`).

**The name of an HTTP basic login** (`entries::basic_name`). Agents and registries pick the login by `key:"<name>"`, but a person rarely has a name in mind, so an empty name is the site's own address (`wiki.corp.example`, already a valid name). A name must be typed when the site is a `*.` pattern, the address is over `MAX_NAME_CHARS` (64), or the name is taken (`entries::taken`, also the UNIQUE race at insert). The form mirrors it (`lock-box-model.ts` `needsTypedName`) and shows the site as the field's placeholder. `MIN_BASIC_PASSWORD_CHARS` stays at save time for a login with the switch on (the proxy's masking needs it); a plain login has no minimum, and the browser's [HTTP sign-in](#browser-sign-in) uses the plain login whether the switch is on or off. No migration.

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
             every key's value sealed into a `<entry>:staging` entry (a failure deletes them)
             ─▶ the header saved (the commit) ─▶ staged values copied over the real entries
             ─▶ the box unlocked
unlock:    password ─▶ open_with_password ─▶ second_step::verify ─▶ keep_open
           for the unlock time (15 minutes, 1 to 240), then a timer drops the key
lock:      Lock now, the time running out, and quitting (`AppState::shutdown`) drop it
forgot:    the phrase opens the box key ─▶ a new password wraps it ─▶ unlocked
lost both: Reset (typed `RESET`) deletes every key, password and the header
```

`vault::open_with_password` returns the box key and keeps nothing; `vault::unlock` keeps it only after the second step. A crash (or a failed copy) between the header and the copy leaves staging entries: the next unlock copies a staged value only when the box key opens it and the real entry still doesn't open (the plain value), and deletes every other one; the next set-up deletes them all (no header), `vault::settle_staging`. Reset deletes them too.

Setting up and the recovery phrase open the box without a second step: the person just made the box, or holds its 256-bit phrase.

## The second step

`lock_box/second_step.rs`, after the password, before the box key is kept:

| This computer has                      | The second step                                                                    |
| -------------------------------------- | ---------------------------------------------------------------------------------- |
| Windows Hello (`unlock::SystemUnlock`) | Its prompt: "Unlock the Lock box for N minutes"                                    |
| Else a paired, unlocked phone          | "Unlock the Lock box" in the phone's Inbox, approved with its PIN within 3 minutes |
| Neither                                | The password alone; Settings suggests pairing a phone                              |

A declined, cancelled or timed-out step keeps the box locked, recorded as "not unlocked". It never falls back to a weaker step: a Windows Hello that can't ask now is a refusal, not the phone. A phone with no relay connection can't be reached: the unlock is refused at once and says the recovery phrase still works.

The phone's item lives in memory (`LockBoxState`), not in `approvals`. `own_devices::inbox::AppInbox` lists it first in the phone's Inbox and routes its answer to the waiting unlock (`second_step::phone_answered`). The computer's Inbox never lists it, so the person at the computer can't approve their own unlock; `desktop_only::reason` lets a phone approve it. The contract the phone page follows is in [own-devices.md](./own-devices.md#unlocking-the-lock-box). Tests default to no OS prompt (`unlock::NoUnlock`), so no test raises the real one.

## Browser sign-in

`browser_fill_login {site}` ([pilots.md](./pilots.md)), both browser pilots. The agent names the site; Nandi reads the page's address and asks `lock_box::sign_in::login`:

```text
a site name (a host, or a *. pattern)?                  no ─▶ refused
the page is that site: https, any port, a name it covers no ─▶ refused, recorded
(`domain::lock_box::page_is_site`, the key's matching)
the box unlocked?                                       no ─▶ refused, recorded
one password saved for the site?                        no ─▶ refused
"Always allow <agent> to sign in to <site>"?           yes ─▶ go on
  else a card on the computer (tool `lock_box_sign_in`): Allow once, or Always
  allow; waits ≤ 10 min in the agent's run. No run, a phone's run, or a no
  earlier in the run: refused without a card
the username and password opened with the box key ─▶ recorded ("filled")
─▶ the browser types them (`browser::fill_page`) ─▶ "Filled …" or why not
```

The fill is one function in the page (`fill_login::script`): it checks the page is still on the origin the Lock box allowed (a page that moved while the person was asked gets nothing), finds the first visible password field and the username field before it (or the one marked `autocomplete="username"`), and types the values with input and change events. The values go in as JSON string literals. Playwright's reply repeats the function, so nothing of it leaves `fill_page`: the agent reads only the outcome. The pilot audit records the call's arguments (`{site}`) and outcome, never a value. The card is desktop only. "Always allow" grants are `lock_box_sign_ins` rows (migration 016), listed in Settings › Lock box with Remove; Reset deletes them too. Several passwords saved for one site: refused ("keep one").

**HTTP sign-in popup** (`fill_login::plan`, `fill_login::basic_script`, `browser::answer_http_sign_in`). The same tool, the same `login` checks (`SignInUse::HttpBasic` changes only the record's note: "the browser answers the site's HTTP sign-in"). Nandi has no CDP connection of its own, so the answer is one hidden `browser_run_code_unsafe` call, never the agent's. `plan` picks the popup when the page Nandi last opened answered 401 (`browser::note_challenge` reads `browser_network_requests` after every `browser_navigate` and adds a hint for the agent) or the browser shows no web page; the login is checked against that page's address (the remembered one, else `https://<site>/`; never for a `*.` site without a remembered page), which must be https and on the site, and pass `allowed_url`. The script answers `Fetch.authRequired` over CDP only for a challenge from the server, Basic, naming exactly the site's origin, once; every other challenge (a proxy's too) gets `Default`; interception is off before the script ends. It does not use Playwright's `setHTTPCredentials`: whether the pinned release limits it to one origin wasn't confirmed. The password is masked from then on like a fill's, and the reply (which repeats the code) never leaves `answer_http_sign_in`. The entry is any plain login for the site: its "HTTP basic" switch (below) is for agents' fetches and registries and isn't needed.

## Passwords

A password is a site (its host or a `*.` pattern, kept like a key's bound site), a username and a password. The site is plain in `lock_box_passwords`, so the list shows it while the box is locked. The username is sealed in the same row and shown only while unlocked. The password is sealed in the keychain entry `nandi.lockbox.login.<32 hex>`. Only [browser sign-in](#browser-sign-in) uses it.

**CSV import** (`passwords::preview_import`, then `import`): the file is read on the host into memory (10 MiB at most), never copied or logged. Columns are found by header, ignoring case:

| What     | Header names                          |
| -------- | ------------------------------------- |
| Site     | `url`, `login_uri`, `website`         |
| Username | `username`, `login_username`, `email` |
| Password | `password`, `login_password`          |
| Name     | `name`, `title` (optional)            |

That reads Chrome, Edge, Firefox, Bitwarden and 1Password exports. A row without an `https` site on its default port (an `http://` or `android://` address, an IP), without a password, or repeating a site and username, is listed as skipped by its line, never with its contents. The preview shows sites and usernames, never a password, and marks the ones saved already; importing updates those only when the person ticks it. After an import, Settings offers to delete the file: `delete_imported_password_file` deletes only the file imported last, so no other path can be named.

## Host matching

`normalize_bound_host` keeps a site as lowercase ASCII (punycode for an international name, as a URL carries it), with no scheme, port, path, user info or trailing dot (a pasted address is reduced to its host first and the port dropped). `*.example.com` covers `example.com` and any number of whole labels before it (`site_pattern::covers`, shared with `network.allow`), never `evilexample.com`. `*`, `*.com` and IPs are refused. A key is released over `https` to any port, never with credentials in the URL, never to an IP. A login's site (and so an always-allowed sign-in and HTTP basic) may be a `*.` pattern too, with the same public-suffix guard.

A `*.<base>` rule is also refused when `<base>` is itself a public suffix (`*.co.uk`, `*.com.au`, `*.github.io`, `*.s3.amazonaws.com`): every name under it belongs to someone else. The check uses the [`psl`](https://crates.io/crates/psl) crate, pinned with `=` in `Cargo.toml`. It compiles Mozilla's Public Suffix List (ICANN and private sections) into the binary, so it needs no file or network at run time, and it follows the list closely. `publicsuffix` reads the list at run time instead, which would mean shipping and updating a data file. Update the pin on purpose, with the domain tests. Exact hosts are not checked against the list: binding `myorg.github.io` is fine.

| ✅ Bound `api.github.com` matches | ❌ Never matches                                                       |
| --------------------------------- | ---------------------------------------------------------------------- |
| `https://api.github.com/user`     | `api.github.com.evil.com`, `api-github.com`, `x.api.github.com`        |
| `https://API.GitHub.com/`         | `http://api.github.com`, `user@api.github.com`, `140.82.112.6`         |
| `https://api.github.com:8443/`    | `api.github.com.` (trailing dot), Cyrillic `аpi.github.com` (punycode) |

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
- `lock_box/vault_tests.rs`: set-up seals every key (a failure halfway, or a refused header, leaves every original readable; leftover staging entries are finished or cleared), the 3 words, nothing added or released while not set up or locked, the unlock time, quitting, recovery, reset, the CSV import (sealed, never in the record or the logs).
- `db/migrations_tests.rs`: `a_0_3_4_database_keeps_its_keys_and_waits_for_the_lock_box_to_be_set_up`.
- `lock_box/second_step_tests.rs`: Windows Hello after the password, a declined or unavailable one with no fallback to the phone, the phone approving, declining or not answering, an unreachable phone, neither.
- `own_devices/tests.rs`: `the_phone_approves_unlocking_the_lock_box_with_its_pin` (a real relay, a wrong PIN first).
- `lock_box/sign_in_tests.rs`: only on its own site (http, ports, lookalikes, `www.`), only unlocked, the card (Allow once, Always allow, a no not asked again), no run, a phone's run, Reset.
- `pilots/fill_login.rs`: values as string literals that can't break out, the page's answer, the agent's message.
- The real browser: `cargo test --lib fill_login_check -- --ignored --nocapture` (Node.js, `@playwright/mcp`, Chrome or Edge): a local https sign-in page through the egress proxy; the tool refused for another site, the fill refused on another origin, then filled and submitted, and the page's server got the username and password exactly.
- `http_proxy.rs`: the header is replaced, a redirect isn't followed, a refused key sends nothing, and a whole run's release leaves the value nowhere (the reply, every `state.db` table, the decisions file, every gold-copy file, the logs through `test_log`).
- `secrets_suite.rs`: the value is never in the repo or its git history.
- Windows Hello itself: `cargo test system_unlock_here -- --ignored --nocapture` (is it set up) and `real_system_unlock -- --ignored` (shows the prompt).
