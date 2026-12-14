-- Relace a jejich zprávy (docs/13 kap. 1). F1: zprávy se ukládají přímo jako snímek relace
-- (projekce z eventů přijde s větvením relací); eventy zůstávají zdrojem pravdy pro audit.
CREATE TABLE IF NOT EXISTS sessions (
    id            TEXT PRIMARY KEY,              -- ULID
    project       TEXT NOT NULL,                 -- absolutní cesta projektu
    title         TEXT,
    created_at    TEXT NOT NULL,
    updated_at    TEXT NOT NULL,
    status        TEXT NOT NULL DEFAULT 'open',  -- open | closed
    kv_slot_file  TEXT,                          -- soubor v --slot-save-path
    compactions   INTEGER NOT NULL DEFAULT 0,
    state         TEXT NOT NULL DEFAULT '{}'     -- JSON: viděné soubory (hash), taint, …
);
CREATE INDEX IF NOT EXISTS idx_sessions_project ON sessions (project, updated_at);

CREATE TABLE IF NOT EXISTS messages (
    session_id TEXT    NOT NULL REFERENCES sessions(id),
    idx        INTEGER NOT NULL,                 -- pořadí v kontextu
    role       TEXT    NOT NULL,
    message    TEXT    NOT NULL,                 -- JSON golem_types::Message
    PRIMARY KEY (session_id, idx)
);
