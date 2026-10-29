-- A source remembers where it lives on its volume, so it can be found again
-- after the volume returns under another drive letter or mount point.
-- `volume_id` (0001) holds the platform volume identity.
ALTER TABLE library_sources ADD COLUMN volume_relative_key BLOB;
ALTER TABLE library_sources ADD COLUMN volume_label TEXT;
