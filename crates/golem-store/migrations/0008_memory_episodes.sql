-- Původní epizody ke vzpomínkám (docs/06 kap. 5, F3 blok 8). Vzpomínka je výtah z rozhovoru;
-- epizoda drží původní znění (po redakci tajemství), aby se neztratily hodnoty a příkazy.
CREATE TABLE IF NOT EXISTS memory_episodes (
    rid         INTEGER PRIMARY KEY,
    id          TEXT NOT NULL UNIQUE,           -- ULID
    session_id  TEXT,
    text        TEXT NOT NULL,
    created_at  TEXT NOT NULL                   -- RFC 3339 (UTC)
);

-- Ze kterých epizod vzpomínka vychází (zápis i pozdější posílení).
CREATE TABLE IF NOT EXISTS memory_sources (
    node_id     TEXT NOT NULL REFERENCES memory_nodes(id) ON DELETE CASCADE,
    episode_id  TEXT NOT NULL REFERENCES memory_episodes(id) ON DELETE CASCADE,
    PRIMARY KEY (node_id, episode_id)
);
CREATE INDEX IF NOT EXISTS idx_memory_sources_episode ON memory_sources (episode_id);

-- Úseky epizod s vektorem: hledá se podle nich a do kontextu jde jen úsek, který sedí na dotaz.
CREATE TABLE IF NOT EXISTS memory_episode_chunks (
    episode_id  TEXT NOT NULL REFERENCES memory_episodes(id) ON DELETE CASCADE,
    n           INTEGER NOT NULL,
    text        TEXT NOT NULL,
    model       TEXT,                           -- NULL = vektor zatím chybí
    dim         INTEGER,
    vec         BLOB,
    PRIMARY KEY (episode_id, n)
);

CREATE VIRTUAL TABLE IF NOT EXISTS memory_episode_fts USING fts5(
    text,
    content = 'memory_episodes', content_rowid = 'rid',
    tokenize = 'unicode61 remove_diacritics 2'
);
CREATE TRIGGER IF NOT EXISTS memory_episodes_ai AFTER INSERT ON memory_episodes BEGIN
    INSERT INTO memory_episode_fts (rowid, text) VALUES (new.rid, new.text);
END;
CREATE TRIGGER IF NOT EXISTS memory_episodes_ad AFTER DELETE ON memory_episodes BEGIN
    INSERT INTO memory_episode_fts (memory_episode_fts, rowid, text) VALUES ('delete', old.rid, old.text);
END;
