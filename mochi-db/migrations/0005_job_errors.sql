-- Sanitized reason for the latest failed attempt, shown in the UI.
ALTER TABLE jobs ADD COLUMN last_error TEXT;

-- Claims are FIFO by insertion order among ready jobs; SQLite appends the
-- rowid to every index, so these serve `ORDER BY available_at, rowid`.
CREATE INDEX jobs_ready ON jobs(state, available_at);
CREATE INDEX jobs_ready_by_kind ON jobs(kind, state, available_at);
