-- Append-only log eventů s hash řetězem (docs/13 kap. 1–2). Zdroj pravdy GOLEMu.
-- Řádky se nikdy nemění ani nemažou; integritu ověřuje EventStore::verify_chain.
CREATE TABLE IF NOT EXISTS events (
    seq            INTEGER PRIMARY KEY,          -- monotónní, přiděluje store (1, 2, 3, …)
    id             TEXT    NOT NULL UNIQUE,      -- ULID
    ts             TEXT    NOT NULL,             -- RFC 3339, UTC, milisekundy
    session_id     TEXT,
    agent_id       TEXT,
    kind           TEXT    NOT NULL,             -- např. tool.call.finished
    payload        TEXT    NOT NULL,             -- JSON objekt
    schema_version INTEGER NOT NULL DEFAULT 1,
    prev_hash      TEXT,                         -- NULL jen u prvního eventu
    hash           TEXT    NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_events_session ON events (session_id, seq);
CREATE INDEX IF NOT EXISTS idx_events_kind ON events (kind, seq);

-- Pojistka v databázi: append-only i pro nástroje mimo GOLEM (sqlite3 CLI apod.).
CREATE TRIGGER IF NOT EXISTS events_no_update BEFORE UPDATE ON events
BEGIN SELECT RAISE(ABORT, 'events jsou append-only'); END;
CREATE TRIGGER IF NOT EXISTS events_no_delete BEFORE DELETE ON events
BEGIN SELECT RAISE(ABORT, 'events jsou append-only'); END;
