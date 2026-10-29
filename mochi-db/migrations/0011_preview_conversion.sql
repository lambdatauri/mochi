-- WebP previews (ADR 0011) add the `preview_conversion` job kind. SQLite
-- cannot change a CHECK constraint, so the jobs table is rebuilt with every
-- row, column, and index kept. No table references jobs.
CREATE TABLE jobs_rebuilt (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN (
        'source_reconciliation', 'full_file_hashing', 'metadata_import',
        'preview_generation', 'preview_conversion', 'ai_analysis',
        'search_projection', 'xmp_writeback', 'cache_relocation',
        'artifact_download'
    )),
    idempotency_key TEXT NOT NULL UNIQUE,
    payload_json TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'queued' CHECK (state IN (
        'queued', 'running', 'completed', 'failed', 'cancelled'
    )),
    attempts INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    available_at INTEGER NOT NULL,
    lease_expires_at INTEGER,
    lease_token TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    last_error TEXT,
    origin TEXT NOT NULL DEFAULT 'automatic' CHECK (origin IN ('user', 'automatic'))
);
-- Keep rowids: claims are FIFO by rowid among ready jobs.
INSERT INTO jobs_rebuilt (rowid, id, kind, idempotency_key, payload_json, state, attempts,
    available_at, lease_expires_at, lease_token, created_at, updated_at, last_error, origin)
SELECT rowid, id, kind, idempotency_key, payload_json, state, attempts,
    available_at, lease_expires_at, lease_token, created_at, updated_at, last_error, origin
FROM jobs;
DROP TABLE jobs;
ALTER TABLE jobs_rebuilt RENAME TO jobs;
CREATE INDEX jobs_claimable ON jobs(state, available_at, id);
CREATE INDEX jobs_expired_leases ON jobs(state, lease_expires_at);
CREATE INDEX jobs_ready ON jobs(state, available_at);
CREATE INDEX jobs_ready_by_kind ON jobs(kind, state, available_at);
CREATE INDEX jobs_updated_id ON jobs(updated_at DESC, id DESC);
