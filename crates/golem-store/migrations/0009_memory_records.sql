-- Záznamy rozhovorů bez vzpomínky (docs/06 kap. 5, F3 blok 9). Epizoda, ze které nevznikla
-- žádná vzpomínka, zůstane jako samostatný záznam: má vlastní scope, původ odpovědi a životnost.
ALTER TABLE memory_episodes ADD COLUMN scope TEXT;
ALTER TABLE memory_episodes ADD COLUMN origin TEXT;                    -- NULL = epizoda vzpomínky; 'tools' | 'claim'
ALTER TABLE memory_episodes ADD COLUMN source TEXT;                    -- z čeho agent vycházel (nástroj a soubor)
ALTER TABLE memory_episodes ADD COLUMN used_at TEXT;                   -- poslední citace [m:id]
ALTER TABLE memory_episodes ADD COLUMN uses INTEGER NOT NULL DEFAULT 0;
ALTER TABLE memory_episodes ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0;     -- agent ho zapomněl (`memory forget`): nevybavuje se
CREATE INDEX IF NOT EXISTS idx_memory_episodes_origin ON memory_episodes (origin, scope) WHERE origin IS NOT NULL;
