-- Migration 019: replaying a run from a step (`services::run_replay`,
-- Nandi 0.3.6).
--
-- "Run again from here" on a finished run's step starts a new run in a new
-- chat. It copies the first run's record up to that step (recorded tool
-- results are used, never run again), then goes on live. One row per
-- replay, written before the new run starts, so the run reads its model
-- from its first step on.
--
-- `run_id` is the new run, `replay_of` the run it replays and `from_step`
-- the step (0 for the first) it ran again from. `model` is the model the
-- person chose for it (NULL: the agent's own), `instruction` the changed
-- instruction they added (NULL: none). `new_definition` is 1 when the
-- agent's definition changed after the first run: the replay used today's.
-- No foreign keys: either run can be deleted and the other stays readable.

CREATE TABLE run_replays (
    run_id         TEXT PRIMARY KEY,
    replay_of      TEXT NOT NULL,
    from_step      INTEGER NOT NULL,
    model          TEXT,
    instruction    TEXT,
    new_definition INTEGER NOT NULL DEFAULT 0,
    created_at     INTEGER NOT NULL
);

CREATE INDEX idx_run_replays_of ON run_replays(replay_of);
