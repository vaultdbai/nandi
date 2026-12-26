-- Migration 020: one Lock box entry model (`services::lock_box`, Nandi 0.3.7).
--
-- Keys (`lock_box_keys`, 012) and saved passwords (`lock_box_passwords`,
-- 016) become rows of one table, `lock_box_entries`.
--
-- `id` is the keychain entry (`nandi.lockbox.<id>`) and the associated data
-- the value is sealed with, so it never changes. A migrated key keeps its
-- name as its id, a migrated password keeps its `login.<32 hex>` id: no
-- keychain entry is touched. `name` is the handle an agent passes as
-- `key:"<name>"` (NULL for a Login); renaming it changes `name` only.
-- `sealed_as`: the seal kind of the stored value (`key` or `password`).
-- `username` and `notes` are sealed with the box key. `kind`: `login`,
-- `apiKey`, `token`, `sshKey` or `note`; a key of the old kind `password`
-- becomes `token` (both go in a header; a Login has a username).
-- `auth`: `header` (the key goes in `header_name`) or `basic`.
-- Times are epoch ms.
--
-- A key named like a password's id (`login.` and 32 hex digits) would share
-- a keychain entry with a password, so the upgrade refuses and changes
-- nothing: rename that key first.

CREATE TABLE lock_box_entries (
    id             TEXT PRIMARY KEY,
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

CREATE TRIGGER lock_box_entries_refuse_a_key_named_like_a_password
BEFORE INSERT ON lock_box_entries
WHEN NEW.sealed_as = 'key'
 AND length(NEW.id) = 38
 AND NEW.id GLOB 'login.[0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f]'
BEGIN
    SELECT RAISE(ABORT, 'a Lock box key is named like a saved password (login. and 32 hex digits): rename that key, then start Nandi again');
END;

INSERT INTO lock_box_entries
    (id, name, kind, sealed_as, hosts, agents, lock, unlock_minutes,
     header_name, header_prefix, created_at, updated_at,
     last_used_at, last_used_by, last_used_host)
SELECT name, name, CASE kind WHEN 'password' THEN 'token' ELSE kind END, 'key',
       hosts, agents, lock, unlock_minutes, header_name, header_prefix,
       created_at, updated_at, last_used_at, last_used_by, last_used_host
  FROM lock_box_keys;

INSERT INTO lock_box_entries
    (id, kind, sealed_as, title, username, url, hosts, created_at, updated_at)
SELECT id, 'login', 'password', title, username, 'https://' || site,
       json_array(site), created_at, updated_at
  FROM lock_box_passwords;

DROP TRIGGER lock_box_entries_refuse_a_key_named_like_a_password;
DROP TABLE lock_box_keys;
DROP INDEX IF EXISTS lock_box_passwords_site;
DROP TABLE lock_box_passwords;
