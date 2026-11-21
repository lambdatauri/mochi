use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use mochi_core::MediaKind;
use rusqlite::Connection;

use crate::facets::selected;
use crate::filter::{ApertureBucket, Facet, FocalBucket, IsoBucket};
use crate::{DbError, FacetValue, LibraryFacets, LibraryFilter, ReadPool, WriteGeneration};

const FACETS: [Facet; 9] = [
    Facet::Year,
    Facet::Month,
    Facet::Camera,
    Facet::Lens,
    Facet::Iso,
    Facet::Aperture,
    Facet::Focal,
    Facet::Tag,
    Facet::Category,
];

pub struct FacetSnapshot {
    generation: u64,
    rowids: Vec<i64>,
    retained: Vec<bool>,
    orphaned: Vec<bool>,
    kind: Vec<MediaKind>,
    year: Vec<Option<u16>>,
    month: Vec<Option<u8>>,
    camera: Vec<Option<u32>>,
    lens: Vec<Option<u32>>,
    iso: Vec<Option<f64>>,
    aperture: Vec<Option<f64>>,
    focal: Vec<Option<f64>>,
    tag_offsets: Vec<u32>,
    tag_values: Vec<u32>,
    category_offsets: Vec<u32>,
    category_values: Vec<u32>,
    cameras: Vec<String>,
    lenses: Vec<String>,
    keywords: Vec<(String, String)>,
    categories: Vec<String>,
}

/// Non-facet conditions (text query, group) resolved to a per-row mask.
pub(crate) struct Resolved {
    required: Option<Vec<bool>>,
}

impl Resolved {
    fn needed(filter: &LibraryFilter) -> bool {
        filter.group_id.is_some() || filter.query.as_ref().is_some_and(|q| !q.trim().is_empty())
    }
}

fn intern(
    map: &mut HashMap<String, u32>,
    values: &mut Vec<String>,
    value: Option<String>,
) -> Option<u32> {
    value.map(|value| {
        *map.entry(value.clone()).or_insert_with(|| {
            let id = values.len() as u32;
            values.push(value);
            id
        })
    })
}

impl FacetSnapshot {
    pub(crate) fn build(connection: &Connection, generation: u64) -> Result<Self, DbError> {
        connection.execute_batch("BEGIN DEFERRED")?;
        let result = (|| {
            let mut snapshot = Self {
                generation,
                rowids: Vec::new(),
                retained: Vec::new(),
                orphaned: Vec::new(),
                kind: Vec::new(),
                year: Vec::new(),
                month: Vec::new(),
                camera: Vec::new(),
                lens: Vec::new(),
                iso: Vec::new(),
                aperture: Vec::new(),
                focal: Vec::new(),
                tag_offsets: Vec::new(),
                tag_values: Vec::new(),
                category_offsets: Vec::new(),
                category_values: Vec::new(),
                cameras: Vec::new(),
                lenses: Vec::new(),
                keywords: Vec::new(),
                categories: Vec::new(),
            };
            let mut camera_ids = HashMap::new();
            let mut lens_ids = HashMap::new();
            {
                let mut statement = connection.prepare("SELECT a.rowid, a.orphaned_at IS NOT NULL, EXISTS (SELECT 1 FROM file_locations l WHERE l.asset_id = a.id AND l.availability != 'missing'), CAST(strftime('%Y', m.captured_at, 'unixepoch') AS INTEGER), CAST(strftime('%m', m.captured_at, 'unixepoch') AS INTEGER), m.camera_model, m.lens, m.iso, m.aperture, m.focal_length_mm, a.media_kind FROM content_assets a LEFT JOIN asset_raw_metadata m ON m.asset_id = a.id ORDER BY a.rowid")?;
                let mut rows = statement.query([])?;
                while let Some(row) = rows.next()? {
                    snapshot.rowids.push(row.get(0)?);
                    snapshot.orphaned.push(row.get(1)?);
                    snapshot.retained.push(row.get(2)?);
                    snapshot.year.push(
                        row.get::<_, Option<i64>>(3)?
                            .and_then(|v| u16::try_from(v).ok()),
                    );
                    snapshot.month.push(
                        row.get::<_, Option<i64>>(4)?
                            .and_then(|v| u8::try_from(v).ok()),
                    );
                    snapshot.camera.push(intern(
                        &mut camera_ids,
                        &mut snapshot.cameras,
                        row.get(5)?,
                    ));
                    snapshot
                        .lens
                        .push(intern(&mut lens_ids, &mut snapshot.lenses, row.get(6)?));
                    snapshot.iso.push(row.get(7)?);
                    snapshot.aperture.push(row.get(8)?);
                    snapshot.focal.push(row.get(9)?);
                    let kind: String = row.get(10)?;
                    snapshot.kind.push(
                        MediaKind::parse(&kind)
                            .ok_or(DbError::InvalidStoredValue("content_assets.media_kind"))?,
                    );
                }
            }
            let mut keyword_ids = HashMap::new();
            {
                let mut statement =
                    connection.prepare("SELECT id, display FROM keywords ORDER BY id")?;
                let mut rows = statement.query([])?;
                while let Some(row) = rows.next()? {
                    let id: String = row.get(0)?;
                    keyword_ids.insert(id.clone(), snapshot.keywords.len() as u32);
                    snapshot.keywords.push((id, row.get(1)?));
                }
            }
            snapshot.tag_offsets.push(0);
            let mut current = 0;
            let mut statement = connection.prepare("SELECT a.rowid, ak.keyword_id FROM asset_keywords ak JOIN content_assets a ON a.id = ak.asset_id ORDER BY a.rowid, ak.keyword_id")?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                let rowid: i64 = row.get(0)?;
                let keyword: String = row.get(1)?;
                let pos = snapshot
                    .rowids
                    .binary_search(&rowid)
                    .expect("joined asset exists");
                while current < pos {
                    snapshot.tag_offsets.push(snapshot.tag_values.len() as u32);
                    current += 1;
                }
                let start = snapshot.tag_offsets[pos] as usize;
                if let Some(&id) = keyword_ids.get(&keyword) {
                    if !snapshot.tag_values[start..].contains(&id) {
                        snapshot.tag_values.push(id);
                    }
                }
            }
            while snapshot.tag_offsets.len() <= snapshot.rowids.len() {
                snapshot.tag_offsets.push(snapshot.tag_values.len() as u32);
            }
            snapshot.category_offsets.push(0);
            let mut category_ids = HashMap::new();
            let mut current = 0;
            let mut statement = connection.prepare("SELECT a.rowid, ac.category FROM asset_categories ac JOIN content_assets a ON a.id = ac.asset_id ORDER BY a.rowid, ac.category")?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                let rowid: i64 = row.get(0)?;
                let category: String = row.get(1)?;
                let pos = snapshot
                    .rowids
                    .binary_search(&rowid)
                    .expect("joined asset exists");
                while current < pos {
                    snapshot
                        .category_offsets
                        .push(snapshot.category_values.len() as u32);
                    current += 1;
                }
                let start = snapshot.category_offsets[pos] as usize;
                if let Some(id) =
                    intern(&mut category_ids, &mut snapshot.categories, Some(category))
                {
                    if !snapshot.category_values[start..].contains(&id) {
                        snapshot.category_values.push(id);
                    }
                }
            }
            while snapshot.category_offsets.len() <= snapshot.rowids.len() {
                snapshot
                    .category_offsets
                    .push(snapshot.category_values.len() as u32);
            }
            Ok(snapshot)
        })();
        if result.is_ok() {
            connection.execute_batch("COMMIT")?;
        } else {
            connection.execute_batch("ROLLBACK")?;
        }
        result
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn resolve(
        &self,
        connection: &Connection,
        filter: &LibraryFilter,
    ) -> Result<Resolved, DbError> {
        if !Resolved::needed(filter) {
            return Ok(Resolved { required: None });
        }
        let query = filter.query.as_ref().filter(|q| !q.trim().is_empty());
        let mut mask = vec![true; self.rowids.len()];
        if let Some(query) = query {
            let mut found = vec![false; mask.len()];
            let mut statement = connection.prepare("SELECT a.rowid FROM search_documents d JOIN search_fts f ON f.rowid = d.id JOIN content_assets a ON a.id = d.asset_id WHERE search_fts MATCH ?1")?;
            let mut rows = statement.query([crate::search::literal_query(query)])?;
            while let Some(row) = rows.next()? {
                if let Ok(pos) = self.rowids.binary_search(&row.get::<_, i64>(0)?) {
                    found[pos] = true;
                }
            }
            for (value, found) in mask.iter_mut().zip(found) {
                *value &= found;
            }
        }
        if let Some(group) = filter.group_id {
            let mut found = vec![false; mask.len()];
            let mut statement = connection.prepare("SELECT a.rowid FROM asset_group_members gm JOIN content_assets a ON a.id = gm.asset_id WHERE gm.group_id = ?1")?;
            let mut rows = statement.query([group.to_string()])?;
            while let Some(row) = rows.next()? {
                if let Ok(pos) = self.rowids.binary_search(&row.get::<_, i64>(0)?) {
                    found[pos] = true;
                }
            }
            for (value, found) in mask.iter_mut().zip(found) {
                *value &= found;
            }
        }
        Ok(Resolved {
            required: Some(mask),
        })
    }

    fn values(&self, row: usize, facet: Facet) -> &[u32] {
        let (offsets, values) = match facet {
            Facet::Tag => (&self.tag_offsets, &self.tag_values),
            _ => (&self.category_offsets, &self.category_values),
        };
        &values[offsets[row] as usize..offsets[row + 1] as usize]
    }

    fn matches(&self, row: usize, facet: Facet, filter: &LibraryFilter, pre: &Prepared) -> bool {
        match facet {
            Facet::Year => {
                filter.years.is_empty() || self.year[row].is_some_and(|v| pre.years.contains(&v))
            }
            Facet::Month => {
                filter.months.is_empty()
                    || self.year[row]
                        .zip(self.month[row])
                        .is_some_and(|v| pre.months.contains(&v))
            }
            Facet::Camera => {
                filter.camera_models.is_empty()
                    || self.camera[row].is_some_and(|v| pre.cameras.contains(&v))
            }
            Facet::Lens => {
                filter.lenses.is_empty() || self.lens[row].is_some_and(|v| pre.lenses.contains(&v))
            }
            Facet::Iso => {
                filter.iso.is_empty()
                    || self.iso[row].is_some_and(|v| filter.iso.iter().any(|b| b.matches(v)))
            }
            Facet::Aperture => {
                filter.apertures.is_empty()
                    || self.aperture[row]
                        .is_some_and(|v| filter.apertures.iter().any(|b| b.matches(v)))
            }
            Facet::Focal => {
                filter.focal_lengths.is_empty()
                    || self.focal[row]
                        .is_some_and(|v| filter.focal_lengths.iter().any(|b| b.matches(v)))
            }
            Facet::Tag => {
                filter.keyword_ids.is_empty()
                    || self.values(row, facet).iter().any(|v| pre.tags.contains(v))
            }
            Facet::Category => {
                filter.categories.is_empty()
                    || self
                        .values(row, facet)
                        .iter()
                        .any(|v| pre.categories.contains(v))
            }
        }
    }

    fn matches_all(&self, row: usize, filter: &LibraryFilter, pre: &Prepared) -> bool {
        FACETS
            .into_iter()
            .all(|facet| self.matches(row, facet, filter, pre))
    }

    fn eligible(&self, row: usize, filter: &LibraryFilter, resolved: &Resolved) -> bool {
        (self.retained[row] || (filter.include_orphaned && self.orphaned[row]))
            && filter.kind.is_none_or(|kind| self.kind[row] == kind)
            && resolved.required.as_ref().is_none_or(|v| v[row])
    }

    /// Counts each facet value among the images matching every active
    /// filter, so a facet narrows under its own selection too.
    pub(crate) fn count(&self, filter: &LibraryFilter, resolved: &Resolved) -> LibraryFacets {
        let pre = Prepared::new(self, filter);
        let mut tallies = Tallies::new(self);
        for row in 0..self.rowids.len() {
            if self.eligible(row, filter, resolved) && self.matches_all(row, filter, &pre) {
                for facet in FACETS {
                    tallies.add(self, row, facet);
                }
            }
        }
        tallies.finish(self, filter)
    }

    #[cfg(test)]
    pub(crate) fn matching_rowids(&self, filter: &LibraryFilter, resolved: &Resolved) -> Vec<i64> {
        let pre = Prepared::new(self, filter);
        (0..self.rowids.len())
            .filter(|&row| {
                self.eligible(row, filter, resolved) && self.matches_all(row, filter, &pre)
            })
            .map(|row| self.rowids[row])
            .collect()
    }
}

struct Prepared {
    years: HashSet<u16>,
    months: HashSet<(u16, u8)>,
    cameras: HashSet<u32>,
    lenses: HashSet<u32>,
    tags: HashSet<u32>,
    categories: HashSet<u32>,
}

impl Prepared {
    fn new(snapshot: &FacetSnapshot, filter: &LibraryFilter) -> Self {
        fn ids<'a>(values: impl Iterator<Item = &'a str>, selected: &[String]) -> HashSet<u32> {
            if selected.is_empty() {
                return HashSet::new();
            }
            let lookup: HashMap<_, _> = values.enumerate().map(|(i, v)| (v, i as u32)).collect();
            selected
                .iter()
                .filter_map(|v| lookup.get(v.as_str()).copied())
                .collect()
        }
        Self {
            years: filter
                .years
                .iter()
                .filter_map(|v| u16::try_from(*v).ok())
                .collect(),
            months: filter
                .months
                .iter()
                .filter_map(|(y, m)| Some((u16::try_from(*y).ok()?, u8::try_from(*m).ok()?)))
                .collect(),
            cameras: ids(
                snapshot.cameras.iter().map(String::as_str),
                &filter.camera_models,
            ),
            lenses: ids(snapshot.lenses.iter().map(String::as_str), &filter.lenses),
            tags: ids(
                snapshot.keywords.iter().map(|(id, _)| id.as_str()),
                &filter.keyword_ids,
            ),
            categories: ids(
                snapshot.categories.iter().map(String::as_str),
                &filter.categories,
            ),
        }
    }
}

struct Tallies {
    years: HashMap<u16, u64>,
    months: HashMap<(u16, u8), u64>,
    cameras: Vec<u64>,
    lenses: Vec<u64>,
    iso: [u64; 4],
    apertures: [u64; 4],
    focal: [u64; 4],
    tags: Vec<u64>,
    categories: Vec<u64>,
}

impl Tallies {
    fn new(s: &FacetSnapshot) -> Self {
        Self {
            years: HashMap::new(),
            months: HashMap::new(),
            cameras: vec![0; s.cameras.len()],
            lenses: vec![0; s.lenses.len()],
            iso: [0; 4],
            apertures: [0; 4],
            focal: [0; 4],
            tags: vec![0; s.keywords.len()],
            categories: vec![0; s.categories.len()],
        }
    }
    fn add(&mut self, s: &FacetSnapshot, row: usize, facet: Facet) {
        match facet {
            Facet::Year => {
                if let Some(v) = s.year[row] {
                    *self.years.entry(v).or_default() += 1;
                }
            }
            Facet::Month => {
                if let Some(v) = s.year[row].zip(s.month[row]) {
                    *self.months.entry(v).or_default() += 1;
                }
            }
            Facet::Camera => {
                if let Some(v) = s.camera[row] {
                    self.cameras[v as usize] += 1;
                }
            }
            Facet::Lens => {
                if let Some(v) = s.lens[row] {
                    self.lenses[v as usize] += 1;
                }
            }
            Facet::Iso => {
                if let Some(v) = s.iso[row] {
                    for (i, b) in IsoBucket::ALL.iter().enumerate() {
                        if b.matches(v) {
                            self.iso[i] += 1;
                        }
                    }
                }
            }
            Facet::Aperture => {
                if let Some(v) = s.aperture[row] {
                    for (i, b) in ApertureBucket::ALL.iter().enumerate() {
                        if b.matches(v) {
                            self.apertures[i] += 1;
                        }
                    }
                }
            }
            Facet::Focal => {
                if let Some(v) = s.focal[row] {
                    for (i, b) in FocalBucket::ALL.iter().enumerate() {
                        if b.matches(v) {
                            self.focal[i] += 1;
                        }
                    }
                }
            }
            // Spans hold distinct values (deduplicated at build).
            Facet::Tag => {
                for &v in s.values(row, facet) {
                    self.tags[v as usize] += 1;
                }
            }
            Facet::Category => {
                for &v in s.values(row, facet) {
                    self.categories[v as usize] += 1;
                }
            }
        }
    }
    fn finish(self, s: &FacetSnapshot, filter: &LibraryFilter) -> LibraryFacets {
        fn values(
            iter: impl Iterator<Item = (String, String, u64)>,
            limit: usize,
        ) -> Vec<FacetValue> {
            let mut values: Vec<_> = iter
                .filter(|v| v.2 > 0)
                .map(|(id, label, count)| FacetValue { id, label, count })
                .collect();
            values.sort_unstable_by(|a, b| b.count.cmp(&a.count).then_with(|| a.id.cmp(&b.id)));
            values.truncate(limit);
            values
        }
        fn buckets<B>(
            all: [B; 4],
            counts: [u64; 4],
            chosen: &[B],
            id: impl Fn(B) -> &'static str,
            label: impl Fn(B) -> &'static str,
        ) -> Vec<FacetValue>
        where
            B: Copy + PartialEq,
        {
            all.into_iter()
                .zip(counts)
                .filter(|(b, n)| *n > 0 || chosen.contains(b))
                .map(|(b, count)| FacetValue {
                    id: id(b).into(),
                    label: label(b).into(),
                    count,
                })
                .collect()
        }
        let mut out = LibraryFacets {
            years: values(
                self.years
                    .into_iter()
                    .map(|(v, n)| (format!("{v:04}"), format!("{v:04}"), n)),
                1000,
            ),
            months: values(
                self.months
                    .into_iter()
                    .map(|((y, m), n)| (format!("{y:04}-{m:02}"), format!("{y:04}-{m:02}"), n)),
                12000,
            ),
            camera_models: values(
                s.cameras
                    .iter()
                    .cloned()
                    .zip(self.cameras)
                    .map(|(v, n)| (v.clone(), v, n)),
                1000,
            ),
            lenses: values(
                s.lenses
                    .iter()
                    .cloned()
                    .zip(self.lenses)
                    .map(|(v, n)| (v.clone(), v, n)),
                1000,
            ),
            iso: buckets(
                IsoBucket::ALL,
                self.iso,
                &filter.iso,
                IsoBucket::id,
                IsoBucket::label,
            ),
            apertures: buckets(
                ApertureBucket::ALL,
                self.apertures,
                &filter.apertures,
                ApertureBucket::id,
                ApertureBucket::label,
            ),
            focal_lengths: buckets(
                FocalBucket::ALL,
                self.focal,
                &filter.focal_lengths,
                FocalBucket::id,
                FocalBucket::label,
            ),
            tags: values(
                s.keywords
                    .iter()
                    .cloned()
                    .zip(self.tags)
                    .map(|((id, label), n)| (id, label, n)),
                1000,
            ),
            categories: values(
                s.categories
                    .iter()
                    .cloned()
                    .zip(self.categories)
                    .map(|(v, n)| (v.clone(), v, n)),
                100,
            ),
        };
        selected(
            &mut out.years,
            filter.years.iter().map(|v| format!("{v:04}")),
        );
        selected(
            &mut out.months,
            filter.months.iter().map(|(y, m)| format!("{y:04}-{m:02}")),
        );
        selected(&mut out.camera_models, filter.camera_models.iter().cloned());
        selected(&mut out.lenses, filter.lenses.iter().cloned());
        selected(&mut out.tags, filter.keyword_ids.iter().cloned());
        // Selected tags absent from the counts still show their display name.
        for tag in out.tags.iter_mut().filter(|tag| tag.count == 0) {
            if let Ok(pos) = s
                .keywords
                .binary_search_by(|(id, _)| id.as_str().cmp(&tag.id))
            {
                tag.label = s.keywords[pos].1.clone();
            }
        }
        selected(&mut out.categories, filter.categories.iter().cloned());
        out
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FacetCounts {
    pub facets: LibraryFacets,
    pub stale: bool,
}

#[derive(Clone)]
pub struct FacetIndex {
    inner: Arc<Inner>,
}
struct Inner {
    reads: ReadPool,
    generation: WriteGeneration,
    min_interval: Duration,
    on_ready: Box<dyn Fn() + Send + Sync>,
    state: Mutex<State>,
}
struct State {
    snapshot: Option<Arc<FacetSnapshot>>,
    rebuilding: bool,
    last_started: Option<Instant>,
}

impl FacetIndex {
    /// `on_ready` runs on the rebuild thread after each successful swap.
    pub fn new(
        reads: ReadPool,
        generation: WriteGeneration,
        min_interval: Duration,
        on_ready: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                reads,
                generation,
                min_interval,
                on_ready: Box::new(on_ready),
                state: Mutex::new(State {
                    snapshot: None,
                    rebuilding: false,
                    last_started: None,
                }),
            }),
        }
    }

    /// Blocking; call from a blocking pool.
    pub fn facets(&self, filter: &LibraryFilter) -> Result<FacetCounts, DbError> {
        let snapshot = { self.inner.state().snapshot.clone() };
        let snapshot = match snapshot {
            Some(snapshot) => snapshot,
            None => {
                let generation = self.inner.generation.current();
                let reader = self.inner.reads.get()?;
                let built = Arc::new(FacetSnapshot::build(&reader, generation)?);
                self.inner
                    .state()
                    .snapshot
                    .get_or_insert_with(|| built.clone())
                    .clone()
            }
        };
        let stale = snapshot.generation() != self.inner.generation.current();
        if stale {
            let mut state = self.inner.state();
            if !state.rebuilding {
                state.rebuilding = true;
                let inner = self.inner.clone();
                if let Err(error) = std::thread::Builder::new()
                    .name("mochi-facet-index".into())
                    .spawn(move || inner.rebuild())
                {
                    state.rebuilding = false;
                    tracing::warn!(%error, "facet index rebuild thread failed");
                }
            }
        }
        let resolved = if Resolved::needed(filter) {
            let reader = self.inner.reads.get()?;
            snapshot.resolve(&reader, filter)?
        } else {
            Resolved { required: None }
        };
        Ok(FacetCounts {
            facets: snapshot.count(filter, &resolved),
            stale,
        })
    }
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Builds one snapshot, no sooner than `min_interval` after the last one
    /// started. A snapshot that is stale again is rebuilt on the next request.
    fn rebuild(&self) {
        let wait = self
            .state()
            .last_started
            .and_then(|started| self.min_interval.checked_sub(started.elapsed()));
        if let Some(wait) = wait {
            std::thread::sleep(wait);
        }
        self.state().last_started = Some(Instant::now());
        // Read before building, so a write during the build leaves it stale.
        let generation = self.generation.current();
        let result = self
            .reads
            .get()
            .and_then(|reader| FacetSnapshot::build(&reader, generation));
        let built = result.is_ok();
        match result {
            Ok(snapshot) => self.state().snapshot = Some(Arc::new(snapshot)),
            Err(error) => tracing::warn!(%error, "facet index rebuild failed"),
        }
        self.state().rebuilding = false;
        if built {
            (self.on_ready)();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Barrier};
    use std::thread;
    use std::time::{Duration, Instant};

    use super::{FacetSnapshot, MediaKind};
    use crate::test_support::{key, register};
    use crate::{
        ApertureBucket, Database, FocalBucket, IsoBucket, LibraryFacets, LibraryFilter,
        SearchDocument,
    };
    use uuid::Uuid;

    fn facets(db: &Database, filter: &LibraryFilter) -> LibraryFacets {
        let snapshot = FacetSnapshot::build(&db.connection, 0).unwrap();
        let resolved = snapshot.resolve(&db.connection, filter).unwrap();
        snapshot.count(filter, &resolved)
    }

    #[test]
    fn empty_library_has_empty_facets() {
        let db = Database::open_in_memory_for_tests();
        assert_eq!(
            facets(&db, &LibraryFilter::default()),
            LibraryFacets::default()
        );
    }

    fn insert_metadata(db: &Database, id: Uuid, model: &str, lens: &str, iso: i64) {
        db.connection.execute("INSERT INTO asset_raw_metadata(asset_id,camera_model,lens,iso,raw_width,raw_height) VALUES (?1,?2,?3,?4,1,1)",rusqlite::params![id.to_string(),model,lens,iso]).unwrap();
    }

    fn tag(db: &Database, asset: Uuid, name: &str) {
        db.connection
            .execute(
                "INSERT OR IGNORE INTO keywords(id,normalized,display) VALUES (?1,?2,?3)",
                rusqlite::params![format!("k-{name}"), name.to_lowercase(), name],
            )
            .unwrap();
        db.connection.execute("INSERT OR IGNORE INTO asset_keywords(asset_id,keyword_id,origin,display) VALUES (?1,?2,'loupe_user',?3)",rusqlite::params![asset.to_string(),format!("k-{name}"),name]).unwrap();
    }

    fn ids(values: &[crate::FacetValue]) -> Vec<&str> {
        values.iter().map(|v| v.id.as_str()).collect()
    }

    #[test]
    fn every_facet_counts_only_matching_images() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        for (n, model, iso) in [(1, "Canon", 100), (2, "Nikon", 400), (3, "Canon", 400)] {
            let id = register(&mut db, source, &format!("{n}.raw"), n, 0);
            db.connection.execute("INSERT INTO asset_raw_metadata(asset_id,camera_model,iso,raw_width,raw_height) VALUES (?1,?2,?3,1,1)",rusqlite::params![id.to_string(),model,iso]).unwrap();
        }
        let f = facets(
            &db,
            &LibraryFilter {
                camera_models: vec!["Canon".into(), "Missing".into()],
                iso: vec![IsoBucket::Medium],
                ..Default::default()
            },
        );
        let counts = |values: &[crate::FacetValue]| {
            values
                .iter()
                .map(|v| (v.id.clone(), v.count))
                .collect::<Vec<_>>()
        };
        // Nikon and ISO 200 or lower match only outside the selection, so they are gone;
        // the selected but empty "Missing" stays so it can be unchecked.
        assert_eq!(
            counts(&f.camera_models),
            [("Canon".to_owned(), 1), ("Missing".to_owned(), 0)]
        );
        assert_eq!(counts(&f.iso), [(IsoBucket::Medium.id().to_owned(), 1)]);
    }

    #[test]
    fn selecting_a_year_hides_the_other_years() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        // 2024-03-10, 2024-07-01, and 2025-01-05 (UTC).
        for (n, captured_at) in [
            (1, 1_710_028_800_i64),
            (2, 1_719_792_000),
            (3, 1_736_035_200),
        ] {
            let id = register(&mut db, source, &format!("{n}.raw"), n, 0);
            db.connection.execute("INSERT INTO asset_raw_metadata(asset_id,camera_model,captured_at,raw_width,raw_height) VALUES (?1,'A7III',?2,1,1)",rusqlite::params![id.to_string(),captured_at]).unwrap();
        }
        let f = facets(
            &db,
            &LibraryFilter {
                years: vec![2024],
                ..Default::default()
            },
        );
        assert_eq!(ids(&f.years), ["2024"]);
        assert_eq!(f.years[0].count, 2);
        let mut months = ids(&f.months);
        months.sort_unstable();
        assert_eq!(months, ["2024-03", "2024-07"]);
        assert_eq!(f.camera_models[0].count, 2);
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
        let f = facets(
            &db,
            &LibraryFilter {
                camera_models: vec!["A7III".into()],
                ..Default::default()
            },
        );
        let mut lenses = ids(&f.lenses);
        lenses.sort_unstable();
        assert_eq!(lenses, ["FE 24-70", "FE 85"]);
        let mut tags: Vec<_> = f.tags.iter().map(|v| v.label.as_str()).collect();
        tags.sort_unstable();
        assert_eq!(tags, ["Beach", "Portrait"]);
        assert_eq!(ids(&f.camera_models), ["A7III"]);
    }

    #[test]
    fn buckets_are_labelled_and_omitted_when_empty_unless_selected() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let id = register(&mut db, source, "1.raw", 1, 0);
        insert_metadata(&db, id, "A7III", "FE 85", 100);
        let f = facets(&db, &LibraryFilter::default());
        assert_eq!(ids(&f.iso), [IsoBucket::Low.id()]);
        assert_eq!(f.iso[0].label, IsoBucket::Low.label());
        assert!(f.apertures.is_empty());
        let f = facets(
            &db,
            &LibraryFilter {
                iso: vec![IsoBucket::High],
                ..Default::default()
            },
        );
        let high = f.iso.iter().find(|v| v.id == IsoBucket::High.id()).unwrap();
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
        let f = facets(&db, &LibraryFilter::default());
        assert_eq!(f.tags.len(), 40);
        assert!(f.tags.iter().all(|v| v.label.starts_with("Tag")));
    }

    #[test]
    fn missing_metadata_never_matches_metadata_filters() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/p"), "/p").unwrap();
        let bare = register(&mut db, source, "bare.raw", 1, 0);
        let partial = register(&mut db, source, "partial.raw", 2, 0);
        db.connection.execute("INSERT INTO asset_raw_metadata(asset_id,camera_model,raw_width,raw_height) VALUES (?1,'A7III',1,1)",[partial.to_string()]).unwrap();
        let snapshot = FacetSnapshot::build(&db.connection, 0).unwrap();
        let filter = LibraryFilter {
            iso: vec![IsoBucket::Low],
            ..Default::default()
        };
        let resolved = snapshot.resolve(&db.connection, &filter).unwrap();
        assert!(snapshot.matching_rowids(&filter, &resolved).is_empty());
        assert!(facets(&db, &filter).camera_models.is_empty());
        for filter in [
            LibraryFilter {
                years: vec![2024],
                ..Default::default()
            },
            LibraryFilter {
                apertures: vec![ApertureBucket::Fast],
                ..Default::default()
            },
            LibraryFilter {
                focal_lengths: vec![FocalBucket::Normal],
                ..Default::default()
            },
        ] {
            let resolved = snapshot.resolve(&db.connection, &filter).unwrap();
            assert!(snapshot.matching_rowids(&filter, &resolved).is_empty());
        }
        let f = facets(&db, &LibraryFilter::default());
        assert!(f.years.is_empty() && f.iso.is_empty());
        assert_eq!(f.camera_models[0].count, 1);
        assert_ne!(bare, partial);
    }

    #[test]
    fn unknown_selected_values_match_nothing_and_stay_listed() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/p"), "/p").unwrap();
        let id = register(&mut db, source, "1.raw", 1, 0);
        insert_metadata(&db, id, "A7III", "FE 85", 100);
        let filter = LibraryFilter {
            keyword_ids: vec!["gone".into()],
            ..Default::default()
        };
        let f = facets(&db, &filter);
        assert!(f.camera_models.is_empty());
        let gone = f.tags.iter().find(|v| v.id == "gone").unwrap();
        assert_eq!((gone.count, gone.label.as_str()), (0, "gone"));
        db.connection.execute("INSERT INTO keywords(id,normalized,display) VALUES ('known','known','Known label')",[]).unwrap();
        let f = facets(
            &db,
            &LibraryFilter {
                keyword_ids: vec!["known".into()],
                ..Default::default()
            },
        );
        assert_eq!(f.tags[0].label, "Known label");
    }

    #[test]
    fn orphans_count_only_when_included_and_query_and_group_narrow() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/p"), "/p").unwrap();
        let a = register(&mut db, source, "a.raw", 1, 0);
        let b = register(&mut db, source, "b.raw", 2, 0);
        let c = register(&mut db, source, "c.raw", 3, 0);
        for (id, model) in [(a, "Canon"), (b, "Nikon"), (c, "Sony")] {
            insert_metadata(&db, id, model, "Lens", 100);
        }
        db.connection
            .execute(
                "UPDATE content_assets SET orphaned_at = '2026-01-01' WHERE id = ?1",
                [c.to_string()],
            )
            .unwrap();
        db.connection
            .execute(
                "UPDATE file_locations SET availability = 'missing' WHERE asset_id = ?1",
                [c.to_string()],
            )
            .unwrap();
        assert_eq!(
            ids(&facets(&db, &LibraryFilter::default()).camera_models),
            ["Canon", "Nikon"]
        );
        assert_eq!(
            facets(
                &db,
                &LibraryFilter {
                    include_orphaned: true,
                    ..Default::default()
                }
            )
            .camera_models
            .len(),
            3
        );
        db.upsert_search_document(
            b,
            &SearchDocument {
                description: "forest",
                tags: "",
                categories: "",
                filename: "",
                folder: "",
            },
        )
        .unwrap();
        assert_eq!(
            ids(&facets(
                &db,
                &LibraryFilter {
                    query: Some("forest".into()),
                    ..Default::default()
                }
            )
            .camera_models),
            ["Nikon"]
        );
        let group = db.create_group("Favorites", &[a], &[]).unwrap();
        assert_eq!(
            ids(&facets(
                &db,
                &LibraryFilter {
                    group_id: Some(group),
                    ..Default::default()
                }
            )
            .camera_models),
            ["Canon"]
        );
        assert!(
            facets(
                &db,
                &LibraryFilter {
                    group_id: Some(group),
                    query: Some("forest".into()),
                    ..Default::default()
                }
            )
            .camera_models
            .is_empty()
        );
    }

    #[test]
    fn bucket_matches_agrees_with_sql_condition() {
        let db = Database::open_in_memory_for_tests();
        for v in [
            0.0, 1.9, 2.0, 2.1, 4.0, 8.0, 8.1, 24.0, 24.5, 70.0, 200.0, 200.5, 800.0, 3200.0,
            3201.0,
        ] {
            for b in IsoBucket::ALL {
                let sql: bool = db
                    .connection
                    .query_row(
                        &format!("SELECT {} FROM (SELECT ?1 AS iso) m", b.condition("m.iso")),
                        [v],
                        |r| r.get(0),
                    )
                    .unwrap();
                assert_eq!(sql, b.matches(v), "{b:?} {v}");
            }
            for b in ApertureBucket::ALL {
                let sql: bool = db
                    .connection
                    .query_row(
                        &format!("SELECT {} FROM (SELECT ?1 AS aperture) m", b.condition()),
                        [v],
                        |r| r.get(0),
                    )
                    .unwrap();
                assert_eq!(sql, b.matches(v), "{b:?} {v}");
            }
            for b in FocalBucket::ALL {
                let sql: bool = db
                    .connection
                    .query_row(
                        &format!(
                            "SELECT {} FROM (SELECT ?1 AS focal_length_mm) m",
                            b.condition()
                        ),
                        [v],
                        |r| r.get(0),
                    )
                    .unwrap();
                assert_eq!(sql, b.matches(v), "{b:?} {v}");
            }
        }
    }

    fn index_for(
        interval: Duration,
    ) -> (
        tempfile::TempDir,
        crate::DatabaseWriter,
        crate::WriterThread,
        super::FacetIndex,
        Arc<AtomicUsize>,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.sqlite");
        let database = Database::open(&path).unwrap();
        let (writer, writer_thread) = crate::DatabaseWriter::spawn(database).unwrap();
        let reads = crate::ReadPool::open(&path, crate::ReadPoolOptions::default()).unwrap();
        let ready = Arc::new(AtomicUsize::new(0));
        let counter = ready.clone();
        let index = super::FacetIndex::new(reads, writer.generation(), interval, move || {
            counter.fetch_add(1, Ordering::SeqCst);
        });
        (dir, writer, writer_thread, index, ready)
    }

    fn wait_ready(ready: &AtomicUsize, expected: usize) {
        let start = Instant::now();
        while ready.load(Ordering::SeqCst) < expected && start.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(ready.load(Ordering::SeqCst), expected);
    }

    #[test]
    fn first_request_builds_and_is_fresh() {
        let (_dir, writer, writer_thread, index, ready) = index_for(Duration::ZERO);
        let counts = index.facets(&LibraryFilter::default()).unwrap();
        assert!(!counts.stale);
        assert_eq!(counts.facets, LibraryFacets::default());
        assert_eq!(ready.load(Ordering::SeqCst), 0);
        drop(writer);
        writer_thread.join();
    }

    #[test]
    fn write_marks_stale_and_rebuild_emits_ready() {
        let (_dir, writer, writer_thread, index, ready) = index_for(Duration::ZERO);
        assert!(!index.facets(&LibraryFilter::default()).unwrap().stale);
        writer
            .call_blocking(|db| {
                let source = db.add_source(&key("/p"), "/p").unwrap();
                let id = register(db, source, "1.raw", 1, 0);
                insert_metadata(db, id, "Canon", "Lens", 100);
            })
            .unwrap();
        let counts = index.facets(&LibraryFilter::default()).unwrap();
        assert!(counts.stale);
        assert!(counts.facets.camera_models.is_empty());
        wait_ready(&ready, 1);
        assert_eq!(
            ids(&index
                .facets(&LibraryFilter::default())
                .unwrap()
                .facets
                .camera_models),
            ["Canon"]
        );
        assert!(!index.facets(&LibraryFilter::default()).unwrap().stale);
        drop(writer);
        writer_thread.join();
    }

    #[test]
    fn write_during_build_leaves_snapshot_stale() {
        let (_dir, writer, writer_thread, index, ready) = index_for(Duration::ZERO);
        let old = FacetSnapshot::build(
            &index.inner.reads.get().unwrap(),
            writer.generation().current(),
        )
        .unwrap();
        writer
            .call_blocking(|db| db.add_source(&key("/p"), "/p").map(|_| ()))
            .unwrap()
            .unwrap();
        index.inner.state().snapshot = Some(Arc::new(old));
        let counts = index.facets(&LibraryFilter::default()).unwrap();
        assert!(counts.stale);
        wait_ready(&ready, 1);
        assert!(!index.facets(&LibraryFilter::default()).unwrap().stale);
        drop(writer);
        writer_thread.join();
    }

    #[test]
    fn concurrent_stale_requests_start_one_rebuild() {
        let (_dir, writer, writer_thread, index, ready) = index_for(Duration::from_millis(200));
        index.facets(&LibraryFilter::default()).unwrap();
        writer
            .call_blocking(|db| db.add_source(&key("/p"), "/p").map(|_| ()))
            .unwrap()
            .unwrap();
        index.inner.state().last_started = Some(Instant::now());
        let barrier = Arc::new(Barrier::new(9));
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let index = index.clone();
                let barrier = barrier.clone();
                thread::spawn(move || {
                    barrier.wait();
                    let start = Instant::now();
                    let result = index.facets(&LibraryFilter::default()).unwrap();
                    (result.stale, start.elapsed())
                })
            })
            .collect();
        barrier.wait();
        for handle in handles {
            let (stale, elapsed) = handle.join().unwrap();
            assert!(stale);
            assert!(elapsed < Duration::from_millis(100), "{elapsed:?}");
        }
        wait_ready(&ready, 1);
        assert_eq!(ready.load(Ordering::SeqCst), 1);
        drop(writer);
        writer_thread.join();
    }

    #[test]
    fn snapshot_stale_after_rebuild_is_rebuilt_on_the_next_request() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.sqlite");
        let _database = Database::open(&path).unwrap();
        let reads = crate::ReadPool::open(&path, crate::ReadPoolOptions::default()).unwrap();
        let generation = crate::WriteGeneration::default();
        let ready = Arc::new(AtomicUsize::new(0));
        let counter = ready.clone();
        let bump = generation.clone();
        let index = super::FacetIndex::new(reads, generation.clone(), Duration::ZERO, move || {
            if counter.fetch_add(1, Ordering::SeqCst) == 0 {
                bump.bump();
            }
        });
        index.facets(&LibraryFilter::default()).unwrap();
        generation.bump();
        assert!(index.facets(&LibraryFilter::default()).unwrap().stale);
        wait_ready(&ready, 1);
        // The write during that rebuild leaves it stale; no rebuild starts unasked.
        thread::sleep(Duration::from_millis(100));
        assert_eq!(ready.load(Ordering::SeqCst), 1);
        assert!(index.facets(&LibraryFilter::default()).unwrap().stale);
        wait_ready(&ready, 2);
        assert!(!index.facets(&LibraryFilter::default()).unwrap().stale);
    }

    fn next(seed: &mut u64) -> u64 {
        *seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        *seed >> 32
    }

    fn sql_ids(db: &Database, filter: &LibraryFilter) -> Vec<i64> {
        let mut after = None;
        let mut ids = Vec::new();
        loop {
            let page =
                crate::filter::filtered_asset_page(&db.connection, filter, after.as_ref(), 500)
                    .unwrap();
            for asset in &page.assets {
                ids.push(
                    db.connection
                        .query_row(
                            "SELECT rowid FROM content_assets WHERE id = ?1",
                            [asset.asset_id.to_string()],
                            |r| r.get(0),
                        )
                        .unwrap(),
                );
            }
            if page.next.is_none() {
                break;
            }
            after = page.next;
        }
        ids.sort_unstable();
        ids
    }

    #[test]
    fn index_agrees_with_sql_filter_on_random_libraries() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/random"), "/random").unwrap();
        let mut seed = 31_u64;
        let cameras = ["Canon", "Nikon", "Sony"];
        let lenses = ["24", "35", "50", "85"];
        let cats = ["nature", "people", "travel"];
        for n in 0..300 {
            let mut digest = [0_u8; 32];
            digest[..2].copy_from_slice(&(n as u16).to_le_bytes());
            let id = crate::test_support::register_with(
                &mut db,
                source,
                &format!("{n}.{}", if n % 7 == 0 { "tif" } else { "raw" }),
                mochi_core::ContentHash::blake3(digest, 12),
                &crate::test_support::fingerprint(None, 12, crate::test_support::time(1)),
                0,
            );
            let camera = cameras[(next(&mut seed) % 3) as usize];
            let lens = lenses[(next(&mut seed) % 4) as usize];
            let year = [1642204800_i64, 1673740800, 1705276800][(next(&mut seed) % 3) as usize];
            let date = year + (next(&mut seed) % 330) as i64 * 86400;
            let iso = [100.0, 400.0, 1600.0, 6400.0][(next(&mut seed) % 4) as usize];
            let aperture = [1.8, 2.8, 5.6, 11.0][(next(&mut seed) % 4) as usize];
            let focal = [16.0, 35.0, 135.0, 300.0][(next(&mut seed) % 4) as usize];
            let nullable = |value: f64, seed: &mut u64| (next(seed) % 10 != 0).then_some(value);
            db.connection.execute("INSERT INTO asset_raw_metadata(asset_id,camera_model,lens,captured_at,iso,aperture,focal_length_mm,raw_width,raw_height) VALUES (?1,?2,?3,?4,?5,?6,?7,1,1)",rusqlite::params![id.to_string(),camera,lens,(next(&mut seed)%10 != 0).then_some(date),nullable(iso,&mut seed),nullable(aperture,&mut seed),nullable(focal,&mut seed)]).unwrap();
            for _ in 0..next(&mut seed) % 4 {
                tag(&db, id, &format!("Tag{}", next(&mut seed) % 6));
            }
            if next(&mut seed) % 2 == 0 {
                db.connection
                    .execute(
                        "INSERT INTO asset_categories(asset_id,category) VALUES (?1,?2)",
                        rusqlite::params![id.to_string(), cats[(next(&mut seed) % 3) as usize]],
                    )
                    .unwrap();
            }
            if n % 15 == 0 {
                db.connection
                    .execute(
                        "UPDATE content_assets SET orphaned_at = '2026-01-01' WHERE id = ?1",
                        [id.to_string()],
                    )
                    .unwrap();
                db.connection
                    .execute(
                        "UPDATE file_locations SET availability = 'missing' WHERE asset_id = ?1",
                        [id.to_string()],
                    )
                    .unwrap();
            }
        }
        let snapshot = FacetSnapshot::build(&db.connection, 0).unwrap();
        for _ in 0..200 {
            let mut filter = LibraryFilter {
                include_orphaned: next(&mut seed) % 2 == 0,
                kind: [None, Some(MediaKind::Raw), Some(MediaKind::Processed)]
                    [(next(&mut seed) % 3) as usize],
                ..Default::default()
            };
            if next(&mut seed) % 10 < 3 {
                filter
                    .years
                    .push([2022, 2023, 2024][(next(&mut seed) % 3) as usize]);
            }
            if next(&mut seed) % 10 < 3 {
                filter.months.push((
                    [2022, 2023, 2024][(next(&mut seed) % 3) as usize],
                    (next(&mut seed) % 12 + 1) as u32,
                ));
            }
            if next(&mut seed) % 10 < 3 {
                filter
                    .camera_models
                    .push(cameras[(next(&mut seed) % 3) as usize].into());
            }
            if next(&mut seed) % 10 < 3 {
                filter
                    .lenses
                    .push(lenses[(next(&mut seed) % 4) as usize].into());
            }
            if next(&mut seed) % 10 < 3 {
                filter
                    .iso
                    .push(IsoBucket::ALL[(next(&mut seed) % 4) as usize]);
            }
            if next(&mut seed) % 10 < 3 {
                filter
                    .apertures
                    .push(ApertureBucket::ALL[(next(&mut seed) % 4) as usize]);
            }
            if next(&mut seed) % 10 < 3 {
                filter
                    .focal_lengths
                    .push(FocalBucket::ALL[(next(&mut seed) % 4) as usize]);
            }
            if next(&mut seed) % 10 < 3 {
                filter
                    .keyword_ids
                    .push(format!("k-Tag{}", next(&mut seed) % 6));
            }
            if next(&mut seed) % 10 < 3 {
                filter
                    .categories
                    .push(cats[(next(&mut seed) % 3) as usize].into());
            }
            if next(&mut seed) % 2 == 0 {
                if !filter.years.is_empty() {
                    filter
                        .years
                        .push([2022, 2023, 2024][(next(&mut seed) % 3) as usize]);
                }
                if !filter.months.is_empty() {
                    filter.months.push((
                        [2022, 2023, 2024][(next(&mut seed) % 3) as usize],
                        (next(&mut seed) % 12 + 1) as u32,
                    ));
                }
                if !filter.camera_models.is_empty() {
                    filter
                        .camera_models
                        .push(cameras[(next(&mut seed) % 3) as usize].into());
                }
                if !filter.lenses.is_empty() {
                    filter
                        .lenses
                        .push(lenses[(next(&mut seed) % 4) as usize].into());
                }
                if !filter.iso.is_empty() {
                    filter
                        .iso
                        .push(IsoBucket::ALL[(next(&mut seed) % 4) as usize]);
                }
                if !filter.apertures.is_empty() {
                    filter
                        .apertures
                        .push(ApertureBucket::ALL[(next(&mut seed) % 4) as usize]);
                }
                if !filter.focal_lengths.is_empty() {
                    filter
                        .focal_lengths
                        .push(FocalBucket::ALL[(next(&mut seed) % 4) as usize]);
                }
                if !filter.keyword_ids.is_empty() {
                    filter
                        .keyword_ids
                        .push(format!("k-Tag{}", next(&mut seed) % 6));
                }
                if !filter.categories.is_empty() {
                    filter
                        .categories
                        .push(cats[(next(&mut seed) % 3) as usize].into());
                }
            }
            let resolved = snapshot.resolve(&db.connection, &filter).unwrap();
            let matching = sql_ids(&db, &filter);
            assert_eq!(
                snapshot.matching_rowids(&filter, &resolved),
                matching,
                "{filter:?}"
            );
            let counts = snapshot.count(&filter, &resolved);
            for (facet, values) in [
                (crate::filter::Facet::Year, &counts.years),
                (crate::filter::Facet::Month, &counts.months),
                (crate::filter::Facet::Camera, &counts.camera_models),
                (crate::filter::Facet::Lens, &counts.lenses),
                (crate::filter::Facet::Iso, &counts.iso),
                (crate::filter::Facet::Aperture, &counts.apertures),
                (crate::filter::Facet::Focal, &counts.focal_lengths),
                (crate::filter::Facet::Tag, &counts.tags),
                (crate::filter::Facet::Category, &counts.categories),
            ] {
                for value in values {
                    let mut single = filter.clone();
                    match facet {
                        crate::filter::Facet::Year => {
                            single.years = vec![value.id.parse().unwrap()]
                        }
                        crate::filter::Facet::Month => {
                            let (y, m) = value.id.split_once('-').unwrap();
                            single.months = vec![(y.parse().unwrap(), m.parse().unwrap())];
                        }
                        crate::filter::Facet::Camera => {
                            single.camera_models = vec![value.id.clone()]
                        }
                        crate::filter::Facet::Lens => single.lenses = vec![value.id.clone()],
                        crate::filter::Facet::Iso => {
                            single.iso = IsoBucket::ALL
                                .into_iter()
                                .filter(|b| b.id() == value.id)
                                .collect()
                        }
                        crate::filter::Facet::Aperture => {
                            single.apertures = ApertureBucket::ALL
                                .into_iter()
                                .filter(|b| b.id() == value.id)
                                .collect()
                        }
                        crate::filter::Facet::Focal => {
                            single.focal_lengths = FocalBucket::ALL
                                .into_iter()
                                .filter(|b| b.id() == value.id)
                                .collect()
                        }
                        crate::filter::Facet::Tag => single.keyword_ids = vec![value.id.clone()],
                        crate::filter::Facet::Category => {
                            single.categories = vec![value.id.clone()]
                        }
                    }
                    let narrowed: std::collections::HashSet<_> =
                        sql_ids(&db, &single).into_iter().collect();
                    let expected = matching.iter().filter(|id| narrowed.contains(id)).count();
                    assert_eq!(
                        value.count, expected as u64,
                        "{facet:?} {} {filter:?}",
                        value.id
                    );
                }
            }
            // Every camera with matching images is listed, not only selected ones.
            for camera in cameras {
                let mut single = filter.clone();
                single.camera_models = vec![camera.into()];
                let narrowed: std::collections::HashSet<_> =
                    sql_ids(&db, &single).into_iter().collect();
                let expected = matching.iter().filter(|id| narrowed.contains(id)).count() as u64;
                let listed = counts
                    .camera_models
                    .iter()
                    .find(|v| v.id == camera)
                    .map_or(0, |v| v.count);
                assert_eq!(listed, expected, "{camera} {filter:?}");
            }
        }
    }

    #[test]
    #[ignore = "run with --release; 100k-asset facet target is 50 ms"]
    fn hundred_thousand_assets_count_within_budget() {
        let db = Database::open_in_memory_for_tests();
        db.connection.execute_batch("INSERT INTO library_sources(id,path_key,display_path) VALUES ('s',x'01','s'); WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<100000) INSERT INTO content_assets(id,hash_algorithm,content_hash,byte_length) SELECT printf('%08d',n),'blake3',zeroblob(32),n FROM seq; INSERT INTO file_locations(id,asset_id,source_id,relative_path_key,relative_display_path,byte_length,modified_ns) SELECT id,id,'s',CAST(id AS BLOB),id,1,1 FROM content_assets; INSERT INTO asset_raw_metadata(asset_id,camera_model,iso,captured_at,raw_width,raw_height) SELECT id,CASE CAST(id AS INTEGER)%3 WHEN 0 THEN 'Canon' WHEN 1 THEN 'Nikon' ELSE 'Sony' END, CASE CAST(id AS INTEGER)%4 WHEN 0 THEN 100 WHEN 1 THEN 400 WHEN 2 THEN 1600 ELSE 6400 END, 1705276800 + (CAST(id AS INTEGER)%300)*86400,1,1 FROM content_assets;").unwrap();
        let start = Instant::now();
        let snapshot = FacetSnapshot::build(&db.connection, 0).unwrap();
        let build = start.elapsed();
        let filter = LibraryFilter {
            years: vec![2024],
            ..Default::default()
        };
        let start = Instant::now();
        let resolved = snapshot.resolve(&db.connection, &filter).unwrap();
        let counts = snapshot.count(&filter, &resolved);
        let count = start.elapsed();
        println!("facet build: {build:?}; count: {count:?}");
        assert_eq!(
            counts.camera_models.iter().map(|v| v.count).sum::<u64>(),
            100000
        );
        assert!(count < Duration::from_millis(50), "{count:?}");
    }
}
