-- Migration 017: trackers an agent's browser may always reach
-- (`pilots::trackers`, Nandi 0.3.4).
--
-- The browser pilots refuse hosts on the shipped tracker list without
-- asking. One row per agent and host is "Always allow <agent> to reach
-- <host>", granted from a run's "trackers blocked" line and removed in
-- Settings › Trust. `host` is the exact host the person allowed, never a
-- parent domain or a wildcard. Allow once is never kept here: it lasts in
-- memory until the run ends. Times are epoch ms.

CREATE TABLE browser_tracker_grants (
    agent_id   TEXT NOT NULL,
    host       TEXT NOT NULL,
    granted_at INTEGER NOT NULL,
    PRIMARY KEY (agent_id, host)
);
