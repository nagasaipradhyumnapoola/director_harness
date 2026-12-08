-- Director journal schema v1. Events are the source of truth; tasks and runs
-- are derived views updated in the same transaction as the event insert.

CREATE TABLE IF NOT EXISTS tasks (
    id          TEXT PRIMARY KEY,
    objective   TEXT NOT NULL,
    goal_json   TEXT NOT NULL,
    state       TEXT NOT NULL,
    created_at  TEXT NOT NULL,
    updated_at  TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS runs (
    id          TEXT PRIMARY KEY,
    task_id     TEXT NOT NULL,
    model       TEXT NOT NULL,
    started_at  TEXT NOT NULL,
    ended_at    TEXT,
    state       TEXT,
    usage_json  TEXT
);

CREATE TABLE IF NOT EXISTS events (
    id               TEXT NOT NULL UNIQUE,
    task_id          TEXT NOT NULL,
    run_id           TEXT NOT NULL,
    seq              INTEGER NOT NULL,
    kind             TEXT NOT NULL,
    payload          TEXT NOT NULL,
    at               TEXT NOT NULL,
    idempotency_key  TEXT NOT NULL UNIQUE,
    PRIMARY KEY (run_id, seq)
);

CREATE INDEX IF NOT EXISTS events_by_task ON events (task_id, run_id, seq);

-- The journal is append-only, enforced by the database itself.
CREATE TRIGGER IF NOT EXISTS events_no_update BEFORE UPDATE ON events
BEGIN
    SELECT RAISE(ABORT, 'events are append-only');
END;

CREATE TRIGGER IF NOT EXISTS events_no_delete BEFORE DELETE ON events
BEGIN
    SELECT RAISE(ABORT, 'events are append-only');
END;
