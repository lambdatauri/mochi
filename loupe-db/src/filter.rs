use loupe_core::preview::PREVIEW_GENERATOR_VERSION;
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

pub(crate) fn where_clause(
    filter: &LibraryFilter,
    exclude: Option<Facet>,
    parameters: &mut Vec<Value>,
) -> String {
    let retained = "EXISTS (SELECT 1 FROM file_locations l WHERE l.asset_id = a.id AND l.availability != 'missing')";
    let mut parts = vec![if filter.include_orphaned {
        format!("({retained} OR a.orphaned_at IS NOT NULL)")
    } else {
        retained.to_owned()
    }];
    if let Some(query) = filter.query.as_ref().filter(|q| !q.trim().is_empty()) {
        parameters.push(crate::search::literal_query(query).into());
        parts.push(format!("EXISTS (SELECT 1 FROM search_documents d JOIN search_fts f ON f.rowid = d.id WHERE d.asset_id = a.id AND search_fts MATCH ?{})",parameters.len()));
    }
    if exclude != Some(Facet::Year) {
        if let Some(terms) = or_values(
            filter.years.iter().map(|v| format!("{v:04}").into()),
            "strftime('%Y', m.captured_at, 'unixepoch')",
            parameters,
        ) {
            parts.push(format!(
                "EXISTS (SELECT 1 FROM asset_raw_metadata m WHERE m.asset_id = a.id AND {terms})"
            ));
        }
    }
    if exclude != Some(Facet::Month) && !filter.months.is_empty() {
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
    for (facet, values, column) in [
        (Facet::Camera, &filter.camera_models, "m.camera_model"),
        (Facet::Lens, &filter.lenses, "m.lens"),
    ] {
        if exclude != Some(facet) {
            if let Some(terms) =
                or_values(values.iter().cloned().map(Value::from), column, parameters)
            {
                parts.push(format!("EXISTS (SELECT 1 FROM asset_raw_metadata m WHERE m.asset_id = a.id AND {terms})"));
            }
        }
    }
    for (facet, terms) in [
        (
            Facet::Iso,
            filter
                .iso
                .iter()
                .map(|v| v.condition("m.iso"))
                .collect::<Vec<_>>(),
        ),
        (
            Facet::Aperture,
            filter.apertures.iter().map(|v| v.condition()).collect(),
        ),
        (
            Facet::Focal,
            filter.focal_lengths.iter().map(|v| v.condition()).collect(),
        ),
    ] {
        if exclude != Some(facet) && !terms.is_empty() {
            parts.push(format!(
                "EXISTS (SELECT 1 FROM asset_raw_metadata m WHERE m.asset_id = a.id AND ({}))",
                terms.join(" OR ")
            ));
        }
    }
    if exclude != Some(Facet::Tag) {
        if let Some(terms) = or_values(
            filter.keyword_ids.iter().cloned().map(Value::from),
            "ak.keyword_id",
            parameters,
        ) {
            parts.push(format!(
                "EXISTS (SELECT 1 FROM asset_keywords ak WHERE ak.asset_id = a.id AND {terms})"
            ));
        }
    }
    if exclude != Some(Facet::Category) {
        if let Some(terms) = or_values(
            filter.categories.iter().cloned().map(Value::from),
            "ac.category",
            parameters,
        ) {
            parts.push(format!(
                "EXISTS (SELECT 1 FROM asset_categories ac WHERE ac.asset_id = a.id AND {terms})"
            ));
        }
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
    let predicate = where_clause(filter, None, &mut values);
    values.push(PREVIEW_GENERATOR_VERSION.to_owned().into());
    let generator = values.len();
    let mut sql = format!(
        "SELECT a.id, a.discovered_at, a.byte_length, (SELECT COUNT(*) FROM file_locations l WHERE l.asset_id = a.id AND l.availability != 'missing'), EXISTS (SELECT 1 FROM file_locations l WHERE l.asset_id = a.id AND l.availability = 'online'), COALESCE((SELECT l.relative_display_path FROM file_locations l WHERE l.asset_id = a.id AND l.availability != 'missing' ORDER BY l.availability = 'online' DESC, l.rowid LIMIT 1), (SELECT l.relative_display_path FROM file_locations l WHERE l.asset_id = a.id ORDER BY l.rowid LIMIT 1), a.orphan_display_path, ''), (SELECT p.status FROM previews p WHERE p.asset_id = a.id AND p.generator_version = ?{generator}), a.orphaned_at IS NOT NULL FROM content_assets a WHERE {predicate}"
    );
    if let Some(cursor) = after {
        values.push(cursor.discovered_at.clone().into());
        let timestamp = values.len();
        values.push(cursor.asset_id.to_string().into());
        let id = values.len();
        sql.push_str(&format!(
            " AND (a.discovered_at, a.id) > (?{timestamp}, ?{id})"
        ));
    }
    values.push((i64::from(limit) + 1).into());
    sql.push_str(&format!(
        " ORDER BY a.discovered_at, a.id LIMIT ?{}",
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
    Ok(AssetPage { assets, next })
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
}
