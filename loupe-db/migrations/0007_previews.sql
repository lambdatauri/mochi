-- One row per logical asset and preview-generator version (plan §5.1). A
-- failed row records a permanent failure so the asset is not retried on every
-- scan; deleting the row requeues it.
CREATE TABLE previews (
    asset_id TEXT NOT NULL REFERENCES content_assets(id) ON DELETE CASCADE,
    generator_version TEXT NOT NULL CHECK (length(generator_version) > 0),
    status TEXT NOT NULL CHECK (status IN ('ready', 'failed')),
    origin TEXT CHECK (origin IS NULL OR origin IN ('embedded', 'half_size_demosaic')),
    preview_path TEXT,
    preview_sha256 TEXT CHECK (preview_sha256 IS NULL OR length(preview_sha256) = 64),
    preview_width INTEGER,
    preview_height INTEGER,
    preview_bytes INTEGER,
    thumbnail_path TEXT,
    thumbnail_sha256 TEXT CHECK (thumbnail_sha256 IS NULL OR length(thumbnail_sha256) = 64),
    thumbnail_width INTEGER,
    thumbnail_height INTEGER,
    thumbnail_bytes INTEGER,
    error_kind TEXT,
    error_message TEXT,
    generated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    PRIMARY KEY (asset_id, generator_version),
    CHECK (
        (status = 'ready' AND origin IS NOT NULL AND preview_path IS NOT NULL
         AND preview_sha256 IS NOT NULL AND thumbnail_path IS NOT NULL
         AND thumbnail_sha256 IS NOT NULL AND error_kind IS NULL)
        OR (status = 'failed' AND error_kind IS NOT NULL AND preview_path IS NULL)
    )
) WITHOUT ROWID;

-- Camera metadata read by the preview worker; independent of the preview version.
CREATE TABLE asset_raw_metadata (
    asset_id TEXT PRIMARY KEY REFERENCES content_assets(id) ON DELETE CASCADE,
    camera_make TEXT,
    camera_model TEXT,
    lens TEXT,
    captured_at INTEGER,
    iso REAL,
    shutter_seconds REAL,
    aperture REAL,
    focal_length_mm REAL,
    raw_width INTEGER NOT NULL CHECK (raw_width >= 0),
    raw_height INTEGER NOT NULL CHECK (raw_height >= 0),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
) WITHOUT ROWID;
