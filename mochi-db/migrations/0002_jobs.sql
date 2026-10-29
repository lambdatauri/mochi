CREATE TABLE jobs (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN (
        'source_reconciliation', 'full_file_hashing', 'metadata_import',
        'preview_generation', 'ai_analysis', 'search_projection',
        'xmp_writeback', 'cache_relocation', 'artifact_download'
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
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX jobs_claimable ON jobs(state, available_at, id);
CREATE INDEX jobs_expired_leases ON jobs(state, lease_expires_at);
