-- Processed images (ADR 0034): TIFF exports are indexed in their own library
-- section, ordered by capture time, newest first.

-- Which section an asset belongs to, decided by the extension of the location
-- that first registered it. Every asset before this migration is RAW or DNG.
ALTER TABLE content_assets ADD COLUMN media_kind TEXT NOT NULL DEFAULT 'raw'
    CHECK (media_kind IN ('raw', 'processed'));

-- Seconds since the Unix epoch used to order the Processed section: the
-- capture time once the preview worker has read it, otherwise the original's
-- modification time when it was registered.
ALTER TABLE content_assets ADD COLUMN taken_at INTEGER NOT NULL DEFAULT 0;

UPDATE content_assets SET taken_at = COALESCE(
    (SELECT m.captured_at FROM asset_raw_metadata m WHERE m.asset_id = content_assets.id),
    (SELECT MIN(l.modified_ns) / 1000000000 FROM file_locations l
     WHERE l.asset_id = content_assets.id),
    0);

-- Raw browsing filters by kind in discovery order; processed browsing in
-- descending capture order.
CREATE INDEX content_assets_kind_discovered ON content_assets(media_kind, discovered_at, id);
CREATE INDEX content_assets_kind_taken ON content_assets(media_kind, taken_at DESC, id DESC);

-- Processed previews are decoded directly, a new origin. SQLite cannot change
-- a CHECK constraint, so previews is rebuilt with every row kept. No table
-- references previews.
CREATE TABLE previews_rebuilt (
    asset_id TEXT NOT NULL REFERENCES content_assets(id) ON DELETE CASCADE,
    generator_version TEXT NOT NULL CHECK (length(generator_version) > 0),
    status TEXT NOT NULL CHECK (status IN ('ready', 'failed')),
    origin TEXT CHECK (origin IS NULL OR origin IN ('embedded', 'half_size_demosaic', 'decoded')),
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
INSERT INTO previews_rebuilt SELECT asset_id, generator_version, status, origin, preview_path,
    preview_sha256, preview_width, preview_height, preview_bytes, thumbnail_path,
    thumbnail_sha256, thumbnail_width, thumbnail_height, thumbnail_bytes, error_kind,
    error_message, generated_at FROM previews;
DROP TABLE previews;
ALTER TABLE previews_rebuilt RENAME TO previews;
