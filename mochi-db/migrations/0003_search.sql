CREATE TABLE search_documents (
    id INTEGER PRIMARY KEY,
    asset_id TEXT NOT NULL UNIQUE REFERENCES content_assets(id) ON DELETE CASCADE,
    description TEXT NOT NULL DEFAULT '',
    tags TEXT NOT NULL DEFAULT '',
    categories TEXT NOT NULL DEFAULT '',
    filename TEXT NOT NULL DEFAULT '',
    folder TEXT NOT NULL DEFAULT ''
);

CREATE VIRTUAL TABLE search_fts USING fts5(
    description, tags, categories, filename, folder,
    content = 'search_documents', content_rowid = 'id',
    tokenize = 'unicode61'
);

CREATE TRIGGER search_documents_insert AFTER INSERT ON search_documents BEGIN
    INSERT INTO search_fts(rowid, description, tags, categories, filename, folder)
    VALUES (new.id, new.description, new.tags, new.categories, new.filename, new.folder);
END;

CREATE TRIGGER search_documents_delete AFTER DELETE ON search_documents BEGIN
    INSERT INTO search_fts(search_fts, rowid, description, tags, categories, filename, folder)
    VALUES ('delete', old.id, old.description, old.tags, old.categories, old.filename, old.folder);
END;

CREATE TRIGGER search_documents_update AFTER UPDATE ON search_documents BEGIN
    INSERT INTO search_fts(search_fts, rowid, description, tags, categories, filename, folder)
    VALUES ('delete', old.id, old.description, old.tags, old.categories, old.filename, old.folder);
    INSERT INTO search_fts(rowid, description, tags, categories, filename, folder)
    VALUES (new.id, new.description, new.tags, new.categories, new.filename, new.folder);
END;
