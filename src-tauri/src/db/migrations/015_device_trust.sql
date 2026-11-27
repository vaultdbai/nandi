-- Migration 015: what the person trusts a paired phone to do without a yes
-- (`own_devices::controls`, Nandi 0.3.4).
--
-- One row per phone and tool, granted on the computer ("Always allow from
-- <phone>") and removed in Settings › Your devices. Only a tool on the
-- fixed list in `controls::TRUSTABLE` is ever trusted, whatever a row says.

CREATE TABLE own_device_trust (
    device_id  TEXT NOT NULL,
    tool       TEXT NOT NULL,
    granted_at INTEGER NOT NULL,
    PRIMARY KEY (device_id, tool)
);
