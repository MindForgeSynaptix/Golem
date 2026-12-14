-- golem-bench výsledky (docs/13 kap. 1, docs/16). Jeden běh = jedna sada úloh × opakování.
CREATE TABLE IF NOT EXISTS eval_runs (
    run_id      TEXT PRIMARY KEY,                -- ULID
    started_at  TEXT NOT NULL,
    finished_at TEXT,
    suite       TEXT NOT NULL,                   -- dev | holdout
    variant_id  TEXT NOT NULL DEFAULT 'current', -- varianta RSI (F3+)
    config      TEXT NOT NULL                    -- JSON: model, profil, režim, filtr, opakování
);

CREATE TABLE IF NOT EXISTS eval_results (
    run_id      TEXT    NOT NULL REFERENCES eval_runs(run_id),
    task_id     TEXT    NOT NULL,
    attempt     INTEGER NOT NULL,                -- 1..repeat
    status      TEXT    NOT NULL,                -- pass | fail | skipped | error
    score       REAL,
    session_id  TEXT,
    turns       INTEGER,
    tool_calls  INTEGER,
    tool_errors INTEGER,
    invalid_tool_calls INTEGER,
    tokens_in   INTEGER,
    tokens_cached INTEGER,
    tokens_out  INTEGER,
    gen_tok_s   REAL,
    time_ms     INTEGER,
    detail      TEXT,                            -- JSON: výsledky částí verifikátoru, důvod skipu
    PRIMARY KEY (run_id, task_id, attempt)
);
