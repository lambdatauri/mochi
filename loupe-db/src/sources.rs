//! Library source records and source-scan scheduling.

use loupe_core::{JobKind, PathKey};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use uuid::Uuid;

use crate::{Database, DbError};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceRecord {
    pub id: Uuid,
    /// Lossless native encoding of the canonical source root.
    pub path_key: PathKey,
    pub display_path: String,
    pub online: bool,
}

/// Result of [`Database::add_source_unless_overlapping`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceAddition {
    Added(Uuid),
    /// The same root is already a source.
    AlreadyPresent(Uuid),
    /// The root contains, or is contained by, this existing source.
    Overlaps(Uuid),
}

impl Database {
    /// Every library source in creation order.
    pub fn list_sources(&self) -> Result<Vec<SourceRecord>, DbError> {
        let mut statement = self.connection.prepare(
            "SELECT id, path_key, display_path, availability FROM library_sources \
             ORDER BY created_at, rowid",
        )?;
        let rows = statement.query_map([], source_row)?;
        rows.map(|row| row.map_err(DbError::from).and_then(|record| record))
            .collect()
    }

    pub fn source(&self, id: Uuid) -> Result<Option<SourceRecord>, DbError> {
        self.connection
            .query_row(
                "SELECT id, path_key, display_path, availability FROM library_sources \
                 WHERE id = ?1",
                [id.to_string()],
                source_row,
            )
            .optional()?
            .transpose()
    }

    /// Add a source root unless it equals or overlaps an existing one.
    ///
    /// `overlaps` compares two path keys; path semantics belong to the platform
    /// adapter, so the caller supplies them. The check and the insert run in
    /// one immediate transaction, so two additions cannot both pass the check.
    pub fn add_source_unless_overlapping(
        &mut self,
        path_key: &PathKey,
        display_path: &str,
        overlaps: &dyn Fn(&PathKey, &PathKey) -> bool,
    ) -> Result<SourceAddition, DbError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        {
            let mut statement =
                transaction.prepare("SELECT id, path_key FROM library_sources ORDER BY rowid")?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                let id = Uuid::parse_str(&row.get::<_, String>(0)?)?;
                let existing = PathKey::from_bytes(row.get::<_, Vec<u8>>(1)?);
                if existing == *path_key {
                    return Ok(SourceAddition::AlreadyPresent(id));
                }
                if overlaps(&existing, path_key) {
                    return Ok(SourceAddition::Overlaps(id));
                }
            }
        }
        let id = Uuid::new_v4();
        transaction.execute(
            "INSERT INTO library_sources(id, path_key, display_path) VALUES (?1, ?2, ?3)",
            params![id.to_string(), path_key.as_bytes(), display_path],
        )?;
        transaction.commit()?;
        Ok(SourceAddition::Added(id))
    }

    /// Persist a reconciliation job for `source_id`. Requests made before the
    /// queued scan begins share one job; a request made after it began gets a
    /// new job, because the running walk may already have passed new files.
    pub fn enqueue_source_scan(&mut self, source_id: Uuid, now: i64) -> Result<Uuid, DbError> {
        let generation: Option<i64> = self
            .connection
            .query_row(
                "SELECT scan_generation FROM library_sources WHERE id = ?1",
                [source_id.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        let generation = generation.ok_or(DbError::UnknownSource)?;
        let key = format!(
            "{}:{source_id}:{generation}",
            JobKind::SourceReconciliation.as_str()
        );
        let payload = serde_json::json!({ "source_id": source_id.to_string() }).to_string();
        self.enqueue_job(JobKind::SourceReconciliation, &key, &payload, now)
    }
}

/// Decode the payload of a claimed `source_reconciliation` job.
pub fn scan_source_from_payload(payload_json: &str) -> Result<Uuid, DbError> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Payload {
        source_id: String,
    }

    let payload: Payload = serde_json::from_str(payload_json)?;
    Ok(Uuid::parse_str(&payload.source_id)?)
}

fn source_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Result<SourceRecord, DbError>> {
    let id: String = row.get(0)?;
    let path_key: Vec<u8> = row.get(1)?;
    let display_path: String = row.get(2)?;
    let availability: String = row.get(3)?;
    Ok((|| {
        let online = match availability.as_str() {
            "online" => true,
            "offline" => false,
            _ => return Err(DbError::InvalidStoredValue("library_sources.availability")),
        };
        Ok(SourceRecord {
            id: Uuid::parse_str(&id)?,
            path_key: PathKey::from_bytes(path_key),
            display_path,
            online,
        })
    })())
}

#[cfg(test)]
mod tests {
    use loupe_core::{JobKind, PathKey};

    use super::{SourceAddition, scan_source_from_payload};
    use crate::Database;

    fn key(value: &str) -> PathKey {
        PathKey::from_bytes(value.as_bytes().to_vec())
    }

    /// Byte-prefix overlap on `/`-separated test keys.
    fn prefix_overlap(first: &PathKey, second: &PathKey) -> bool {
        let within = |path: &[u8], ancestor: &[u8]| {
            path.starts_with(ancestor)
                && (path.len() == ancestor.len()
                    || ancestor.ends_with(b"/")
                    || path[ancestor.len()] == b'/')
        };
        within(first.as_bytes(), second.as_bytes()) || within(second.as_bytes(), first.as_bytes())
    }

    #[test]
    fn overlapping_roots_are_rejected_and_repeats_are_idempotent() {
        let mut db = Database::open_in_memory_for_tests();
        let SourceAddition::Added(photos) = db
            .add_source_unless_overlapping(&key("/photos"), "/photos", &prefix_overlap)
            .unwrap()
        else {
            panic!("first source must be added");
        };
        assert_eq!(
            db.add_source_unless_overlapping(&key("/photos"), "/photos", &prefix_overlap)
                .unwrap(),
            SourceAddition::AlreadyPresent(photos)
        );
        for overlapping in ["/photos/2026", "/"] {
            assert_eq!(
                db.add_source_unless_overlapping(&key(overlapping), overlapping, &prefix_overlap)
                    .unwrap(),
                SourceAddition::Overlaps(photos),
                "{overlapping}"
            );
        }
        assert!(matches!(
            db.add_source_unless_overlapping(&key("/photos-archive"), "a", &prefix_overlap)
                .unwrap(),
            SourceAddition::Added(_)
        ));
        let sources = db.list_sources().unwrap();
        assert_eq!(sources.len(), 2);
        assert_eq!(sources[0].id, photos);
        assert!(sources[0].online);
        assert_eq!(db.source(photos).unwrap().unwrap().path_key, key("/photos"));
        assert_eq!(db.source(uuid::Uuid::new_v4()).unwrap(), None);
    }

    #[test]
    fn scan_requests_coalesce_until_the_scan_begins() {
        let mut db = Database::open_in_memory_for_tests();
        let SourceAddition::Added(source) = db
            .add_source_unless_overlapping(&key("/photos"), "/photos", &prefix_overlap)
            .unwrap()
        else {
            panic!("source must be added");
        };
        let first = db.enqueue_source_scan(source, 0).unwrap();
        assert_eq!(db.enqueue_source_scan(source, 5).unwrap(), first);
        let claim = db
            .claim_job_of_kind(JobKind::SourceReconciliation, 0, 60)
            .unwrap()
            .unwrap();
        assert_eq!(
            scan_source_from_payload(&claim.payload_json).unwrap(),
            source
        );
        db.begin_source_scan(source).unwrap();
        assert_ne!(db.enqueue_source_scan(source, 6).unwrap(), first);
        assert!(matches!(
            db.enqueue_source_scan(uuid::Uuid::new_v4(), 0),
            Err(crate::DbError::UnknownSource)
        ));
    }
}
