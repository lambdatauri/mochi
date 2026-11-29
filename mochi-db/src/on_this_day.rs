//! Reads behind the On This Day view (ADR 0038): browsable RAW images taken
//! on one calendar day of any year, grouped by year.
//!
//! LibRaw turns the camera's clock time into Unix time with the computer's
//! time zone, so the day is read back in local time. This matches the date
//! the camera showed when the photo was taken, as long as the zone has not
//! changed since indexing.

use rusqlite::{Connection, params};
use uuid::Uuid;

use crate::{DbError, PooledReader};

/// The images of one year taken on the chosen day, in capture order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DayInYear {
    pub year: i32,
    pub asset_ids: Vec<Uuid>,
}

/// Images taken on `month`-`day` in every year, newest year first. Processed
/// exports are left out, as in Sequences (ADR 0034).
fn on_this_day(connection: &Connection, month: u32, day: u32) -> Result<Vec<DayInYear>, DbError> {
    let mut statement = connection.prepare_cached(
        "SELECT m.asset_id, CAST(strftime('%Y', m.captured_at, 'unixepoch', 'localtime') AS INTEGER) \
         FROM asset_raw_metadata m JOIN content_assets a ON a.id = m.asset_id \
         WHERE m.captured_at IS NOT NULL AND a.media_kind = 'raw' \
         AND strftime('%m-%d', m.captured_at, 'unixepoch', 'localtime') = ?1 \
         AND EXISTS (SELECT 1 FROM file_locations l \
          WHERE l.asset_id = m.asset_id AND l.availability != 'missing') \
         ORDER BY 2 DESC, m.captured_at, m.asset_id",
    )?;
    let rows = statement.query_map(params![format!("{month:02}-{day:02}")], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, i32>(1)?))
    })?;
    let mut years: Vec<DayInYear> = Vec::new();
    for row in rows {
        let (id, year) = row?;
        let id = Uuid::parse_str(&id)?;
        match years.last_mut() {
            Some(last) if last.year == year => last.asset_ids.push(id),
            _ => years.push(DayInYear {
                year,
                asset_ids: vec![id],
            }),
        }
    }
    Ok(years)
}

impl PooledReader {
    pub fn on_this_day(&self, month: u32, day: u32) -> Result<Vec<DayInYear>, DbError> {
        on_this_day(self, month, day)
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
                "INSERT INTO asset_raw_metadata(asset_id, captured_at, raw_width, raw_height) \
                 VALUES (?1, ?2, 6000, 4000)",
                params![asset.to_string(), captured_at],
            )
            .unwrap();
    }

    /// Unix time of noon UTC, which is the same calendar day in every zone
    /// from UTC−11 to UTC+11, so the test does not depend on the machine.
    fn noon(year: i32, month: u32, day: u32) -> i64 {
        // Days since 1970-01-01 (Howard Hinnant's days_from_civil).
        let (year, month, day) = (i64::from(year), i64::from(month), i64::from(day));
        let year = if month <= 2 { year - 1 } else { year };
        let era = year.div_euclid(400);
        let year_of_era = year - era * 400;
        let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
        let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
        (era * 146_097 + day_of_era - 719_468) * 86_400 + 12 * 3_600
    }

    #[test]
    fn noon_is_unix_time() {
        assert_eq!(noon(1970, 1, 1), 43_200);
        assert_eq!(noon(2024, 2, 29), 1_709_208_000);
    }

    #[test]
    fn groups_one_day_by_year_newest_first() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let older = register(&mut db, source, "a.arw", 1, 0);
        let later_same_day = register(&mut db, source, "b.arw", 2, 0);
        let earlier_same_day = register(&mut db, source, "c.arw", 3, 0);
        let other_day = register(&mut db, source, "d.arw", 4, 0);
        let untimed = register(&mut db, source, "e.arw", 5, 0);
        let export = register(&mut db, source, "b-edit.tif", 6, 0);
        capture(&db, older, Some(noon(2019, 11, 28)));
        capture(&db, later_same_day, Some(noon(2024, 11, 28) + 3_600));
        capture(&db, earlier_same_day, Some(noon(2024, 11, 28)));
        capture(&db, other_day, Some(noon(2024, 11, 27)));
        capture(&db, untimed, None);
        capture(&db, export, Some(noon(2024, 11, 28)));
        let years = on_this_day(&db.connection, 11, 28).unwrap();
        assert_eq!(
            years,
            [
                DayInYear {
                    year: 2024,
                    asset_ids: vec![earlier_same_day, later_same_day],
                },
                DayInYear {
                    year: 2019,
                    asset_ids: vec![older],
                },
            ]
        );
        assert!(on_this_day(&db.connection, 2, 29).unwrap().is_empty());
    }

    #[test]
    fn missing_images_are_left_out() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let gone = register(&mut db, source, "a.arw", 1, 0);
        capture(&db, gone, Some(noon(2020, 3, 1)));
        db.connection
            .execute(
                "UPDATE file_locations SET availability = 'missing' WHERE asset_id = ?1",
                params![gone.to_string()],
            )
            .unwrap();
        assert!(on_this_day(&db.connection, 3, 1).unwrap().is_empty());
    }
}
