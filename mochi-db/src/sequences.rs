//! Reads behind the Sequences view (ADR 0019). Sequences are derived from
//! capture metadata each time they are listed, so they never go stale and
//! need no table of their own.

use mochi_core::sequences::SequenceFrame;
use rusqlite::Connection;
use uuid::Uuid;

use crate::browse::{LibraryAsset, library_assets};
use crate::{DbError, PooledReader};

/// Capture metadata of every browsable RAW image that has a capture time.
/// Processed images are exports of a capture, not frames of a burst, so they
/// are left out (ADR 0034).
fn sequence_frames(connection: &Connection) -> Result<Vec<SequenceFrame>, DbError> {
    let mut statement = connection.prepare_cached(
        "SELECT m.asset_id, \
         NULLIF(TRIM(COALESCE(m.camera_make, '') || ' ' || COALESCE(m.camera_model, '')), ''), \
         m.lens, m.focal_length_mm, m.captured_at, m.shutter_seconds \
         FROM asset_raw_metadata m JOIN content_assets a ON a.id = m.asset_id \
         WHERE m.captured_at IS NOT NULL AND a.media_kind = 'raw' AND EXISTS (SELECT 1 FROM file_locations l \
          WHERE l.asset_id = m.asset_id AND l.availability != 'missing')",
    )?;
    let rows = statement.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get(1)?,
            row.get(2)?,
            row.get::<_, Option<f64>>(3)?,
            row.get(4)?,
            row.get::<_, Option<f64>>(5)?,
        ))
    })?;
    rows.map(|row| {
        let (id, camera, lens, focal, captured_at, shutter) = row?;
        Ok(SequenceFrame {
            asset_id: Uuid::parse_str(&id)?,
            camera,
            lens,
            focal_length_mm: focal.map(|value| value as f32),
            captured_at,
            shutter_seconds: shutter.map(|value| value as f32),
        })
    })
    .collect()
}

impl PooledReader {
    pub fn sequence_frames(&self) -> Result<Vec<SequenceFrame>, DbError> {
        sequence_frames(self)
    }

    pub fn library_assets(&self, ids: &[Uuid]) -> Result<Vec<LibraryAsset>, DbError> {
        library_assets(self, ids)
    }
}

#[cfg(test)]
mod tests {
    use rusqlite::params;

    use super::*;
    use crate::Database;
    use crate::test_support::{key, register};

    fn capture(db: &Database, asset: Uuid, captured_at: Option<i64>) {
        db.connection
            .execute(
                "INSERT INTO asset_raw_metadata(asset_id, camera_make, camera_model, lens, \
                 captured_at, shutter_seconds, focal_length_mm, raw_width, raw_height) \
                 VALUES (?1, 'Sony', 'ILCE-7M3', 'FE 24mm', ?2, 13.0, 24.0, 6000, 4000)",
                params![asset.to_string(), captured_at],
            )
            .unwrap();
    }

    #[test]
    fn frames_cover_browsable_images_with_a_capture_time() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let timed = register(&mut db, source, "a.arw", 1, 0);
        let untimed = register(&mut db, source, "b.arw", 2, 0);
        let export = register(&mut db, source, "a-edit.tif", 3, 0);
        capture(&db, timed, Some(1_000));
        capture(&db, untimed, None);
        capture(&db, export, Some(1_000));
        let frames = sequence_frames(&db.connection).unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].asset_id, timed);
        assert_eq!(frames[0].camera.as_deref(), Some("Sony ILCE-7M3"));
        assert_eq!(frames[0].focal_length_mm, Some(24.0));
        assert_eq!(frames[0].shutter_seconds, Some(13.0));

        db.connection
            .execute("UPDATE file_locations SET availability = 'missing'", [])
            .unwrap();
        assert!(sequence_frames(&db.connection).unwrap().is_empty());
    }

    #[test]
    fn tiles_come_back_in_the_requested_order() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let first = register(&mut db, source, "first.arw", 1, 0);
        let second = register(&mut db, source, "second.arw", 2, 0);
        let assets = library_assets(&db.connection, &[second, Uuid::new_v4(), first]).unwrap();
        let ids: Vec<Uuid> = assets.iter().map(|asset| asset.asset_id).collect();
        assert_eq!(ids, [second, first]);
        assert_eq!(assets[0].display_path, "second.arw");
    }
}
