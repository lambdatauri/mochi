-- Verified hashes keyed by trustworthy physical identity. A row is reusable
-- only while size and modification time still match.
CREATE TABLE location_hash_cache (
    file_identity BLOB PRIMARY KEY CHECK (length(file_identity) > 0),
    byte_length INTEGER NOT NULL CHECK (byte_length >= 0),
    modified_ns INTEGER NOT NULL,
    hash_algorithm TEXT NOT NULL CHECK (hash_algorithm = 'blake3'),
    content_hash BLOB NOT NULL CHECK (length(content_hash) = 32),
    verified_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
) WITHOUT ROWID;

CREATE INDEX file_locations_source_generation
    ON file_locations(source_id, last_seen_generation);

-- History of local runtime probes. The latest row for a key decides whether
-- a profile may be activated; any change to a key column requires a re-probe.
CREATE TABLE capability_probes (
    id TEXT PRIMARY KEY,
    capability_fingerprint TEXT NOT NULL CHECK (length(capability_fingerprint) > 0),
    matrix_version INTEGER NOT NULL CHECK (matrix_version > 0),
    support_row_id TEXT,
    backend TEXT NOT NULL CHECK (length(backend) > 0),
    runtime_artifact TEXT NOT NULL CHECK (length(runtime_artifact) > 0),
    model_artifact TEXT NOT NULL CHECK (length(model_artifact) > 0),
    projector_artifact TEXT NOT NULL CHECK (length(projector_artifact) > 0),
    prompt_version TEXT NOT NULL CHECK (length(prompt_version) > 0),
    app_version TEXT NOT NULL CHECK (length(app_version) > 0),
    outcome TEXT NOT NULL CHECK (outcome IN ('passed', 'failed', 'timed_out')),
    duration_ms INTEGER NOT NULL CHECK (duration_ms >= 0),
    images_per_hour REAL CHECK (images_per_hour IS NULL OR images_per_hour > 0),
    diagnostic TEXT,
    probed_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX capability_probes_key ON capability_probes(
    capability_fingerprint, matrix_version, backend, runtime_artifact,
    model_artifact, projector_artifact, prompt_version, app_version, probed_at
);
