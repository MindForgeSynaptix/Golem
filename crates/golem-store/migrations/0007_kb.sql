-- Knowledge base (docs/06 kap. 8): dokumenty uživatele (soubory, weby) rozdělené na úseky podle
-- struktury. Vyhledávání stejně jako paměť: vektory (podle verze modelu) + fulltext FTS5.
CREATE TABLE IF NOT EXISTS kb_documents (
    rid         INTEGER PRIMARY KEY,
    id          TEXT NOT NULL UNIQUE,           -- ULID
    source      TEXT NOT NULL,                  -- absolutní cesta (/ jako oddělovač) nebo URL
    source_kind TEXT NOT NULL,                  -- file | url
    scope       TEXT NOT NULL,                  -- global | project:<id>
    title       TEXT NOT NULL,
    format      TEXT NOT NULL,                  -- markdown | text | code:<jazyk>
    version     INTEGER NOT NULL DEFAULT 1,     -- +1 při každé změně obsahu
    hash        TEXT NOT NULL,                  -- BLAKE3 obsahu + verze dělení (změna = nová verze)
    bytes       INTEGER NOT NULL,
    trust       TEXT NOT NULL DEFAULT 'local',  -- local | web (obsah z webu = nedůvěryhodný)
    status      TEXT NOT NULL DEFAULT 'active', -- active | removed
    created_at  TEXT NOT NULL,
    updated_at  TEXT NOT NULL,
    UNIQUE (source, scope)
);

CREATE TABLE IF NOT EXISTS kb_chunks (
    rid        INTEGER PRIMARY KEY,             -- stabilní rowid pro FTS
    id         TEXT NOT NULL UNIQUE,            -- ULID; citace [kb:<posledních 6>]
    doc_id     TEXT NOT NULL REFERENCES kb_documents(id) ON DELETE CASCADE,
    ord        INTEGER NOT NULL,                -- pořadí v dokumentu
    context    TEXT NOT NULL DEFAULT '',        -- „Název › Nadpis › Podnadpis“ nebo symbol kódu
    content    TEXT NOT NULL,
    start_line INTEGER NOT NULL,
    end_line   INTEGER NOT NULL,
    tokens     INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_kb_chunks_doc ON kb_chunks (doc_id, ord);

CREATE TABLE IF NOT EXISTS kb_vectors (
    chunk_id TEXT PRIMARY KEY REFERENCES kb_chunks(id) ON DELETE CASCADE,
    model    TEXT NOT NULL,
    dim      INTEGER NOT NULL,
    vec      BLOB NOT NULL
);

CREATE VIRTUAL TABLE IF NOT EXISTS kb_fts USING fts5(
    content, context,
    content = 'kb_chunks', content_rowid = 'rid',
    tokenize = 'unicode61 remove_diacritics 2'
);
CREATE TRIGGER IF NOT EXISTS kb_chunks_ai AFTER INSERT ON kb_chunks BEGIN
    INSERT INTO kb_fts (rowid, content, context) VALUES (new.rid, new.content, new.context);
END;
CREATE TRIGGER IF NOT EXISTS kb_chunks_ad AFTER DELETE ON kb_chunks BEGIN
    INSERT INTO kb_fts (kb_fts, rowid, content, context)
        VALUES ('delete', old.rid, old.content, old.context);
END;
CREATE TRIGGER IF NOT EXISTS kb_chunks_au AFTER UPDATE OF content, context ON kb_chunks BEGIN
    INSERT INTO kb_fts (kb_fts, rowid, content, context)
        VALUES ('delete', old.rid, old.content, old.context);
    INSERT INTO kb_fts (rowid, content, context) VALUES (new.rid, new.content, new.context);
END;
