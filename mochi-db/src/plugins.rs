//! Analysis plugin results, their jobs, and their switches (ADR 0025).
//!
//! Results hold scores; tags are derived from the current cutoffs whenever
//! an asset's projection is built (plan §6.6).

use std::collections::BTreeSet;

use mochi_core::JobKind;
use mochi_core::plugins::{
    AURORA, ELONGATION, PLUGINS, Plugin, PluginKind, Scores, moon_elongation,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::annotations::refresh;
use crate::jobs::JobOrigin;
use crate::projection_queue::{enqueue_drain, mark_dirty};
use crate::{Database, DbError, PooledReader};

const DISABLED_KEY: &str = "disabled_plugins";

/// What an `ai_plugin` job targets.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PluginJob {
    pub asset_id: Uuid,
    pub plugin_id: String,
}

/// The stored payload of `ai_plugin` jobs.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Payload {
    asset_id: String,
    plugin_id: String,
}

pub fn plugin_job_from_payload(payload_json: &str) -> Result<PluginJob, DbError> {
    let payload: Payload = serde_json::from_str(payload_json)?;
    Ok(PluginJob {
        asset_id: Uuid::parse_str(&payload.asset_id)?,
        plugin_id: payload.plugin_id,
    })
}

/// One plugin as Settings shows it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PluginStatus {
    pub id: &'static str,
    pub name: &'static str,
    pub summary: &'static str,
    pub tags: Vec<&'static str>,
    pub enabled: bool,
    /// Images with a result of the plugin's current version.
    pub images: u64,
    /// Queued or running `ai_plugin` jobs.
    pub pending: u64,
}

/// What **Run on analyzed images** did.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PluginRun {
    /// Model questions queued.
    pub queued: u64,
    /// Computed results stored right away.
    pub computed: u64,
    /// Images that already had a result or a queued job.
    pub skipped: u64,
}

fn job_key(asset: &str, plugin: &Plugin, model_identity: &str) -> String {
    format!(
        "{}:{asset}:{}:{}:{model_identity}",
        JobKind::AiPlugin.as_str(),
        plugin.id,
        plugin.result_version
    )
}

pub(crate) fn disabled_plugins(connection: &Connection) -> Result<BTreeSet<String>, DbError> {
    let stored: Option<String> = connection
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [DISABLED_KEY],
            |row| row.get(0),
        )
        .optional()?;
    Ok(stored
        .and_then(|value| serde_json::from_str(&value).ok())
        .unwrap_or_default())
}

fn enabled_plugins(connection: &Connection) -> Result<Vec<&'static Plugin>, DbError> {
    let disabled = disabled_plugins(connection)?;
    Ok(PLUGINS
        .into_iter()
        .filter(|plugin| !disabled.contains(plugin.id))
        .collect())
}

/// Tags that enabled plugins add to an asset whose current analysis has
/// `ai_tags`: only from results of each plugin's current version, and only
/// while the analysis still triggers the plugin. The newest result wins.
pub(crate) fn plugin_tags(
    connection: &Connection,
    asset: &str,
    ai_tags: &[String],
) -> Result<Vec<String>, DbError> {
    let mut tags = Vec::new();
    let mut latest = connection.prepare_cached(
        "SELECT scores_json FROM plugin_results \
         WHERE asset_id = ?1 AND plugin_id = ?2 AND result_version = ?3 \
         ORDER BY completed_at DESC LIMIT 1",
    )?;
    // The scene pack tags auroras itself (ADR 0029); while it is on, the
    // question plugin's colour tags would only duplicate them.
    let scene_pack = crate::vision::scene_pack_enabled(connection)?;
    for plugin in enabled_plugins(connection)? {
        if !plugin.triggered_by(ai_tags) || (scene_pack && plugin.id == AURORA.id) {
            continue;
        }
        let scores: Option<String> = latest
            .query_row(params![asset, plugin.id, plugin.result_version], |row| {
                row.get(0)
            })
            .optional()?;
        let Some(scores) = scores else { continue };
        let scores: Scores = serde_json::from_str(&scores)
            .map_err(|_| DbError::InvalidStoredValue("plugin_results.scores_json"))?;
        tags.extend(plugin.tags(&scores).into_iter().map(str::to_owned));
    }
    Ok(tags)
}

fn store_result(
    connection: &Connection,
    asset: &str,
    plugin: &Plugin,
    model_identity: &str,
    scores: &Scores,
    duration_ms: u64,
) -> Result<(), DbError> {
    let duration_ms = i64::try_from(duration_ms)
        .map_err(|_| DbError::InvalidStoredValue("plugin_results.duration_ms"))?;
    connection.execute(
        "INSERT INTO plugin_results(asset_id, plugin_id, result_version, model_identity, \
         scores_json, duration_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
         ON CONFLICT(asset_id, plugin_id, result_version, model_identity) DO UPDATE SET \
         scores_json = excluded.scores_json, duration_ms = excluded.duration_ms, \
         completed_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
        params![
            asset,
            plugin.id,
            plugin.result_version,
            model_identity,
            serde_json::to_string(scores)?,
            duration_ms
        ],
    )?;
    Ok(())
}

fn has_result(
    connection: &Connection,
    asset: &str,
    plugin: &Plugin,
    model_identity: &str,
) -> Result<bool, DbError> {
    Ok(connection.query_row(
        "SELECT EXISTS (SELECT 1 FROM plugin_results WHERE asset_id = ?1 AND plugin_id = ?2 \
         AND result_version = ?3 AND model_identity = ?4)",
        params![asset, plugin.id, plugin.result_version, model_identity],
        |row| row.get(0),
    )?)
}

/// Compute a plugin that needs no model. Returns whether a result was stored.
fn compute(connection: &Connection, asset: &str, plugin: &Plugin) -> Result<bool, DbError> {
    match plugin.kind {
        PluginKind::MoonPhase => {
            let captured_at: Option<i64> = connection
                .query_row(
                    "SELECT captured_at FROM asset_raw_metadata WHERE asset_id = ?1",
                    [asset],
                    |row| row.get(0),
                )
                .optional()?
                .flatten();
            let Some(captured_at) = captured_at else {
                return Ok(false);
            };
            let scores = Scores::from([(ELONGATION.to_owned(), moon_elongation(captured_at))]);
            store_result(connection, asset, plugin, "", &scores, 0)?;
            Ok(true)
        }
        PluginKind::Questions(_) => Ok(false),
    }
}

/// Queue a plugin's model questions. Returns whether a job was queued; a
/// queued or running job is kept, a finished one is queued again.
fn enqueue(
    connection: &Connection,
    asset: &str,
    plugin: &Plugin,
    model_identity: &str,
    origin: JobOrigin,
) -> Result<bool, DbError> {
    let key = job_key(asset, plugin, model_identity);
    let origin = match origin {
        JobOrigin::User => "user",
        JobOrigin::Automatic => "automatic",
    };
    let state: Option<String> = connection
        .query_row(
            "SELECT state FROM jobs WHERE idempotency_key = ?1",
            [&key],
            |row| row.get(0),
        )
        .optional()?;
    match state.as_deref() {
        Some("queued" | "running") => Ok(false),
        Some(_) => {
            connection.execute(
                "UPDATE jobs SET state = 'queued', attempts = 0, available_at = 0, \
                 lease_expires_at = NULL, lease_token = NULL, last_error = NULL, origin = ?2, \
                 updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE idempotency_key = ?1",
                params![key, origin],
            )?;
            Ok(true)
        }
        None => {
            let payload = Payload {
                asset_id: asset.to_owned(),
                plugin_id: plugin.id.to_owned(),
            };
            connection.execute(
                "INSERT INTO jobs(id, kind, idempotency_key, payload_json, available_at, origin) \
                 VALUES (?1, ?2, ?3, ?4, 0, ?5)",
                params![
                    Uuid::new_v4().to_string(),
                    JobKind::AiPlugin.as_str(),
                    key,
                    serde_json::to_string(&payload)?,
                    origin
                ],
            )?;
            Ok(true)
        }
    }
}

/// Run what an analysis with `ai_tags` triggers, inside the transaction
/// that records it: computed plugins now, model questions as jobs.
pub(crate) fn after_analysis(
    connection: &Connection,
    asset: &str,
    ai_tags: &[String],
    model_identity: &str,
) -> Result<(), DbError> {
    for plugin in enabled_plugins(connection)? {
        if !plugin.triggered_by(ai_tags) {
            continue;
        }
        match plugin.kind {
            PluginKind::Questions(_) => {
                if !has_result(connection, asset, plugin, model_identity)? {
                    enqueue(
                        connection,
                        asset,
                        plugin,
                        model_identity,
                        JobOrigin::Automatic,
                    )?;
                }
            }
            PluginKind::MoonPhase => {
                if !has_result(connection, asset, plugin, "")? {
                    compute(connection, asset, plugin)?;
                }
            }
        }
    }
    Ok(())
}

/// Assets that have any result of `plugin`.
pub(crate) fn assets_with_results(
    connection: &Connection,
    plugin_id: &str,
) -> Result<BTreeSet<String>, DbError> {
    let mut statement =
        connection.prepare("SELECT DISTINCT asset_id FROM plugin_results WHERE plugin_id = ?1")?;
    let assets = statement
        .query_map([plugin_id], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    Ok(assets)
}

/// The normalized tags of each asset's current analysis, for assets with
/// a retained location.
fn current_analysis_tags(connection: &Connection) -> Result<Vec<(String, Vec<String>)>, DbError> {
    let mut statement = connection.prepare(
        "SELECT a.asset_id, k.normalized FROM analyses a \
         JOIN analysis_tags t ON t.analysis_id = a.id \
         JOIN keywords k ON k.id = t.keyword_id \
         WHERE a.id = (SELECT c.id FROM analyses c WHERE c.asset_id = a.asset_id \
                       ORDER BY c.completed_at DESC, c.rowid DESC LIMIT 1) \
         AND EXISTS (SELECT 1 FROM file_locations l \
                     WHERE l.asset_id = a.asset_id AND l.availability != 'missing') \
         ORDER BY a.asset_id, t.position",
    )?;
    let mut assets: Vec<(String, Vec<String>)> = Vec::new();
    for row in statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))? {
        let (asset, tag): (String, String) = row?;
        match assets.last_mut() {
            Some((last, tags)) if *last == asset => tags.push(tag),
            _ => assets.push((asset, vec![tag])),
        }
    }
    Ok(assets)
}

/// Every plugin with its switch and how many images it has tagged.
fn overview(connection: &Connection) -> Result<Vec<PluginStatus>, DbError> {
    let disabled = disabled_plugins(connection)?;
    PLUGINS
        .into_iter()
        .map(|plugin| {
            let images: i64 = connection.query_row(
                "SELECT COUNT(DISTINCT asset_id) FROM plugin_results \
                     WHERE plugin_id = ?1 AND result_version = ?2",
                params![plugin.id, plugin.result_version],
                |row| row.get(0),
            )?;
            let pending: i64 = connection.query_row(
                "SELECT COUNT(*) FROM jobs WHERE kind = ?1 \
                     AND state IN ('queued', 'running') \
                     AND json_extract(payload_json, '$.plugin_id') = ?2",
                params![JobKind::AiPlugin.as_str(), plugin.id],
                |row| row.get(0),
            )?;
            Ok(PluginStatus {
                id: plugin.id,
                name: plugin.name,
                summary: plugin.summary,
                tags: plugin.possible_tags(),
                enabled: !disabled.contains(plugin.id),
                images: u64::try_from(images).unwrap_or(0),
                pending: u64::try_from(pending).unwrap_or(0),
            })
        })
        .collect()
}

impl PooledReader {
    pub fn plugin_overview(&self) -> Result<Vec<PluginStatus>, DbError> {
        overview(self)
    }
}

impl Database {
    pub fn plugin_overview(&self) -> Result<Vec<PluginStatus>, DbError> {
        overview(&self.connection)
    }

    /// Turn a plugin on or off. Images with its results are re-projected so
    /// its tags appear or disappear; nothing is queued or computed.
    pub fn set_plugin_enabled(&mut self, plugin_id: &str, enabled: bool) -> Result<(), DbError> {
        let plugin = mochi_core::plugins::plugin(plugin_id).ok_or(DbError::UnknownPlugin)?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut disabled = disabled_plugins(&transaction)?;
        let changed = if enabled {
            disabled.remove(plugin.id)
        } else {
            disabled.insert(plugin.id.to_owned())
        };
        if changed {
            transaction.execute(
                "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE \
                 SET value = excluded.value, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
                params![DISABLED_KEY, serde_json::to_string(&disabled)?],
            )?;
            let assets = assets_with_results(&transaction, plugin.id)?;
            if !assets.is_empty() {
                mark_dirty(&transaction, &assets)?;
                enqueue_drain(&transaction)?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    /// **Run on analyzed images**: every image whose current analysis
    /// triggers the plugin and has no result gets one, computed now or
    /// queued for `model_identity`.
    pub fn run_plugin_on_analyzed(
        &mut self,
        plugin_id: &str,
        model_identity: &str,
    ) -> Result<PluginRun, DbError> {
        let plugin = mochi_core::plugins::plugin(plugin_id).ok_or(DbError::UnknownPlugin)?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut run = PluginRun::default();
        let mut computed = BTreeSet::new();
        for (asset, tags) in current_analysis_tags(&transaction)? {
            if !plugin.triggered_by(&tags) {
                continue;
            }
            match plugin.kind {
                PluginKind::Questions(_) => {
                    if !has_result(&transaction, &asset, plugin, model_identity)?
                        && enqueue(
                            &transaction,
                            &asset,
                            plugin,
                            model_identity,
                            JobOrigin::User,
                        )?
                    {
                        run.queued += 1;
                    } else {
                        run.skipped += 1;
                    }
                }
                PluginKind::MoonPhase => {
                    if !has_result(&transaction, &asset, plugin, "")?
                        && compute(&transaction, &asset, plugin)?
                    {
                        run.computed += 1;
                        computed.insert(asset);
                    } else {
                        run.skipped += 1;
                    }
                }
            }
        }
        if !computed.is_empty() {
            mark_dirty(&transaction, &computed)?;
            enqueue_drain(&transaction)?;
        }
        transaction.commit()?;
        Ok(run)
    }

    /// Whether the plugin's current version already has a result for the model.
    pub fn has_plugin_result(
        &self,
        asset_id: Uuid,
        plugin_id: &str,
        model_identity: &str,
    ) -> Result<bool, DbError> {
        let plugin = mochi_core::plugins::plugin(plugin_id).ok_or(DbError::UnknownPlugin)?;
        has_result(
            &self.connection,
            &asset_id.to_string(),
            plugin,
            model_identity,
        )
    }

    /// Whether the plugin is on and the asset's current analysis triggers it,
    /// so a queued job is still worth running.
    pub fn plugin_applies(&self, asset_id: Uuid, plugin_id: &str) -> Result<bool, DbError> {
        let plugin = mochi_core::plugins::plugin(plugin_id).ok_or(DbError::UnknownPlugin)?;
        if disabled_plugins(&self.connection)?.contains(plugin.id) {
            return Ok(false);
        }
        let tags =
            crate::annotations::current_analysis_tags(&self.connection, &asset_id.to_string())?;
        Ok(plugin.triggered_by(&tags))
    }

    /// Store a question plugin's scores and rebuild the asset's projection.
    pub fn record_plugin_result(
        &mut self,
        asset_id: Uuid,
        plugin_id: &str,
        model_identity: &str,
        scores: &Scores,
        duration_ms: u64,
    ) -> Result<(), DbError> {
        let plugin = mochi_core::plugins::plugin(plugin_id).ok_or(DbError::UnknownPlugin)?;
        let asset = asset_id.to_string();
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        crate::annotations::require_asset(&transaction, &asset)?;
        store_result(
            &transaction,
            &asset,
            plugin,
            model_identity,
            scores,
            duration_ms,
        )?;
        refresh(&transaction, &asset)?;
        transaction.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use mochi_core::JobKind;
    use mochi_core::annotations::RuleKind;
    use mochi_core::plugins::Scores;
    use uuid::Uuid;

    use super::plugin_job_from_payload;
    use crate::test_support::{analyze, analyze_with, key, register};
    use crate::{Database, DbError};

    fn ai_tags(db: &Database, asset: Uuid) -> Vec<String> {
        let mut statement = db
            .connection
            .prepare(
                "SELECT k.normalized FROM asset_keywords a JOIN keywords k ON k.id = a.keyword_id \
                 WHERE a.asset_id = ?1 AND a.origin = 'loupe_ai' ORDER BY k.normalized",
            )
            .unwrap();
        statement
            .query_map([asset.to_string()], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn plugin_jobs(db: &Database) -> Vec<(String, String)> {
        let mut statement = db
            .connection
            .prepare("SELECT payload_json, state FROM jobs WHERE kind = 'ai_plugin' ORDER BY rowid")
            .unwrap();
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn library() -> (Database, Uuid, Uuid) {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let aurora = register(&mut db, source, "night/aurora.ARW", 1, 0);
        let moon = register(&mut db, source, "night/moon.ARW", 2, 0);
        (db, aurora, moon)
    }

    fn captured(db: &Database, asset: Uuid, unix: i64) {
        db.connection
            .execute(
                "INSERT INTO asset_raw_metadata(asset_id, captured_at, raw_width, raw_height) \
                 VALUES (?1, ?2, 1, 1)",
                rusqlite::params![asset.to_string(), unix],
            )
            .unwrap();
    }

    fn scores(pairs: &[(&str, f64)]) -> Scores {
        pairs.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect()
    }

    fn drain(db: &mut Database) {
        while db.drain_projection_dirty(10).unwrap() > 0 {}
    }

    #[test]
    fn an_aurora_analysis_queues_one_question_job_and_its_result_adds_tags() {
        let (mut db, aurora, _) = library();
        analyze(
            &mut db,
            aurora,
            &["aurora borealis", "night sky", "stars", "snow", "trees"],
            &["nature"],
        );
        let jobs = plugin_jobs(&db);
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].1, "queued");
        let job = plugin_job_from_payload(&jobs[0].0).unwrap();
        assert_eq!((job.asset_id, job.plugin_id.as_str()), (aurora, "aurora"));
        assert!(db.plugin_applies(aurora, "aurora").unwrap());

        // Re-analysis with the same model keeps the single job.
        analyze(
            &mut db,
            aurora,
            &["aurora borealis", "night sky", "stars", "snow", "trees"],
            &["nature"],
        );
        assert_eq!(plugin_jobs(&db).len(), 1);

        db.record_plugin_result(
            aurora,
            "aurora",
            "bonsai-27b-q1",
            &scores(&[
                ("aurora", 0.95),
                ("green", 0.99),
                ("red", 0.4),
                ("purple", 0.9),
            ]),
            3200,
        )
        .unwrap();
        assert!(
            db.has_plugin_result(aurora, "aurora", "bonsai-27b-q1")
                .unwrap()
        );
        let tags = ai_tags(&db, aurora);
        assert!(tags.contains(&"green aurora".to_owned()));
        assert!(tags.contains(&"red aurora".to_owned()));
        assert!(!tags.iter().any(|tag| tag.contains("purple")));
        assert_eq!(db.search_assets("red aurora", None, 10).unwrap().len(), 1);

        // A newer analysis that no longer sees an aurora drops the plugin tags.
        analyze(
            &mut db,
            aurora,
            &["night sky", "stars", "snow", "trees", "cabin"],
            &["nature"],
        );
        assert!(
            !ai_tags(&db, aurora)
                .iter()
                .any(|tag| tag.ends_with("aurora"))
        );
    }

    #[test]
    fn a_moon_analysis_computes_the_phase_without_a_job() {
        let (mut db, _, moon) = library();
        captured(&db, moon, 1_713_916_140); // full moon, 2024-04-23
        analyze(
            &mut db,
            moon,
            &["full moon", "night sky", "clouds", "trees", "silhouette"],
            &["nature"],
        );
        assert!(plugin_jobs(&db).is_empty());
        assert!(ai_tags(&db, moon).contains(&"full moon".to_owned()));
        assert!(db.has_plugin_result(moon, "moon", "").unwrap());

        // Without a capture time there is no phase.
        let (mut db, _, moon) = library();
        analyze(
            &mut db,
            moon,
            &["moon", "night sky", "clouds", "trees", "silhouette"],
            &["nature"],
        );
        assert!(!db.has_plugin_result(moon, "moon", "").unwrap());
    }

    #[test]
    fn disabling_a_plugin_hides_its_tags_and_stops_new_jobs() {
        let (mut db, aurora, moon) = library();
        captured(&db, moon, 1_713_916_140);
        analyze(
            &mut db,
            moon,
            &["moon", "night sky", "clouds", "trees", "silhouette"],
            &["nature"],
        );
        assert!(ai_tags(&db, moon).contains(&"full moon".to_owned()));

        db.set_plugin_enabled("moon", false).unwrap();
        drain(&mut db);
        assert!(!ai_tags(&db, moon).contains(&"full moon".to_owned()));
        db.set_plugin_enabled("aurora", false).unwrap();
        analyze(
            &mut db,
            aurora,
            &["aurora", "night sky", "stars", "snow", "trees"],
            &["nature"],
        );
        assert!(plugin_jobs(&db).is_empty());
        assert!(!db.plugin_applies(aurora, "aurora").unwrap());

        let overview = db.plugin_overview().unwrap();
        assert_eq!(overview.len(), 2);
        assert!(overview.iter().all(|plugin| !plugin.enabled));
        assert_eq!(overview[1].images, 1);

        db.set_plugin_enabled("moon", true).unwrap();
        drain(&mut db);
        assert!(ai_tags(&db, moon).contains(&"full moon".to_owned()));
        assert!(matches!(
            db.set_plugin_enabled("nope", true),
            Err(DbError::UnknownPlugin)
        ));
    }

    #[test]
    fn run_on_analyzed_images_fills_only_the_missing_results() {
        let (mut db, aurora, moon) = library();
        db.set_plugin_enabled("aurora", false).unwrap();
        db.set_plugin_enabled("moon", false).unwrap();
        captured(&db, moon, 1_713_916_140);
        analyze(
            &mut db,
            aurora,
            &["northern lights", "night sky", "stars", "snow", "trees"],
            &["nature"],
        );
        analyze(
            &mut db,
            moon,
            &["moon", "night sky", "clouds", "trees", "silhouette"],
            &["nature"],
        );
        db.set_plugin_enabled("aurora", true).unwrap();
        db.set_plugin_enabled("moon", true).unwrap();

        let run = db
            .run_plugin_on_analyzed("aurora", "bonsai-27b-q1")
            .unwrap();
        assert_eq!((run.queued, run.computed, run.skipped), (1, 0, 0));
        let again = db
            .run_plugin_on_analyzed("aurora", "bonsai-27b-q1")
            .unwrap();
        assert_eq!((again.queued, again.skipped), (0, 1));
        let jobs = plugin_jobs(&db);
        assert_eq!(jobs.len(), 1);
        assert_eq!(db.plugin_overview().unwrap()[0].pending, 1);

        let run = db.run_plugin_on_analyzed("moon", "bonsai-27b-q1").unwrap();
        assert_eq!((run.queued, run.computed), (0, 1));
        drain(&mut db);
        assert!(ai_tags(&db, moon).contains(&"full moon".to_owned()));
        assert_eq!(db.run_plugin_on_analyzed("moon", "m").unwrap().skipped, 1);
        assert!(matches!(
            db.run_plugin_on_analyzed("nope", "m"),
            Err(DbError::UnknownPlugin)
        ));
    }

    #[test]
    fn a_different_model_gets_its_own_question_job() {
        let (mut db, aurora, _) = library();
        analyze_with(
            &mut db,
            aurora,
            "model-a",
            &["aurora", "sky", "stars", "snow", "trees"],
            &["nature"],
        );
        analyze_with(
            &mut db,
            aurora,
            "model-b",
            &["aurora", "sky", "stars", "snow", "trees"],
            &["nature"],
        );
        assert_eq!(plugin_jobs(&db).len(), 2);
        assert_eq!(
            db.connection
                .query_row(
                    "SELECT COUNT(*) FROM jobs WHERE kind = ?1",
                    [JobKind::AiPlugin.as_str()],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
            2
        );
    }

    #[test]
    fn rules_apply_to_plugin_tags() {
        let (mut db, aurora, _) = library();
        analyze(
            &mut db,
            aurora,
            &["aurora", "sky", "stars", "snow", "trees"],
            &["nature"],
        );
        db.record_plugin_result(
            aurora,
            "aurora",
            "bonsai-27b-q1",
            &scores(&[("aurora", 0.95), ("green", 0.99), ("red", 0.9)]),
            1,
        )
        .unwrap();
        db.create_vocabulary_rule(RuleKind::Block, "red aurora", None)
            .unwrap();
        drain(&mut db);
        let tags = ai_tags(&db, aurora);
        assert!(tags.contains(&"green aurora".to_owned()));
        assert!(!tags.contains(&"red aurora".to_owned()));
    }
}
