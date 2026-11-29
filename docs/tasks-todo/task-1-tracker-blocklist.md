# Trackers Refused Quietly in the Browser (0.3.4)

Owner ask (2026-11-28): sites that only track people should not each ask for permission. Refuse them quietly, say they were blocked, and let the user allow one with a button. Serves **trust** (approval cards stay worth reading) and **verification** (every refusal is in the run record).

## Today

The browser pilots refuse any site outside the agent's allowed sites, and the hosts the page asked for become an approval card (`services/pilots/browser.rs`, `asked_by_the_page`). A news page can ask for a dozen tracker hosts, so the user gets a dozen asks.

## Owner Decisions (2026-11-28)

- **Browser only** (`browser` and `browser-headless`). Container tools and other egress are not covered.
- **Allow is once by default.** "Always for this agent" is the second choice.
- **The list lives in `nandi-registry`**, signed, with a copy shipped in the app. Not the relay: it is optional and per company.
- **No automatic contributions.** Sending the sites people visit would be tracking. "Report as tracker" opens a GitHub issue the user sees and sends.

## How It Works

| Case                                             | What happens                                                    |
| ------------------------------------------------ | --------------------------------------------------------------- |
| Host is in the agent's allowed sites             | Allowed. The agent's own list always wins over the tracker list |
| Host (or a parent domain) is on the tracker list | Refused, no card. Recorded in the run as "blocked tracker"      |
| Host is on neither                               | Asks, as today                                                  |
| The user taps Allow on a blocked tracker         | Allowed for this run (once), or Always for this agent (a grant) |

- **Whole sites only:** `doubleclick.net` blocks `ad.doubleclick.net`. No path or ad-block filter rules.
- **The list only refuses.** A wrong or tampered list can break a page, never leak; Allow fixes it.
- **Shown:** the run shows "12 trackers blocked" with the hosts and Allow. "Always" grants show in Settings › Trust, removable.

## Slices

1. **Done (2026-11-28).** Shipped list, quiet refusal. A list file bundled with the app, domain matching in `services/domain/` (pure), the refusal and run record in the browser pilot, the "N blocked" line with Allow once / Always, the grant on the Trust page. Tests: matching (parent domains, no lookalikes like `notdoubleclick.net`), allowed sites win, the record, Allow once doesn't persist.
   Built: the list is `src-tauri/resources/trackers/trackers.txt` (3,569 domains, fetched 2026-11-28). Always is a row in `browser_tracker_grants` (migration 017) for the exact host. Catalog: CP-39.
2. **Done (2026-11-28).** Signed updates through the registry. `nandi-registry/trackers.json` signed like packs; the app fetches it with registry refreshes, checks the signature, keeps the last good list on a bad one. A scheduled job in the registry copies the source list for review and signing. Works offline with the shipped copy.
   Built: `services/pilots/tracker_updates.rs`, signed as kind `trackers` with the domains' digest in place of a commit, kept in `~/.nandi/local/cache/trackers.json`. Registry: `trackers.json` (unsigned until the owner signs), `tools/build_trackers.py`, a weekly PR workflow. Catalog: CP-40.
3. **Done (2026-11-28).** Report as tracker. A button on an asked or blocked host opens a ready-made GitHub issue on `nandi-registry`.
   Built: "Report as tracker" on a site card and "Not a tracker?" on a blocked host open a GitHub issue (`src/lib/tracker-report.ts`, only the host and the version). Registry template `.github/ISSUE_TEMPLATE/tracker.yml`. Catalog: CP-41.

## Licence Check (2026-11-28)

No popular list is both permissive and maintained. GPL: hagezi, OISD, AdGuard, EasyPrivacy. Non-commercial: Disconnect, DuckDuckGo Tracker Radar, Mozilla shavar, parts of StevenBlack. Candidates:

| List                      | Licence                                            | Note                                                                                              |
| ------------------------- | -------------------------------------------------- | ------------------------------------------------------------------------------------------------- |
| Peter Lowe (pgl.yoyo.org) | None stated; "feel free to combine… and put it up" | About 3,500 hosts, ads and trackers, very low breakage. Needs a written grant                     |
| 1Hosts                    | MPL-2.0                                            | File-level copyleft: the file stays MPL, the app stays Apache. Maintenance and breakage unchecked |
| Blocklist Project         | Unlicense                                          | Archived 2026-10: a seed only                                                                     |

**Decision (owner, 2026-11-28):** Peter Lowe granted permission by email on 2026-11-28: "Sure, go ahead. Please credit https://domainintelligence.uk/ as well for malicious c2 domains." So slice 1 ships his list (pgl.yoyo.org), credited to Peter Lowe (https://pgl.yoyo.org/adservers/) and Domain Intelligence (https://domainintelligence.uk/, malicious C2 domains) in the data file header, `NOTICE`, the user guide and the registry. The owner keeps the email. Fallbacks: 1Hosts (MPL-2.0), the Blocklist Project (Unlicense, archived).

## Tests

Each slice: unit tests in the domain module, a pilot test with a canned page asking for a listed host, and a catalog entry in `docs/testing/` (Needs relay: no).
