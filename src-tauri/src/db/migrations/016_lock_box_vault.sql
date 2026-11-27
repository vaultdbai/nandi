-- Migration 016: the Lock box's own lock, its passwords and sign-ins
-- (`services::lock_box::vault`, Nandi 0.3.4).
--
-- `lock_box_vault` has one row once the box is set up: the Argon2id cost
-- and the box key wrapped twice (XChaCha20-Poly1305), by a key made from
-- the box's password and by one made from its recovery phrase, each with
-- its salt and nonce. Never a key in plain form: without the password or
-- the phrase the row is noise. `unlock_minutes`: how long an unlock lasts
-- (1 to 240). Before set-up there is no row, and no key is released.
--
-- `lock_box_passwords`: one row per saved password. `site` is the exact
-- host it is for (a key's bound site, kept the same way). `username` is
-- sealed with the box key (`v1.<nonce>.<ciphertext>`); the password is in
-- the OS keychain only, sealed too, under `nandi.lockbox.<id>`.
-- `lock_box_sign_ins`: "Always allow <agent> to sign in to <site>", one
-- row per agent and site, removable in Settings › Lock box. Without one,
-- each fill asks first on the computer.
-- Times are epoch ms.

CREATE TABLE lock_box_vault (
    id               INTEGER PRIMARY KEY CHECK (id = 1),
    kdf_memory_kib   INTEGER NOT NULL,
    kdf_passes       INTEGER NOT NULL,
    kdf_lanes        INTEGER NOT NULL,
    password_salt    BLOB NOT NULL,
    password_nonce   BLOB NOT NULL,
    password_wrapped BLOB NOT NULL,
    phrase_salt      BLOB NOT NULL,
    phrase_nonce     BLOB NOT NULL,
    phrase_wrapped   BLOB NOT NULL,
    unlock_minutes   INTEGER NOT NULL DEFAULT 15,
    created_at       INTEGER NOT NULL,
    updated_at       INTEGER NOT NULL
);

CREATE TABLE lock_box_passwords (
    id         TEXT PRIMARY KEY,
    site       TEXT NOT NULL,
    title      TEXT,
    username   TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE INDEX lock_box_passwords_site ON lock_box_passwords(site);

CREATE TABLE lock_box_sign_ins (
    agent_id   TEXT NOT NULL,
    site       TEXT NOT NULL,
    granted_at INTEGER NOT NULL,
    PRIMARY KEY (agent_id, site)
);
