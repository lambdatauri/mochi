use std::collections::HashSet;

use rusqlite::{Connection, OptionalExtension, params_from_iter, types::Value};

use crate::filter::{ApertureBucket, Facet, FocalBucket, IsoBucket, LibraryFilter, where_clause};
use crate::{DbError, PooledReader};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FacetValue {
    pub id: String,
    pub label: String,
    pub count: u64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct LibraryFacets {
    pub years: Vec<FacetValue>,
    pub months: Vec<FacetValue>,
    pub camera_models: Vec<FacetValue>,
    pub lenses: Vec<FacetValue>,
    pub iso: Vec<FacetValue>,
    pub apertures: Vec<FacetValue>,
    pub focal_lengths: Vec<FacetValue>,
    pub tags: Vec<FacetValue>,
    pub categories: Vec<FacetValue>,
}

/// Counts matching assets per facet value, under the filter with this facet's
/// own selection removed. `label` names the value for display.
fn counts(
    connection: &Connection,
    filter: &LibraryFilter,
    facet: Facet,
    joins: &str,
    expression: &str,
    label: &str,
    max: usize,
) -> Result<Vec<FacetValue>, DbError> {
    let mut values: Vec<Value> = Vec::new();
    let predicate = where_clause(filter, Some(facet), &mut values);
    let sql = format!(
        "SELECT {expression} AS facet_id, MIN({label}), COUNT(DISTINCT a.id) FROM content_assets a {joins} WHERE {predicate} AND ({expression}) IS NOT NULL GROUP BY facet_id ORDER BY 3 DESC, facet_id LIMIT {max}"
    );
    let result = connection
        .prepare(&sql)?
        .query_map(params_from_iter(values.iter()), |r| {
            Ok(FacetValue {
                id: r.get(0)?,
                label: r.get(1)?,
                count: r.get::<_, i64>(2)? as u64,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(result)
}

fn selected(values: &mut Vec<FacetValue>, ids: impl IntoIterator<Item = String>) {
    let existing: HashSet<String> = values.iter().map(|v| v.id.clone()).collect();
    for id in ids {
        if !existing.contains(&id) && !values.iter().any(|v| v.id == id) {
            values.push(FacetValue {
                label: id.clone(),
                id,
                count: 0,
            });
        }
    }
}

/// Counts each static bucket, omitting empty buckets unless selected.
fn bucket_values(
    connection: &Connection,
    filter: &LibraryFilter,
    facet: Facet,
    buckets: &[(&str, &str, &str)],
    selected: &[&str],
) -> Result<Vec<FacetValue>, DbError> {
    let mut values = Vec::new();
    for (id, label, condition) in buckets {
        let mut params = Vec::new();
        let predicate = where_clause(filter, Some(facet), &mut params);
        let sql = format!(
            "SELECT COUNT(*) FROM content_assets a WHERE {predicate} AND EXISTS (SELECT 1 FROM asset_raw_metadata m WHERE m.asset_id = a.id AND {condition})"
        );
        let count: i64 =
            connection.query_row(&sql, params_from_iter(params.iter()), |r| r.get(0))?;
        if count > 0 || selected.contains(id) {
            values.push(FacetValue {
                id: (*id).into(),
                label: (*label).into(),
                count: count as u64,
            });
        }
    }
    Ok(values)
}

pub(crate) fn library_facets(
    connection: &Connection,
    filter: &LibraryFilter,
) -> Result<LibraryFacets, DbError> {
    let metadata = "JOIN asset_raw_metadata m ON m.asset_id = a.id";
    let mut facets = LibraryFacets {
        years: counts(
            connection,
            filter,
            Facet::Year,
            metadata,
            "strftime('%Y', m.captured_at, 'unixepoch')",
            "strftime('%Y', m.captured_at, 'unixepoch')",
            1000,
        )?,
        months: counts(
            connection,
            filter,
            Facet::Month,
            metadata,
            "strftime('%Y-%m', m.captured_at, 'unixepoch')",
            "strftime('%Y-%m', m.captured_at, 'unixepoch')",
            12000,
        )?,
        camera_models: counts(
            connection,
            filter,
            Facet::Camera,
            metadata,
            "m.camera_model",
            "m.camera_model",
            1000,
        )?,
        lenses: counts(
            connection,
            filter,
            Facet::Lens,
            metadata,
            "m.lens",
            "m.lens",
            1000,
        )?,
        iso: bucket_values(
            connection,
            filter,
            Facet::Iso,
            &IsoBucket::ALL.map(|b| (b.id(), b.label(), b.condition("m.iso"))),
            &filter.iso.iter().map(|b| b.id()).collect::<Vec<_>>(),
        )?,
        apertures: bucket_values(
            connection,
            filter,
            Facet::Aperture,
            &ApertureBucket::ALL.map(|b| (b.id(), b.label(), b.condition())),
            &filter.apertures.iter().map(|b| b.id()).collect::<Vec<_>>(),
        )?,
        focal_lengths: bucket_values(
            connection,
            filter,
            Facet::Focal,
            &FocalBucket::ALL.map(|b| (b.id(), b.label(), b.condition())),
            &filter
                .focal_lengths
                .iter()
                .map(|b| b.id())
                .collect::<Vec<_>>(),
        )?,
        tags: counts(
            connection,
            filter,
            Facet::Tag,
            "JOIN asset_keywords ak ON ak.asset_id = a.id JOIN keywords k ON k.id = ak.keyword_id",
            "ak.keyword_id",
            "k.display",
            1000,
        )?,
        categories: counts(
            connection,
            filter,
            Facet::Category,
            "JOIN asset_categories ac ON ac.asset_id = a.id",
            "ac.category",
            "ac.category",
            100,
        )?,
    };
    selected(
        &mut facets.years,
        filter.years.iter().map(|v| format!("{v:04}")),
    );
    selected(
        &mut facets.months,
        filter.months.iter().map(|(y, m)| format!("{y:04}-{m:02}")),
    );
    selected(
        &mut facets.camera_models,
        filter.camera_models.iter().cloned(),
    );
    selected(&mut facets.lenses, filter.lenses.iter().cloned());
    selected(&mut facets.tags, filter.keyword_ids.iter().cloned());
    for tag in &mut facets.tags {
        if tag.label == tag.id {
            if let Some(display) = connection
                .query_row(
                    "SELECT display FROM keywords WHERE id = ?1",
                    [&tag.id],
                    |r| r.get(0),
                )
                .optional()?
            {
                tag.label = display;
            }
        }
    }
    selected(&mut facets.categories, filter.categories.iter().cloned());
    Ok(facets)
}

impl PooledReader {
    pub fn library_facets(&self, filter: &LibraryFilter) -> Result<LibraryFacets, DbError> {
        library_facets(self, filter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Database;
    use crate::test_support::{key, register};
    use uuid::Uuid;

    #[test]
    fn counts_exclude_own_facet_and_keep_selected_zero() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        for (n, model, iso) in [(1, "Canon", 100), (2, "Nikon", 400), (3, "Canon", 400)] {
            let id = register(&mut db, source, &format!("{n}.raw"), n, 0);
            db.connection.execute("INSERT INTO asset_raw_metadata(asset_id,camera_model,iso,raw_width,raw_height) VALUES (?1,?2,?3,1,1)",rusqlite::params![id.to_string(),model,iso]).unwrap();
        }
        let filter = LibraryFilter {
            camera_models: vec!["Canon".into(), "Missing".into()],
            iso: vec![IsoBucket::Medium],
            ..Default::default()
        };
        let facets = library_facets(&db.connection, &filter).unwrap();
        assert_eq!(
            facets
                .camera_models
                .iter()
                .find(|v| v.id == "Canon")
                .unwrap()
                .count,
            1
        );
        assert_eq!(
            facets
                .camera_models
                .iter()
                .find(|v| v.id == "Nikon")
                .unwrap()
                .count,
            1
        );
        assert_eq!(
            facets
                .camera_models
                .iter()
                .find(|v| v.id == "Missing")
                .unwrap()
                .count,
            0
        );
        assert_eq!(
            facets
                .iso
                .iter()
                .find(|v| v.id == IsoBucket::Low.id())
                .unwrap()
                .count,
            1
        );
        assert_eq!(
            facets
                .iso
                .iter()
                .find(|v| v.id == IsoBucket::Medium.id())
                .unwrap()
                .count,
            1
        );
    }

    fn insert_metadata(db: &Database, id: Uuid, model: &str, lens: &str, iso: i64) {
        db.connection
            .execute(
                "INSERT INTO asset_raw_metadata(asset_id,camera_model,lens,iso,raw_width,raw_height) VALUES (?1,?2,?3,?4,1,1)",
                rusqlite::params![id.to_string(), model, lens, iso],
            )
            .unwrap();
    }

    fn tag(db: &Database, asset: Uuid, name: &str) {
        db.connection
            .execute(
                "INSERT OR IGNORE INTO keywords(id, normalized, display) VALUES (?1, ?2, ?3)",
                rusqlite::params![format!("k-{name}"), name.to_lowercase(), name],
            )
            .unwrap();
        db.connection
            .execute(
                "INSERT INTO asset_keywords(asset_id, keyword_id, origin, display) VALUES (?1, ?2, 'loupe_user', ?3)",
                rusqlite::params![asset.to_string(), format!("k-{name}"), name],
            )
            .unwrap();
    }

    fn ids(values: &[FacetValue]) -> Vec<&str> {
        values.iter().map(|v| v.id.as_str()).collect()
    }

    #[test]
    fn other_facets_narrow_to_the_selected_camera() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        for (n, model, lens, keyword) in [
            (1, "A7III", "FE 24-70", "Beach"),
            (2, "A7III", "FE 85", "Portrait"),
            (3, "EOS R5", "RF 50", "Forest"),
        ] {
            let id = register(&mut db, source, &format!("{n}.raw"), n, 0);
            insert_metadata(&db, id, model, lens, 100);
            tag(&db, id, keyword);
        }
        let filter = LibraryFilter {
            camera_models: vec!["A7III".into()],
            ..Default::default()
        };
        let facets = library_facets(&db.connection, &filter).unwrap();
        let mut lenses = ids(&facets.lenses);
        lenses.sort_unstable();
        assert_eq!(lenses, ["FE 24-70", "FE 85"]);
        let mut tags: Vec<_> = facets.tags.iter().map(|v| v.label.as_str()).collect();
        tags.sort_unstable();
        assert_eq!(tags, ["Beach", "Portrait"]);
        // The camera facet itself still offers the other camera.
        assert_eq!(ids(&facets.camera_models).len(), 2);
    }

    #[test]
    fn buckets_are_labelled_and_omitted_when_empty_unless_selected() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let id = register(&mut db, source, "1.raw", 1, 0);
        insert_metadata(&db, id, "A7III", "FE 85", 100);
        let facets = library_facets(&db.connection, &LibraryFilter::default()).unwrap();
        assert_eq!(ids(&facets.iso), [IsoBucket::Low.id()]);
        assert_eq!(facets.iso[0].label, IsoBucket::Low.label());
        assert!(facets.apertures.is_empty());
        let filter = LibraryFilter {
            iso: vec![IsoBucket::High],
            ..Default::default()
        };
        let facets = library_facets(&db.connection, &filter).unwrap();
        let high = facets
            .iso
            .iter()
            .find(|v| v.id == IsoBucket::High.id())
            .unwrap();
        assert_eq!(
            (high.count, high.label.as_str()),
            (0, IsoBucket::High.label())
        );
    }

    #[test]
    fn tags_are_not_capped_at_thirty() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let id = register(&mut db, source, "1.raw", 1, 0);
        for n in 0..40 {
            tag(&db, id, &format!("Tag{n:02}"));
        }
        let facets = library_facets(&db.connection, &LibraryFilter::default()).unwrap();
        assert_eq!(facets.tags.len(), 40);
        assert!(facets.tags.iter().all(|v| v.label.starts_with("Tag")));
    }

    #[test]
    #[ignore = "run with --release; 100k-asset performance target is 200 ms"]
    fn hundred_thousand_assets_complete_within_budget() {
        use std::time::{Duration, Instant};
        let db = Database::open_in_memory_for_tests();
        db.connection.execute_batch("INSERT INTO library_sources(id,path_key,display_path) VALUES ('s',x'01','s'); WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<100000) INSERT INTO content_assets(id,hash_algorithm,content_hash,byte_length) SELECT printf('%08d',n),'blake3',zeroblob(32),n FROM seq; INSERT INTO file_locations(id,asset_id,source_id,relative_path_key,relative_display_path,byte_length,modified_ns) SELECT id,id,'s',CAST(id AS BLOB),id,1,1 FROM content_assets;").unwrap();
        let filter = LibraryFilter::default();
        let start = Instant::now();
        filtered_page_for_perf(&db.connection, &filter);
        let _ = library_facets(&db.connection, &filter).unwrap();
        assert!(start.elapsed() < Duration::from_millis(200));
    }

    fn filtered_page_for_perf(connection: &Connection, filter: &LibraryFilter) {
        crate::filter::filtered_asset_page(connection, filter, None, 50).unwrap();
    }
}
