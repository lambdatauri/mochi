-- Editable analysis results (plan §6.5, ADR 0007).

CREATE TABLE keywords (
    id TEXT PRIMARY KEY,
    normalized TEXT NOT NULL UNIQUE CHECK (length(normalized) > 0),
    display TEXT NOT NULL CHECK (length(display) > 0)
);

-- One row per logical asset, model, and prompt (plan §6.4). Re-analysis with
-- the same key replaces the row; user edits live in their own tables.
CREATE TABLE analyses (
    id TEXT PRIMARY KEY,
    asset_id TEXT NOT NULL REFERENCES content_assets(id) ON DELETE CASCADE,
    model_identity TEXT NOT NULL CHECK (length(model_identity) > 0),
    prompt_version TEXT NOT NULL CHECK (length(prompt_version) > 0),
    preview_sha256 TEXT CHECK (preview_sha256 IS NULL OR length(preview_sha256) = 64),
    description TEXT NOT NULL,
    categories_json TEXT NOT NULL,
    duration_ms INTEGER NOT NULL CHECK (duration_ms >= 0),
    completed_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE (asset_id, model_identity, prompt_version)
);

CREATE INDEX analyses_current ON analyses(asset_id, completed_at);

CREATE TABLE analysis_tags (
    analysis_id TEXT NOT NULL REFERENCES analyses(id) ON DELETE CASCADE,
    keyword_id TEXT NOT NULL REFERENCES keywords(id),
    position INTEGER NOT NULL CHECK (position >= 0),
    PRIMARY KEY (analysis_id, keyword_id)
) WITHOUT ROWID;

CREATE INDEX analysis_tags_keyword ON analysis_tags(keyword_id);

-- Keywords imported from each location's XMP (plan §4.1), filled once XMP
-- import is wired into indexing.
CREATE TABLE location_keywords (
    location_id TEXT NOT NULL REFERENCES file_locations(id) ON DELETE CASCADE,
    keyword_id TEXT NOT NULL REFERENCES keywords(id),
    display TEXT NOT NULL CHECK (length(display) > 0),
    PRIMARY KEY (location_id, keyword_id)
) WITHOUT ROWID;

CREATE INDEX location_keywords_keyword ON location_keywords(keyword_id);

-- The user edit layer, keyed by logical asset so duplicate copies share it.
CREATE TABLE asset_description_overrides (
    asset_id TEXT PRIMARY KEY REFERENCES content_assets(id) ON DELETE CASCADE,
    description TEXT NOT NULL,
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
) WITHOUT ROWID;

CREATE TABLE asset_tag_edits (
    asset_id TEXT NOT NULL REFERENCES content_assets(id) ON DELETE CASCADE,
    keyword_id TEXT NOT NULL REFERENCES keywords(id),
    op TEXT NOT NULL CHECK (op IN ('add', 'remove')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    PRIMARY KEY (asset_id, keyword_id)
) WITHOUT ROWID;

CREATE INDEX asset_tag_edits_keyword ON asset_tag_edits(keyword_id);

CREATE TABLE asset_category_edits (
    asset_id TEXT NOT NULL REFERENCES content_assets(id) ON DELETE CASCADE,
    category TEXT NOT NULL CHECK (category IN (
        'people', 'animals', 'nature', 'landscape', 'architecture', 'interiors',
        'street', 'travel', 'events', 'sports', 'food', 'product', 'vehicles',
        'art-abstract', 'documents', 'other'
    )),
    op TEXT NOT NULL CHECK (op IN ('add', 'remove')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    PRIMARY KEY (asset_id, category)
) WITHOUT ROWID;

CREATE TABLE vocabulary_rules (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN ('map', 'block', 'hide')),
    source_keyword_id TEXT NOT NULL REFERENCES keywords(id),
    target_keyword_id TEXT REFERENCES keywords(id),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE (kind, source_keyword_id),
    CHECK ((kind = 'map') = (target_keyword_id IS NOT NULL)),
    CHECK (target_keyword_id IS NULL OR target_keyword_id != source_keyword_id)
);

-- Derived projection, rebuilt from the layers above and never edited directly.
CREATE TABLE asset_keywords (
    asset_id TEXT NOT NULL REFERENCES content_assets(id) ON DELETE CASCADE,
    keyword_id TEXT NOT NULL REFERENCES keywords(id),
    origin TEXT NOT NULL CHECK (origin IN ('lightroom_xmp', 'loupe_ai', 'loupe_user')),
    display TEXT NOT NULL,
    PRIMARY KEY (asset_id, keyword_id, origin)
) WITHOUT ROWID;

CREATE INDEX asset_keywords_keyword ON asset_keywords(keyword_id);

CREATE TABLE asset_categories (
    asset_id TEXT NOT NULL REFERENCES content_assets(id) ON DELETE CASCADE,
    category TEXT NOT NULL,
    PRIMARY KEY (asset_id, category)
) WITHOUT ROWID;

-- Assets whose projection must be rebuilt after a vocabulary change.
CREATE TABLE projection_dirty (
    asset_id TEXT PRIMARY KEY REFERENCES content_assets(id) ON DELETE CASCADE
) WITHOUT ROWID;

-- The most recent bulk edit, kept for one level of exact undo.
CREATE TABLE bulk_edit_batches (
    id TEXT PRIMARY KEY,
    operation_json TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('pending', 'applied', 'undone')),
    skipped INTEGER NOT NULL DEFAULT 0 CHECK (skipped >= 0),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE bulk_edit_assets (
    batch_id TEXT NOT NULL REFERENCES bulk_edit_batches(id) ON DELETE CASCADE,
    asset_id TEXT NOT NULL REFERENCES content_assets(id) ON DELETE CASCADE,
    applied INTEGER NOT NULL DEFAULT 0 CHECK (applied IN (0, 1)),
    PRIMARY KEY (batch_id, asset_id)
) WITHOUT ROWID;

-- The value each changed edit row had before the bulk edit; NULL means the
-- row did not exist.
CREATE TABLE bulk_edit_prior_rows (
    batch_id TEXT NOT NULL,
    asset_id TEXT NOT NULL,
    row_kind TEXT NOT NULL CHECK (row_kind IN ('tag', 'category', 'description')),
    row_key TEXT NOT NULL,
    prior_value TEXT,
    PRIMARY KEY (batch_id, asset_id, row_kind, row_key),
    FOREIGN KEY (batch_id, asset_id)
        REFERENCES bulk_edit_assets(batch_id, asset_id) ON DELETE CASCADE
) WITHOUT ROWID;
