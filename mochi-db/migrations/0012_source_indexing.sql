-- Scanning and hashing can be paused per source; the flag survives restarts.
ALTER TABLE library_sources ADD COLUMN indexing_paused INTEGER NOT NULL DEFAULT 0
    CHECK (indexing_paused IN (0, 1));

-- Per-source indexing progress counts scan and hash jobs by source and
-- scan generation. Queries must repeat these expressions exactly.
CREATE INDEX jobs_source_progress ON jobs(
    kind,
    json_extract(payload_json, '$.source_id'),
    json_extract(payload_json, '$.generation'),
    state
);
