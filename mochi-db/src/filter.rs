use mochi_core::MediaKind;
use mochi_core::preview::PREVIEW_GENERATOR_VERSION;
use rusqlite::{Connection, params_from_iter, types::Value};
use uuid::Uuid;

use crate::browse::{self, AssetCursor, AssetPage, LibraryAsset, MAX_BROWSE_PAGE};
use crate::{DbError, PooledReader};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IsoBucket {
    Low,
    Medium,
    High,
    VeryHigh,
}
impl IsoBucket {
    pub const fn id(self) -> &'static str {
        match self {
            Self::Low => "iso-0-200",
            Self::Medium => "iso-201-800",
            Self::High => "iso-801-3200",
            Self::VeryHigh => "iso-3201-plus",
        }
    }
    pub(crate) const fn condition(self, column: &str) -> &'static str {
        let _ = column;
        match self {
            Self::Low => "m.iso <= 200",
            Self::Medium => "m.iso > 200 AND m.iso <= 800",
            Self::High => "m.iso > 800 AND m.iso <= 3200",
            Self::VeryHigh => "m.iso > 3200",
        }
    }
    pub(crate) fn matches(self, iso: f64) -> bool {
        match self {
            Self::Low => iso <= 200.0,
            Self::Medium => iso > 200.0 && iso <= 800.0,
            Self::High => iso > 800.0 && iso <= 3200.0,
            Self::VeryHigh => iso > 3200.0,
        }
    }
    /// Human-readable name shown in the filter panel.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Low => "ISO 200 or lower",
            Self::Medium => "ISO 201–800",
            Self::High => "ISO 801–3200",
            Self::VeryHigh => "Above ISO 3200",
        }
    }
    pub const ALL: [Self; 4] = [Self::Low, Self::Medium, Self::High, Self::VeryHigh];
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApertureBucket {
    Fast,
    Wide,
    Standard,
    Narrow,
}
impl ApertureBucket {
    pub(crate) fn matches(self, f: f64) -> bool {
        match self {
            Self::Fast => f <= 2.0,
            Self::Wide => f > 2.0 && f <= 4.0,
            Self::Standard => f > 4.0 && f <= 8.0,
            Self::Narrow => f > 8.0,
        }
    }
    pub const fn id(self) -> &'static str {
        match self {
            Self::Fast => "aperture-0-2",
            Self::Wide => "aperture-2-4",
            Self::Standard => "aperture-4-8",
            Self::Narrow => "aperture-8-plus",
        }
    }
    pub(crate) const fn condition(self) -> &'static str {
        match self {
            Self::Fast => "m.aperture <= 2",
            Self::Wide => "m.aperture > 2 AND m.aperture <= 4",
            Self::Standard => "m.aperture > 4 AND m.aperture <= 8",
            Self::Narrow => "m.aperture > 8",
        }
    }
    /// Human-readable name shown in the filter panel.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Fast => "f/2 or faster",
            Self::Wide => "f/2–f/4",
            Self::Standard => "f/4–f/8",
            Self::Narrow => "Slower than f/8",
        }
    }
    pub const ALL: [Self; 4] = [Self::Fast, Self::Wide, Self::Standard, Self::Narrow];
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FocalBucket {
    UltraWide,
    Normal,
    Telephoto,
    SuperTelephoto,
}
impl FocalBucket {
    pub(crate) fn matches(self, mm: f64) -> bool {
        match self {
            Self::UltraWide => mm <= 24.0,
            Self::Normal => mm > 24.0 && mm <= 70.0,
            Self::Telephoto => mm > 70.0 && mm <= 200.0,
            Self::SuperTelephoto => mm > 200.0,
        }
    }
    pub const fn id(self) -> &'static str {
        match self {
            Self::UltraWide => "focal-0-24",
            Self::Normal => "focal-25-70",
            Self::Telephoto => "focal-71-200",
            Self::SuperTelephoto => "focal-201-plus",
        }
    }
    pub(crate) const fn condition(self) -> &'static str {
        match self {
            Self::UltraWide => "m.focal_length_mm <= 24",
            Self::Normal => "m.focal_length_mm > 24 AND m.focal_length_mm <= 70",
            Self::Telephoto => "m.focal_length_mm > 70 AND m.focal_length_mm <= 200",
            Self::SuperTelephoto => "m.focal_length_mm > 200",
        }
    }
    /// Human-readable name shown in the filter panel.
    pub const fn label(self) -> &'static str {
        match self {
            Self::UltraWide => "24 mm or wider",
            Self::Normal => "25–70 mm",
            Self::Telephoto => "71–200 mm",
            Self::SuperTelephoto => "Longer than 200 mm",
        }
    }
    pub const ALL: [Self; 4] = [
        Self::UltraWide,
        Self::Normal,
        Self::Telephoto,
        Self::SuperTelephoto,
    ];
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct LibraryFilter {
    /// The library section: RAW or processed images, or every image when
    /// `None` (groups). Pages are ordered by capture time, newest first
    /// (ADR 0034, ADR 0041).
    pub kind: Option<MediaKind>,
    pub include_orphaned: bool,
    pub query: Option<String>,
    pub years: Vec<i32>,
    pub months: Vec<(i32, u32)>,
    pub camera_models: Vec<String>,
    pub lenses: Vec<String>,
    pub iso: Vec<IsoBucket>,
    pub apertures: Vec<ApertureBucket>,
    pub focal_lengths: Vec<FocalBucket>,
    pub keyword_ids: Vec<String>,
    pub categories: Vec<String>,
    pub group_id: Option<Uuid>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Facet {
    Year,
    Month,
    Camera,
    Lens,
    Iso,
    Aperture,
    Focal,
    Tag,
    Category,
}

fn or_values(
    values: impl IntoIterator<Item = Value>,
    column: &str,
    parameters: &mut Vec<Value>,
) -> Option<String> {
    let parts: Vec<_> = values
        .into_iter()
        .map(|value| {
            parameters.push(value);
            format!("{column} = ?{}", parameters.len())
        })
        .collect();
    (!parts.is_empty()).then(|| format!("({})", parts.join(" OR ")))
}

pub(crate) fn where_clause(filter: &LibraryFilter, parameters: &mut Vec<Value>) -> String {
    let retained = "EXISTS (SELECT 1 FROM file_locations l WHERE l.asset_id = a.id AND l.availability != 'missing')";
    let mut parts = vec![if filter.include_orphaned {
        format!("({retained} OR a.orphaned_at IS NOT NULL)")
    } else {
        retained.to_owned()
    }];
    if let Some(kind) = filter.kind {
        parameters.push(kind.as_str().to_owned().into());
        parts.push(format!("a.media_kind = ?{}", parameters.len()));
    }
    if let Some(query) = filter.query.as_ref().filter(|q| !q.trim().is_empty()) {
        parameters.push(crate::search::literal_query(query).into());
        // Uncorrelated, so FTS runs the MATCH once instead of once per asset.
        parts.push(format!("a.id IN (SELECT d.asset_id FROM search_fts f JOIN search_documents d ON d.id = f.rowid WHERE search_fts MATCH ?{})", parameters.len()));
    }
    if let Some(terms) = or_values(
        filter.years.iter().map(|v| format!("{v:04}").into()),
        "strftime('%Y', m.captured_at, 'unixepoch')",
        parameters,
    ) {
        parts.push(format!(
            "EXISTS (SELECT 1 FROM asset_raw_metadata m WHERE m.asset_id = a.id AND {terms})"
        ));
    }
    if !filter.months.is_empty() {
        let mut terms = Vec::new();
        for (year, month) in &filter.months {
            parameters.push(format!("{year:04}-{month:02}").into());
            terms.push(format!(
                "strftime('%Y-%m', m.captured_at, 'unixepoch') = ?{}",
                parameters.len()
            ));
        }
        parts.push(format!(
            "EXISTS (SELECT 1 FROM asset_raw_metadata m WHERE m.asset_id = a.id AND ({}))",
            terms.join(" OR ")
        ));
    }
    for (values, column) in [
        (&filter.camera_models, "m.camera_model"),
        (&filter.lenses, "m.lens"),
    ] {
        if let Some(terms) = or_values(values.iter().cloned().map(Value::from), column, parameters)
        {
            parts.push(format!(
                "EXISTS (SELECT 1 FROM asset_raw_metadata m WHERE m.asset_id = a.id AND {terms})"
            ));
        }
    }
    for terms in [
        filter
            .iso
            .iter()
            .map(|v| v.condition("m.iso"))
            .collect::<Vec<_>>(),
        filter.apertures.iter().map(|v| v.condition()).collect(),
        filter.focal_lengths.iter().map(|v| v.condition()).collect(),
    ] {
        if !terms.is_empty() {
            parts.push(format!(
                "EXISTS (SELECT 1 FROM asset_raw_metadata m WHERE m.asset_id = a.id AND ({}))",
                terms.join(" OR ")
            ));
        }
    }
    if let Some(terms) = or_values(
        filter.keyword_ids.iter().cloned().map(Value::from),
        "ak.keyword_id",
        parameters,
    ) {
        parts.push(format!(
            "EXISTS (SELECT 1 FROM asset_keywords ak WHERE ak.asset_id = a.id AND {terms})"
        ));
    }
    if let Some(terms) = or_values(
        filter.categories.iter().cloned().map(Value::from),
        "ac.category",
        parameters,
    ) {
        parts.push(format!(
            "EXISTS (SELECT 1 FROM asset_categories ac WHERE ac.asset_id = a.id AND {terms})"
        ));
    }
    if let Some(id) = filter.group_id {
        parameters.push(id.to_string().into());
        parts.push(format!("EXISTS (SELECT 1 FROM asset_group_members gm WHERE gm.asset_id = a.id AND gm.group_id = ?{})",parameters.len()));
    }
    parts.join(" AND ")
}

pub(crate) fn filtered_asset_page(
    connection: &Connection,
    filter: &LibraryFilter,
    after: Option<&AssetCursor>,
    limit: u32,
) -> Result<AssetPage, DbError> {
    let limit = limit.clamp(1, MAX_BROWSE_PAGE);
    let mut values = Vec::new();
    let predicate = where_clause(filter, &mut values);
    let total = match after {
        None => Some(
            connection
                .prepare(&format!(
                    "SELECT COUNT(*) FROM content_assets a WHERE {predicate}"
                ))?
                .query_row(params_from_iter(values.iter()), |r| r.get(0))?,
        ),
        Some(_) => None,
    };
    values.push(PREVIEW_GENERATOR_VERSION.to_owned().into());
    let generator = values.len();
    let mut sql = format!(
        "SELECT a.id, a.discovered_at, a.byte_length, (SELECT COUNT(*) FROM file_locations l WHERE l.asset_id = a.id AND l.availability != 'missing'), EXISTS (SELECT 1 FROM file_locations l WHERE l.asset_id = a.id AND l.availability = 'online'), COALESCE((SELECT l.relative_display_path FROM file_locations l WHERE l.asset_id = a.id AND l.availability != 'missing' ORDER BY l.availability = 'online' DESC, l.rowid LIMIT 1), (SELECT l.relative_display_path FROM file_locations l WHERE l.asset_id = a.id ORDER BY l.rowid LIMIT 1), a.orphan_display_path, ''), (SELECT p.status FROM previews p WHERE p.asset_id = a.id AND p.generator_version = ?{generator}), a.orphaned_at IS NOT NULL, a.taken_at FROM content_assets a WHERE {predicate}"
    );
    // Every section is ordered by capture time, newest first (ADR 0041).
    if let Some(cursor) = after {
        values.push(cursor.taken_at.into());
        let position = values.len();
        values.push(cursor.asset_id.to_string().into());
        let id = values.len();
        sql.push_str(&format!(" AND (a.taken_at, a.id) < (?{position}, ?{id})"));
    }
    values.push((i64::from(limit) + 1).into());
    sql.push_str(&format!(
        " ORDER BY a.taken_at DESC, a.id DESC LIMIT ?{}",
        values.len()
    ));
    let rows: Vec<browse::BrowseRow> = connection
        .prepare(&sql)?
        .query_map(params_from_iter(values.iter()), |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
                r.get(8)?,
            ))
        })?
        .collect::<Result<_, _>>()?;
    let more = rows.len() > limit as usize;
    let assets = rows
        .into_iter()
        .take(limit as usize)
        .map(browse::library_asset)
        .collect::<Result<Vec<LibraryAsset>, _>>()?;
    let next = if more {
        assets.last().map(LibraryAsset::cursor)
    } else {
        None
    };
    Ok(AssetPage {
        assets,
        next,
        total,
    })
}

impl PooledReader {
    pub fn filtered_assets(
        &self,
        filter: &LibraryFilter,
        after: Option<&AssetCursor>,
        limit: u32,
    ) -> Result<AssetPage, DbError> {
        filtered_asset_page(self, filter, after, limit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{key, register};
    use crate::{Database, SearchDocument};

    #[test]
    fn filtered_keyset_pages_with_and_without_query() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        for n in 1..=5 {
            let id = register(&mut db, source, &format!("{n}.raw"), n, 0);
            db.connection.execute("INSERT INTO asset_raw_metadata(asset_id,camera_model,captured_at,raw_width,raw_height) VALUES (?1,'Canon',1767225600,1,1)",[id.to_string()]).unwrap();
            db.upsert_search_document(
                id,
                &SearchDocument {
                    description: "forest",
                    tags: "",
                    categories: "",
                    filename: "",
                    folder: "",
                },
            )
            .unwrap();
        }
        for query in [None, Some("forest".to_owned())] {
            let filter = LibraryFilter {
                query,
                years: vec![2026],
                camera_models: vec!["Canon".into()],
                ..Default::default()
            };
            let mut after = None;
            let mut ids = Vec::new();
            loop {
                let page = filtered_asset_page(&db.connection, &filter, after.as_ref(), 2).unwrap();
                assert_eq!(page.total, after.is_none().then_some(5));
                ids.extend(page.assets.iter().map(|v| v.asset_id));
                after = page.next;
                if after.is_none() {
                    break;
                }
            }
            assert_eq!(ids.len(), 5);
            assert_eq!(
                ids.iter().collect::<std::collections::HashSet<_>>().len(),
                5
            );
        }
    }

    #[test]
    fn library_section_pages_by_capture_time_not_discovery_or_name() {
        use crate::test_support::{fingerprint, register_with, time};
        use mochi_core::ContentHash;

        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let mut add = |path: &str, digest: u8, modified: u64| {
            register_with(
                &mut db,
                source,
                path,
                ContentHash::blake3([digest; 32], 12),
                &fingerprint(None, 12, time(modified)),
                0,
            )
        };
        // Discovered (and named) in the opposite order to capture time.
        let oldest = add("a.nef", 1, 100);
        let newest = add("b.nef", 2, 300);
        let middle = add("c.cr2", 3, 200);
        let filter = LibraryFilter {
            kind: Some(MediaKind::Raw),
            ..Default::default()
        };
        for limit in [1, 2, 10] {
            let mut after = None;
            let mut ids = Vec::new();
            loop {
                let page =
                    filtered_asset_page(&db.connection, &filter, after.as_ref(), limit).unwrap();
                ids.extend(page.assets.iter().map(|asset| asset.asset_id));
                after = page.next;
                if after.is_none() {
                    break;
                }
            }
            assert_eq!(ids, vec![newest, middle, oldest], "limit {limit}");
        }
    }

    #[test]
    fn processed_section_pages_by_capture_time_newest_first() {
        use crate::test_support::{fingerprint, register_with, time};
        use mochi_core::ContentHash;
        use mochi_core::preview::{EncodedImage, PreviewOrigin, RawMetadata};

        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let mut add = |path: &str, digest: u8, modified: u64| {
            register_with(
                &mut db,
                source,
                path,
                ContentHash::blake3([digest; 32], 12),
                &fingerprint(None, 12, time(modified)),
                0,
            )
        };
        let raw = add("a.nef", 1, 500);
        let old = add("old.tif", 2, 100);
        let middle = add("exports/middle.TIFF", 3, 200);
        let tie_a = add("tie-a.tif", 4, 300);
        let tie_b = add("tie-b.tif", 5, 300);
        // A capture time read later replaces the modification time.
        let captured = add("captured.tif", 6, 50);
        let stored = |name: &str| crate::StoredPreviewImage {
            path: mochi_core::CacheRelativePath::parse(name).unwrap(),
            image: EncodedImage {
                width: 10,
                height: 10,
                byte_length: 1,
                sha256: "00".repeat(32),
            },
        };
        db.record_preview(
            captured,
            PreviewOrigin::Decoded,
            &stored("previews/p.webp"),
            &stored("previews/t.webp"),
            &RawMetadata {
                captured_at: Some(1_000),
                ..RawMetadata::default()
            },
        )
        .unwrap();

        let mut ties = [tie_a, tie_b];
        ties.sort_by_key(|id| std::cmp::Reverse(id.to_string()));
        let expected = [vec![captured], ties.to_vec(), vec![middle, old]].concat();
        let filter = LibraryFilter {
            kind: Some(MediaKind::Processed),
            ..Default::default()
        };
        for limit in [1, 2, 3, 10] {
            let mut after = None;
            let mut ids = Vec::new();
            loop {
                let page =
                    filtered_asset_page(&db.connection, &filter, after.as_ref(), limit).unwrap();
                if after.is_none() {
                    assert_eq!(page.total, Some(5));
                }
                ids.extend(page.assets.iter().map(|asset| asset.asset_id));
                after = page.next;
                if after.is_none() {
                    break;
                }
            }
            assert_eq!(ids, expected, "limit {limit}");
        }

        let raw_only = LibraryFilter {
            kind: Some(MediaKind::Raw),
            ..Default::default()
        };
        let page = filtered_asset_page(&db.connection, &raw_only, None, 10).unwrap();
        assert_eq!(
            page.assets.iter().map(|a| a.asset_id).collect::<Vec<_>>(),
            vec![raw]
        );
        let everything =
            filtered_asset_page(&db.connection, &LibraryFilter::default(), None, 10).unwrap();
        assert_eq!(everything.total, Some(6));
        let counts = db.counts().unwrap();
        assert_eq!((counts.unique_images, counts.processed_images), (6, 5));
    }
}
