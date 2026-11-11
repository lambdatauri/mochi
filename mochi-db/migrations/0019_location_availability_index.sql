-- Dashboard counts, browse totals and the duplicates view filter locations by
-- asset and availability. Covering both columns answers them from the index
-- instead of reading every location row. It also serves every lookup by
-- asset_id alone, so the old single-column index goes.
CREATE INDEX IF NOT EXISTS file_locations_asset_availability ON file_locations(asset_id, availability);
DROP INDEX IF EXISTS file_locations_asset_id;
