-- Migration 020: one Lock box entry model (`services::lock_box`, Nandi 0.3.7).
--
-- Keys (`lock_box_keys`, 012) and saved passwords (`lock_box_passwords`,
-- 016) become rows of one table, `lock_box_entries`.
--
-- `keychain_id` is the keychain entry (`nandi.lockbox.<keychain_id>`) and
-- the associated data the value is sealed with, so it never changes. `id`
-- identifies the row. They are the same for every entry but one rare case:
-- a migrated key keeps its name as `keychain_id`, a migrated password its
-- `login.<32 hex>` id, so no keychain entry is touched. `name` is the
-- handle an agent passes as `key:"<name>"` (NULL for a Login); renaming it
-- changes `name` only. `sealed_as`: the seal kind of the stored value
-- (`key` or `password`). `username` and `notes` are sealed with the box
-- key. `kind`: `login`, `apiKey`, `token`, `sshKey` or `note`; a key of the
-- old kind `password` becomes `token` (both go in a header; a Login has a
-- username). `auth`: `header` (the key goes in `header_name`) or `basic`.
-- Times are epoch ms.
--
-- Logins carry the default rules (`ask`, no agents, no header). Nothing
-- applies key rules to a login: a key is found by `name`, which a login
-- has none of.
--
-- Rare case: a key named like a password's id (`login.` and 32 hex digits)
-- that a password already has shared one keychain slot with it, so only
-- one of the two values is still there. The key's row gets the id
-- `key.<name>` and keeps `keychain_id = <name>`: both rows still point at
-- the slot, and whichever value it holds still opens (the other asks to be
-- added again). Nothing is refused, so Nandi always opens its database.

CREATE TABLE lock_box_entries (
    id             TEXT PRIMARY KEY,
    keychain_id    TEXT NOT NULL,
    name           TEXT UNIQUE,
    kind           TEXT NOT NULL
                   CHECK (kind IN ('login', 'apiKey', 'token', 'sshKey', 'note')),
    sealed_as      TEXT NOT NULL CHECK (sealed_as IN ('key', 'password')),
    title          TEXT,
    username       TEXT,
    url            TEXT,
    notes          TEXT,
    hosts          TEXT NOT NULL DEFAULT '[]',
    agents         TEXT NOT NULL DEFAULT '[]',
    lock           TEXT NOT NULL DEFAULT 'ask',
    unlock_minutes INTEGER NOT NULL DEFAULT 15,
    header_name    TEXT,
    header_prefix  TEXT NOT NULL DEFAULT '',
    auth           TEXT NOT NULL DEFAULT 'header' CHECK (auth IN ('header', 'basic')),
    created_at     INTEGER NOT NULL,
    updated_at     INTEGER NOT NULL,
    last_used_at   INTEGER,
    last_used_by   TEXT,
    last_used_host TEXT
);

INSERT INTO lock_box_entries
    (id, keychain_id, name, kind, sealed_as, hosts, agents, lock, unlock_minutes,
     header_name, header_prefix, created_at, updated_at,
     last_used_at, last_used_by, last_used_host)
SELECT CASE WHEN EXISTS (SELECT 1 FROM lock_box_passwords p WHERE p.id = k.name)
            THEN 'key.' || k.name ELSE k.name END,
       k.name, k.name, CASE k.kind WHEN 'password' THEN 'token' ELSE k.kind END, 'key',
       k.hosts, k.agents, k.lock, k.unlock_minutes, k.header_name, k.header_prefix,
       k.created_at, k.updated_at, k.last_used_at, k.last_used_by, k.last_used_host
  FROM lock_box_keys k;

INSERT INTO lock_box_entries
    (id, keychain_id, kind, sealed_as, title, username, url, hosts, created_at, updated_at)
SELECT id, id, 'login', 'password', title, username, 'https://' || site,
       json_array(site), created_at, updated_at
  FROM lock_box_passwords;

DROP TABLE lock_box_keys;
DROP INDEX IF EXISTS lock_box_passwords_site;
DROP TABLE lock_box_passwords;
