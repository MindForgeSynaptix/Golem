-- Větve relací (docs/04 kap. 9, docs/13): rodičovská relace a tah, od kterého se větví.
ALTER TABLE sessions ADD COLUMN parent_session_id TEXT;
ALTER TABLE sessions ADD COLUMN branch_turn INTEGER;
