-- NCM paměť (docs/06 kap. 3). Uzly a hrany grafu, přístupy (ACT-R aktivace), entity, vektory
-- (embedding podle verze modelu) a fulltext FTS5. Úložiště: SQLite místo LanceDB (dodatek ADR-002).
CREATE TABLE IF NOT EXISTS memory_nodes (
    rid         INTEGER PRIMARY KEY,            -- stabilní rowid pro FTS (VACUUM ho nemění)
    id          TEXT NOT NULL UNIQUE,           -- ULID
    kind        TEXT NOT NULL,                  -- working | episodic | semantic | procedural | preference | entity | reflection
    scope       TEXT NOT NULL,                  -- global | user | project:<id> | persona:<id> | agent:<id>
    content     TEXT NOT NULL,
    summary     TEXT,                           -- ≤ 1 věta
    tags        TEXT NOT NULL DEFAULT '[]',     -- JSON pole
    importance  REAL NOT NULL DEFAULT 0.5,      -- 0–1
    confidence  REAL NOT NULL DEFAULT 0.8,      -- 0–1
    strength    REAL NOT NULL DEFAULT 1.0,      -- posiluje použití
    valence     TEXT NOT NULL DEFAULT 'neutral',-- success | failure | failure_fixed | neutral
    pinned      INTEGER NOT NULL DEFAULT 0,
    status      TEXT NOT NULL DEFAULT 'active', -- active | superseded | archived
    created_at  TEXT NOT NULL,                  -- RFC 3339 (UTC)
    updated_at  TEXT NOT NULL,
    valid_from  TEXT,
    valid_to    TEXT,                           -- časová platnost faktu
    session_id  TEXT,                           -- relace, ze které vzpomínka vznikla
    provenance  TEXT NOT NULL DEFAULT '{}'      -- JSON: source_event_ids, tool, url, model, author
);
CREATE INDEX IF NOT EXISTS idx_memory_nodes_scope ON memory_nodes (scope, status);
CREATE INDEX IF NOT EXISTS idx_memory_nodes_session ON memory_nodes (session_id, created_at);

CREATE TABLE IF NOT EXISTS memory_edges (
    src             TEXT NOT NULL REFERENCES memory_nodes(id) ON DELETE CASCADE,
    dst             TEXT NOT NULL REFERENCES memory_nodes(id) ON DELETE CASCADE,
    kind            TEXT NOT NULL,              -- temporal_next | causal | semantic | coactivation | …
    weight          REAL NOT NULL DEFAULT 0.5,  -- 0–1
    created_at      TEXT NOT NULL,
    last_reinforced TEXT,
    PRIMARY KEY (src, dst, kind)
);
CREATE INDEX IF NOT EXISTS idx_memory_edges_dst ON memory_edges (dst);

-- Každý přístup (zápis, vybavení, použití) – base-level aktivace B = ln Σ t^(−d).
CREATE TABLE IF NOT EXISTS memory_access (
    node_id TEXT NOT NULL REFERENCES memory_nodes(id) ON DELETE CASCADE,
    at      TEXT NOT NULL,
    kind    TEXT NOT NULL                       -- written | retrieved | used | reinforced
);
CREATE INDEX IF NOT EXISTS idx_memory_access_node ON memory_access (node_id, at);

-- Entity (osoby, projekty, soubory, modely) – shoda entit je jeden zdroj kandidátů.
CREATE TABLE IF NOT EXISTS memory_entities (
    node_id TEXT NOT NULL REFERENCES memory_nodes(id) ON DELETE CASCADE,
    entity  TEXT NOT NULL,                      -- normalizovaně: malá písmena
    PRIMARY KEY (node_id, entity)
);
CREATE INDEX IF NOT EXISTS idx_memory_entities_entity ON memory_entities (entity);

-- Vektory: little-endian f32, normalizované na délku 1. Verze modelu kvůli re-embeddingu.
CREATE TABLE IF NOT EXISTS memory_vectors (
    node_id TEXT PRIMARY KEY REFERENCES memory_nodes(id) ON DELETE CASCADE,
    model   TEXT NOT NULL,
    dim     INTEGER NOT NULL,
    vec     BLOB NOT NULL
);

-- Fulltext (BM25): bez ohledu na diakritiku, obsah se drží v memory_nodes (external content).
CREATE VIRTUAL TABLE IF NOT EXISTS memory_fts USING fts5(
    content, summary,
    content = 'memory_nodes', content_rowid = 'rid',
    tokenize = 'unicode61 remove_diacritics 2'
);
CREATE TRIGGER IF NOT EXISTS memory_nodes_ai AFTER INSERT ON memory_nodes BEGIN
    INSERT INTO memory_fts (rowid, content, summary) VALUES (new.rid, new.content, new.summary);
END;
CREATE TRIGGER IF NOT EXISTS memory_nodes_ad AFTER DELETE ON memory_nodes BEGIN
    INSERT INTO memory_fts (memory_fts, rowid, content, summary)
        VALUES ('delete', old.rid, old.content, old.summary);
END;
CREATE TRIGGER IF NOT EXISTS memory_nodes_au AFTER UPDATE OF content, summary ON memory_nodes BEGIN
    INSERT INTO memory_fts (memory_fts, rowid, content, summary)
        VALUES ('delete', old.rid, old.content, old.summary);
    INSERT INTO memory_fts (rowid, content, summary) VALUES (new.rid, new.content, new.summary);
END;
