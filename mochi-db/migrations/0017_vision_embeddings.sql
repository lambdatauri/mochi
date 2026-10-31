-- The scene pack (ADR 0029) adds the `vision_embedding` job kind and the
-- `asset_embeddings` table. SQLite cannot change a CHECK constraint, so the
-- jobs table is rebuilt with every row, column, and index kept, as in 0016.
CREATE TABLE jobs_rebuilt (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN (
        'source_reconciliation', 'full_file_hashing', 'metadata_import',
        'preview_generation', 'preview_conversion', 'ai_analysis', 'ai_plugin',
        'vision_embedding',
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
    origin TEXT NOT NULL DEFAULT 'automatic' CHECK (origin IN ('user', 'automatic')),
    progress_bytes INTEGER
);
-- Keep rowids: claims are FIFO by rowid among ready jobs.
INSERT INTO jobs_rebuilt (rowid, id, kind, idempotency_key, payload_json, state, attempts,
    available_at, lease_expires_at, lease_token, created_at, updated_at, last_error, origin,
    progress_bytes)
SELECT rowid, id, kind, idempotency_key, payload_json, state, attempts,
    available_at, lease_expires_at, lease_token, created_at, updated_at, last_error, origin,
    progress_bytes
FROM jobs;
DROP TABLE jobs;
ALTER TABLE jobs_rebuilt RENAME TO jobs;
CREATE INDEX jobs_claimable ON jobs(state, available_at, id);
CREATE INDEX jobs_expired_leases ON jobs(state, lease_expires_at);
CREATE INDEX jobs_ready ON jobs(state, available_at);
CREATE INDEX jobs_ready_by_kind ON jobs(kind, state, available_at);
CREATE INDEX jobs_updated_id ON jobs(updated_at DESC, id DESC);
CREATE INDEX jobs_source_progress ON jobs(
    kind,
    json_extract(payload_json, '$.source_id'),
    json_extract(payload_json, '$.generation'),
    state,
    progress_bytes
);
CREATE INDEX jobs_source_claim ON jobs(
    kind,
    json_extract(payload_json, '$.source_id'),
    state,
    available_at
);

-- One image embedding per logical asset, model, and preprocessing version,
-- as little-endian IEEE half-precision floats. Tags are derived from it
-- when the projection is built; the preview hash is provenance only.
CREATE TABLE asset_embeddings (
    asset_id TEXT NOT NULL REFERENCES content_assets(id) ON DELETE CASCADE,
    model_identity TEXT NOT NULL CHECK (length(model_identity) > 0),
    preprocess_version INTEGER NOT NULL CHECK (preprocess_version > 0),
    vector BLOB NOT NULL CHECK (length(vector) > 0 AND length(vector) % 2 = 0),
    preview_sha256 TEXT CHECK (preview_sha256 IS NULL OR length(preview_sha256) = 64),
    duration_ms INTEGER NOT NULL CHECK (duration_ms >= 0),
    completed_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    PRIMARY KEY (asset_id, model_identity, preprocess_version)
) WITHOUT ROWID;
CREATE INDEX asset_embeddings_model ON asset_embeddings(model_identity, preprocess_version);
