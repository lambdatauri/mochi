CREATE TABLE library_sources (
    id TEXT PRIMARY KEY,
    path_key BLOB NOT NULL UNIQUE CHECK (length(path_key) > 0),
    display_path TEXT NOT NULL,
    volume_id TEXT,
    availability TEXT NOT NULL DEFAULT 'online' CHECK (availability IN ('online', 'offline')),
    xmp_writeback_enabled INTEGER NOT NULL DEFAULT 0 CHECK (xmp_writeback_enabled IN (0, 1)),
    scan_generation INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE content_assets (
    id TEXT PRIMARY KEY,
    hash_algorithm TEXT NOT NULL CHECK (hash_algorithm = 'blake3'),
    content_hash BLOB NOT NULL CHECK (length(content_hash) = 32),
    byte_length INTEGER NOT NULL CHECK (byte_length >= 0),
    discovered_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    orphaned_at TEXT,
    UNIQUE (hash_algorithm, content_hash, byte_length)
);

CREATE TABLE file_locations (
    id TEXT PRIMARY KEY,
    asset_id TEXT NOT NULL REFERENCES content_assets(id),
    source_id TEXT NOT NULL REFERENCES library_sources(id),
    relative_path_key BLOB NOT NULL CHECK (length(relative_path_key) > 0),
    relative_display_path TEXT NOT NULL,
    byte_length INTEGER NOT NULL CHECK (byte_length >= 0),
    modified_ns INTEGER NOT NULL,
    file_identity BLOB CHECK (file_identity IS NULL OR length(file_identity) > 0),
    last_seen_generation INTEGER NOT NULL DEFAULT 0,
    availability TEXT NOT NULL DEFAULT 'online' CHECK (availability IN ('online', 'missing', 'offline')),
    UNIQUE (source_id, relative_path_key)
);

CREATE INDEX file_locations_asset_id ON file_locations(asset_id);
