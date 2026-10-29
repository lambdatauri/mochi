CREATE TABLE settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL,
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);
-- A verified model stays where the user keeps it, so its location is a
-- native path key rather than a cache-relative path.
CREATE TABLE model_profiles (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN ('bonsai', 'custom_gguf')),
    model_identity TEXT NOT NULL CHECK (length(model_identity) > 0),
    model_path_key BLOB NOT NULL CHECK (length(model_path_key) > 0),
    projector_path_key BLOB NOT NULL CHECK (length(projector_path_key) > 0),
    verified_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);
-- Runtimes are installed under the cache; files_json lists each installed
-- file and its SHA-256 so it is verified again before every launch.
CREATE TABLE installed_runtimes (
    backend TEXT PRIMARY KEY CHECK (backend IN ('cpu', 'cuda')),
    artifact_id TEXT NOT NULL,
    rel_dir TEXT NOT NULL CHECK (length(rel_dir) > 0),
    files_json TEXT NOT NULL,
    verified_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);
CREATE TABLE asset_groups (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    name_key TEXT NOT NULL UNIQUE,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);
CREATE TABLE asset_group_members (
    group_id TEXT NOT NULL REFERENCES asset_groups(id) ON DELETE CASCADE,
    asset_id TEXT NOT NULL REFERENCES content_assets(id) ON DELETE CASCADE,
    added_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    PRIMARY KEY (group_id, asset_id)
) WITHOUT ROWID;
CREATE INDEX asset_group_members_asset ON asset_group_members(asset_id);
CREATE TABLE asset_group_tags (
    group_id TEXT NOT NULL REFERENCES asset_groups(id) ON DELETE CASCADE,
    keyword_id TEXT NOT NULL REFERENCES keywords(id),
    PRIMARY KEY (group_id, keyword_id)
) WITHOUT ROWID;
ALTER TABLE jobs ADD COLUMN origin TEXT NOT NULL DEFAULT 'automatic'
    CHECK (origin IN ('user', 'automatic'));
ALTER TABLE library_sources ADD COLUMN analysis_mode TEXT NOT NULL DEFAULT 'manual'
    CHECK (analysis_mode IN ('manual', 'automatic'));
CREATE INDEX asset_raw_metadata_captured_at ON asset_raw_metadata(captured_at);
CREATE INDEX asset_raw_metadata_camera_model ON asset_raw_metadata(camera_model);
CREATE INDEX asset_raw_metadata_lens ON asset_raw_metadata(lens);
CREATE INDEX asset_keywords_keyword_asset ON asset_keywords(keyword_id, asset_id);
CREATE INDEX jobs_updated_id ON jobs(updated_at DESC, id DESC);
