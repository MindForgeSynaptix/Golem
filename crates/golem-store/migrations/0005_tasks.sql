-- Trvalé (durable) úlohy (docs/13): F2 – plánované (cron) úlohy agenta. Běhy jsou eventy
-- `task.run.started` / `task.run.finished` v event store, výsledky v data/tasks/<id>/.
CREATE TABLE IF NOT EXISTS tasks (
    id          TEXT PRIMARY KEY,               -- ULID
    kind        TEXT NOT NULL DEFAULT 'cron',   -- cron (background/workflow později)
    name        TEXT,
    spec        TEXT NOT NULL,                  -- JSON TaskSpec
    state       TEXT NOT NULL DEFAULT 'active', -- active | paused
    checkpoint  TEXT,                           -- stav rozpracované úlohy (workflow)
    next_run    TEXT,                           -- RFC 3339 (UTC)
    last_run    TEXT,
    last_status TEXT,                           -- ok | incomplete | failed | timeout
    created_at  TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_tasks_next ON tasks (state, next_run);
