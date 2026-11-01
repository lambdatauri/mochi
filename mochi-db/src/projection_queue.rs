//! Vocabulary rule changes and the `search_projection` job that rebuilds
//! the projections they affect (plan §6.5).

use std::collections::BTreeSet;

use mochi_core::JobKind;
use mochi_core::annotations::{RuleKind, VocabularyRule, normalize_tag};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::annotations::{keyword_id, load_vocabulary, write_projection};
use crate::{Database, DbError};

/// Payload of `search_projection` jobs.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ProjectionJob {
    /// Rebuild every asset in `projection_dirty`.
    DrainDirty,
    /// Apply the pending bulk edit in chunks.
    ApplyBulkEdit { batch_id: String },
}

pub fn projection_job_from_payload(payload: &str) -> Result<ProjectionJob, DbError> {
    Ok(serde_json::from_str(payload)?)
}

impl crate::PooledReader {
    /// Assets whose tags and search rows wait for a rebuild, for progress.
    pub fn projection_backlog(&self) -> Result<u64, DbError> {
        let count: i64 = self.query_row("SELECT COUNT(*) FROM projection_dirty", [], |row| {
            row.get(0)
        })?;
        Ok(u64::try_from(count).unwrap_or(0))
    }
}

/// Retained assets that reference any of `keywords` in a stored layer.
pub(crate) fn affected_assets(
    connection: &Connection,
    keywords: &BTreeSet<String>,
) -> Result<BTreeSet<String>, DbError> {
    let mut statement = connection.prepare(
        "SELECT u.asset_id FROM ( \
           SELECT l.asset_id FROM location_keywords lk \
           JOIN file_locations l ON l.id = lk.location_id \
           JOIN keywords k ON k.id = lk.keyword_id WHERE k.normalized = ?1 \
           UNION SELECT a.asset_id FROM analysis_tags t \
           JOIN analyses a ON a.id = t.analysis_id \
           JOIN keywords k ON k.id = t.keyword_id WHERE k.normalized = ?1 \
           UNION SELECT e.asset_id FROM asset_tag_edits e \
           JOIN keywords k ON k.id = e.keyword_id WHERE k.normalized = ?1 \
         ) u WHERE EXISTS (SELECT 1 FROM file_locations r \
           WHERE r.asset_id = u.asset_id AND r.availability != 'missing')",
    )?;
    let mut assets = BTreeSet::new();
    for keyword in keywords {
        for row in statement.query_map([keyword], |row| row.get::<_, String>(0))? {
            assets.insert(row?);
        }
        // Plugin tags are derived from scores, so no stored row names them.
        for plugin in mochi_core::plugins::PLUGINS {
            if plugin.possible_tags().contains(&keyword.as_str()) {
                assets.extend(crate::plugins::assets_with_results(connection, plugin.id)?);
            }
        }
    }
    Ok(assets)
}

pub(crate) fn mark_dirty(
    connection: &Connection,
    assets: &BTreeSet<String>,
) -> Result<(), DbError> {
    let mut statement =
        connection.prepare("INSERT OR IGNORE INTO projection_dirty(asset_id) VALUES (?1)")?;
    for asset in assets {
        statement.execute([asset])?;
    }
    Ok(())
}

/// Insert a `search_projection` job row inside the caller's transaction.
pub(crate) fn enqueue_job_row(
    connection: &Connection,
    idempotency_key: &str,
    job: &ProjectionJob,
) -> Result<(), DbError> {
    connection.execute(
        "INSERT INTO jobs(id, kind, idempotency_key, payload_json, available_at) \
         VALUES (?1, ?2, ?3, ?4, 0) ON CONFLICT(idempotency_key) DO NOTHING",
        params![
            Uuid::new_v4().to_string(),
            JobKind::SearchProjection.as_str(),
            idempotency_key,
            serde_json::to_string(job)?
        ],
    )?;
    Ok(())
}

/// Keep at most one queued drain. A drain that is already running may have
/// finished its last pass, so a new one is queued next to it.
pub(crate) fn enqueue_drain(connection: &Connection) -> Result<(), DbError> {
    let payload = serde_json::to_string(&ProjectionJob::DrainDirty)?;
    let queued: bool = connection.query_row(
        "SELECT EXISTS (SELECT 1 FROM jobs WHERE kind = ?1 AND payload_json = ?2 \
         AND state = 'queued')",
        params![JobKind::SearchProjection.as_str(), payload],
        |row| row.get(0),
    )?;
    if queued {
        return Ok(());
    }
    let key = format!(
        "{}:drain:{}",
        JobKind::SearchProjection.as_str(),
        Uuid::new_v4()
    );
    enqueue_job_row(connection, &key, &ProjectionJob::DrainDirty)
}

impl Database {
    /// Store a validated rule and mark the images it changes for rebuilding.
    pub fn create_vocabulary_rule(
        &mut self,
        kind: RuleKind,
        source: &str,
        target: Option<&str>,
    ) -> Result<Uuid, DbError> {
        let source = normalize_tag(source)?;
        let target = target.map(normalize_tag).transpose()?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut vocabulary = load_vocabulary(&transaction)?;
        vocabulary.insert(VocabularyRule {
            kind,
            source: source.clone(),
            target: target.clone(),
        })?;
        let source_id = keyword_id(&transaction, &source, &source)?;
        let target_id = target
            .as_deref()
            .map(|target| keyword_id(&transaction, target, target))
            .transpose()?;
        let id = Uuid::new_v4();
        transaction.execute(
            "INSERT INTO vocabulary_rules(id, kind, source_keyword_id, target_keyword_id) \
             VALUES (?1, ?2, ?3, ?4)",
            params![id.to_string(), kind.as_str(), source_id, target_id],
        )?;
        mark_dirty(
            &transaction,
            &affected_assets(&transaction, &vocabulary.feeding(&source))?,
        )?;
        enqueue_drain(&transaction)?;
        transaction.commit()?;
        Ok(id)
    }

    /// Delete a rule; returns false when it no longer exists.
    pub fn delete_vocabulary_rule(&mut self, id: Uuid) -> Result<bool, DbError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let source: Option<String> = transaction
            .query_row(
                "SELECT s.normalized FROM vocabulary_rules r \
                 JOIN keywords s ON s.id = r.source_keyword_id WHERE r.id = ?1",
                [id.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        let Some(source) = source else {
            return Ok(false);
        };
        // Computed before deletion, while the chain through `source` exists.
        let vocabulary = load_vocabulary(&transaction)?;
        let affected = affected_assets(&transaction, &vocabulary.feeding(&source))?;
        transaction.execute(
            "DELETE FROM vocabulary_rules WHERE id = ?1",
            [id.to_string()],
        )?;
        mark_dirty(&transaction, &affected)?;
        enqueue_drain(&transaction)?;
        transaction.commit()?;
        Ok(true)
    }

    /// Rebuild up to `limit` dirty assets; returns how many were rebuilt.
    pub fn drain_projection_dirty(&mut self, limit: usize) -> Result<usize, DbError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let assets: Vec<String> = {
            let mut statement = transaction
                .prepare("SELECT asset_id FROM projection_dirty ORDER BY asset_id LIMIT ?1")?;
            statement
                .query_map([i64::try_from(limit).unwrap_or(i64::MAX)], |row| row.get(0))?
                .collect::<Result<_, _>>()?
        };
        let vocabulary = load_vocabulary(&transaction)?;
        for asset in &assets {
            write_projection(&transaction, asset, &vocabulary)?;
            transaction.execute("DELETE FROM projection_dirty WHERE asset_id = ?1", [asset])?;
        }
        transaction.commit()?;
        Ok(assets.len())
    }

    /// Queue a drain at startup when a crash left dirty assets behind.
    pub fn resume_projection(&mut self) -> Result<(), DbError> {
        let pending: bool = self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM projection_dirty)",
            [],
            |row| row.get(0),
        )?;
        if pending {
            enqueue_drain(&self.connection)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use mochi_core::JobKind;
    use mochi_core::annotations::RuleKind;

    use crate::test_support::{analyze, key, register};
    use crate::{Database, DbError, ProjectionJob, projection_job_from_payload};

    fn queued_drains(db: &Database) -> i64 {
        db.connection
            .query_row(
                "SELECT COUNT(*) FROM jobs WHERE kind = 'search_projection' AND state = 'queued'",
                [],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn drain(db: &mut Database) {
        while db.drain_projection_dirty(2).unwrap() > 0 {}
    }

    #[test]
    fn the_backlog_counts_assets_waiting_for_a_rebuild() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("library.sqlite");
        let mut db = Database::open(&path).unwrap();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let first = register(&mut db, source, "a.ARW", 1, 0);
        let second = register(&mut db, source, "b.ARW", 2, 0);
        let pool = crate::ReadPool::open(&path, crate::ReadPoolOptions::default()).unwrap();
        let backlog = || pool.get().unwrap().projection_backlog().unwrap();
        assert_eq!(backlog(), 0);
        let assets = [first, second].iter().map(ToString::to_string).collect();
        super::mark_dirty(&db.connection, &assets).unwrap();
        assert_eq!(backlog(), 2);
        drain(&mut db);
        assert_eq!(backlog(), 0);
    }

    #[test]
    fn a_rename_updates_search_after_the_drain_and_deleting_it_restores() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let assets: Vec<_> = (1..=3)
            .map(|digest| register(&mut db, source, &format!("{digest}.cr3"), digest, 0))
            .collect();
        // The test description is "A dog on grass.", so use words it lacks.
        for asset in &assets {
            analyze(&mut db, *asset, &["kitten"], &["animals"]);
        }
        let rule = db
            .create_vocabulary_rule(RuleKind::Map, "Kitten", Some("Cat"))
            .unwrap();
        assert_eq!(queued_drains(&db), 1);
        assert_eq!(
            db.search_assets("cat", None, 10).unwrap().len(),
            0,
            "not drained yet"
        );
        drain(&mut db);
        assert_eq!(db.search_assets("cat", None, 10).unwrap().len(), 3);
        assert!(db.search_assets("kitten", None, 10).unwrap().is_empty());

        assert!(db.delete_vocabulary_rule(rule).unwrap());
        drain(&mut db);
        assert_eq!(db.search_assets("kitten", None, 10).unwrap().len(), 3);
        assert!(!db.delete_vocabulary_rule(rule).unwrap());
    }

    #[test]
    fn invalid_rules_are_rejected_before_anything_is_stored() {
        let mut db = Database::open_in_memory_for_tests();
        db.create_vocabulary_rule(RuleKind::Map, "a", Some("b"))
            .unwrap();
        assert!(matches!(
            db.create_vocabulary_rule(RuleKind::Map, "b", Some("a")),
            Err(DbError::Annotation(_))
        ));
        assert!(matches!(
            db.create_vocabulary_rule(RuleKind::Block, " ", None),
            Err(DbError::Annotation(_))
        ));
        let rules: i64 = db
            .connection
            .query_row("SELECT COUNT(*) FROM vocabulary_rules", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(rules, 1);
    }

    #[test]
    fn a_new_drain_is_queued_while_another_runs_so_no_mark_is_lost() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let asset = register(&mut db, source, "a.cr3", 1, 0);
        analyze(&mut db, asset, &["sky"], &["nature"]);
        db.create_vocabulary_rule(RuleKind::Block, "sky", None)
            .unwrap();
        let claim = db
            .claim_job_of_kind(JobKind::SearchProjection, 0, 60)
            .unwrap()
            .unwrap();
        assert_eq!(
            projection_job_from_payload(&claim.payload_json).unwrap(),
            ProjectionJob::DrainDirty
        );
        db.create_vocabulary_rule(RuleKind::Block, "cloud", None)
            .unwrap();
        assert_eq!(queued_drains(&db), 1, "running drain plus one queued");
        db.create_vocabulary_rule(RuleKind::Block, "rain", None)
            .unwrap();
        assert_eq!(queued_drains(&db), 1, "never more than one queued");
    }

    #[test]
    fn resume_queues_a_drain_only_when_work_is_left() {
        let mut db = Database::open_in_memory_for_tests();
        db.resume_projection().unwrap();
        assert_eq!(queued_drains(&db), 0);
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let asset = register(&mut db, source, "a.cr3", 1, 0);
        db.connection
            .execute(
                "INSERT INTO projection_dirty(asset_id) VALUES (?1)",
                [asset.to_string()],
            )
            .unwrap();
        db.resume_projection().unwrap();
        assert_eq!(queued_drains(&db), 1);
    }
}
