-- Hash jobs record the size the scan found, so progress can report the data
-- left to hash. Inserts copy the payload's `byte_length` into
-- `progress_bytes`, and the progress index carries it, so summing pending
-- sizes reads only the index, like the counts. Queries must repeat the index
-- expressions exactly.
ALTER TABLE jobs ADD COLUMN progress_bytes INTEGER;
DROP INDEX jobs_source_progress;
CREATE INDEX jobs_source_progress ON jobs(
    kind,
    json_extract(payload_json, '$.source_id'),
    json_extract(payload_json, '$.generation'),
    state,
    progress_bytes
);
