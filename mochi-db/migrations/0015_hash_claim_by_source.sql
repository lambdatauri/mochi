-- Hashing claims take the oldest queued job of the source with the fewest
-- running ones, so folders on different disks hash at the same time instead
-- of the oldest folder's queue holding every worker. This index serves both
-- the per-source running count and the oldest queued job. Queries must repeat
-- the expression exactly.
CREATE INDEX jobs_source_claim ON jobs(
    kind,
    json_extract(payload_json, '$.source_id'),
    state,
    available_at
);
