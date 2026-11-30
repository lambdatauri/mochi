//! Editable analysis results (plan §6.5): analyses, the user edit layer, and
//! the derived keyword, category, and search projection. Every write
//! recomputes the affected projection in the same transaction.

use mochi_core::annotations::{
    AnnotationLayers, EditOp, LightroomKeyword, Projection, RuleKind, Vocabulary, VocabularyRule,
    category_edits_for, check_category, check_description, normalize_tags, project,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use uuid::Uuid;

use crate::search::{SearchDocument, write_search_document};
use crate::{Database, DbError};

/// A completed analysis to store (plan §6.4). Tags are normalized and
/// categories checked here; model output is validated before this call.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewAnalysis<'a> {
    pub model_identity: &'a str,
    pub prompt_version: &'a str,
    pub preview_sha256: Option<&'a str>,
    pub description: &'a str,
    pub tags: &'a [String],
    pub categories: &'a [String],
    pub duration_ms: u64,
}

/// The newest completed analysis of an asset.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct CurrentAnalysis {
    pub id: String,
    // Read by annotation views (Task 8).
    #[allow(dead_code)]
    pub model_identity: String,
    #[allow(dead_code)]
    pub prompt_version: String,
    #[allow(dead_code)]
    pub completed_at: String,
}

impl Database {
    /// Store an analysis and rebuild the asset's projection. The same asset,
    /// model, and prompt replace the earlier result; user edits are untouched.
    pub fn record_analysis(
        &mut self,
        asset_id: Uuid,
        analysis: &NewAnalysis<'_>,
    ) -> Result<Uuid, DbError> {
        let tags = normalize_tags(analysis.tags)?;
        let mut categories: Vec<String> = Vec::with_capacity(analysis.categories.len());
        for category in analysis.categories {
            check_category(category)?;
            if !categories.contains(category) {
                categories.push(category.clone());
            }
        }
        let categories_json = serde_json::to_string(&categories)?;
        let duration_ms = i64::try_from(analysis.duration_ms)
            .map_err(|_| DbError::InvalidStoredValue("analyses.duration_ms"))?;
        let asset = asset_id.to_string();
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        require_asset(&transaction, &asset)?;
        transaction.execute(
            "INSERT INTO analyses(id, asset_id, model_identity, prompt_version, preview_sha256, \
             description, categories_json, duration_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) \
             ON CONFLICT(asset_id, model_identity, prompt_version) DO UPDATE SET \
             preview_sha256 = excluded.preview_sha256, description = excluded.description, \
             categories_json = excluded.categories_json, duration_ms = excluded.duration_ms, \
             completed_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
            params![
                Uuid::new_v4().to_string(),
                asset,
                analysis.model_identity,
                analysis.prompt_version,
                analysis.preview_sha256,
                analysis.description.trim(),
                categories_json,
                duration_ms
            ],
        )?;
        let id: String = transaction.query_row(
            "SELECT id FROM analyses WHERE asset_id = ?1 AND model_identity = ?2 \
             AND prompt_version = ?3",
            params![asset, analysis.model_identity, analysis.prompt_version],
            |row| row.get(0),
        )?;
        transaction.execute("DELETE FROM analysis_tags WHERE analysis_id = ?1", [&id])?;
        for (position, tag) in tags.iter().enumerate() {
            let keyword = keyword_id(&transaction, tag, tag)?;
            transaction.execute(
                "INSERT INTO analysis_tags(analysis_id, keyword_id, position) VALUES (?1, ?2, ?3)",
                params![id, keyword, i64::try_from(position).unwrap_or(i64::MAX)],
            )?;
        }
        crate::plugins::after_analysis(&transaction, &asset, &tags, analysis.model_identity)?;
        refresh(&transaction, &asset)?;
        transaction.commit()?;
        Ok(Uuid::parse_str(&id)?)
    }
}

/// One per-image tag change. `restore` deletes the edit row, returning the
/// tag to what the other layers say.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TagEdits {
    pub add: Vec<String>,
    pub remove: Vec<String>,
    pub restore: Vec<String>,
}

impl Database {
    pub fn set_description_override(
        &mut self,
        asset_id: Uuid,
        description: &str,
    ) -> Result<(), DbError> {
        let description = check_description(description)?;
        self.edit(asset_id, move |connection, asset| {
            connection.execute(
                "INSERT INTO asset_description_overrides(asset_id, description) VALUES (?1, ?2) \
                 ON CONFLICT(asset_id) DO UPDATE SET description = excluded.description, \
                 updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
                params![asset, description],
            )?;
            Ok(())
        })
    }

    pub fn revert_description(&mut self, asset_id: Uuid) -> Result<(), DbError> {
        self.edit(asset_id, |connection, asset| {
            connection.execute(
                "DELETE FROM asset_description_overrides WHERE asset_id = ?1",
                [asset],
            )?;
            Ok(())
        })
    }

    pub fn edit_asset_tags(&mut self, asset_id: Uuid, edits: &TagEdits) -> Result<(), DbError> {
        let add = normalize_tags(&edits.add)?;
        let remove = normalize_tags(&edits.remove)?;
        let restore = normalize_tags(&edits.restore)?;
        self.edit(asset_id, move |connection, asset| {
            for tag in &restore {
                connection.execute(
                    "DELETE FROM asset_tag_edits WHERE asset_id = ?1 AND keyword_id = \
                     (SELECT id FROM keywords WHERE normalized = ?2)",
                    params![asset, tag],
                )?;
            }
            for (tags, op) in [(&add, EditOp::Add), (&remove, EditOp::Remove)] {
                for tag in tags {
                    let keyword = keyword_id(connection, tag, tag)?;
                    set_tag_edit(connection, asset, &keyword, op)?;
                }
            }
            Ok(())
        })
    }

    /// Set the image's categories; they are stored as edits relative to the
    /// current analysis so re-analysis keeps the user's choice.
    pub fn edit_asset_categories(
        &mut self,
        asset_id: Uuid,
        categories: &[String],
    ) -> Result<(), DbError> {
        let desired = categories.to_vec();
        self.edit(asset_id, move |connection, asset| {
            let (layers, _) = load_layers(connection, asset)?;
            let edits = category_edits_for(&layers.ai_categories, &desired)?;
            connection.execute(
                "DELETE FROM asset_category_edits WHERE asset_id = ?1",
                [asset],
            )?;
            for (category, op) in &edits {
                connection.execute(
                    "INSERT INTO asset_category_edits(asset_id, category, op) VALUES (?1, ?2, ?3)",
                    params![asset, category, op.as_str()],
                )?;
            }
            Ok(())
        })
    }

    /// Apply `change` and rebuild the projection in one transaction.
    fn edit(
        &mut self,
        asset_id: Uuid,
        change: impl FnOnce(&Connection, &str) -> Result<(), DbError>,
    ) -> Result<(), DbError> {
        let asset = asset_id.to_string();
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        require_asset(&transaction, &asset)?;
        change(&transaction, &asset)?;
        refresh(&transaction, &asset)?;
        transaction.commit()?;
        Ok(())
    }
}

pub(crate) fn require_asset(connection: &Connection, asset: &str) -> Result<(), DbError> {
    let exists: bool = connection.query_row(
        "SELECT EXISTS (SELECT 1 FROM content_assets WHERE id = ?1)",
        [asset],
        |row| row.get(0),
    )?;
    if exists {
        Ok(())
    } else {
        Err(DbError::UnknownAsset)
    }
}

/// The durable ID of a normalized keyword, created on first use.
pub(crate) fn keyword_id(
    connection: &Connection,
    normalized: &str,
    display: &str,
) -> Result<String, DbError> {
    connection.execute(
        "INSERT INTO keywords(id, normalized, display) VALUES (?1, ?2, ?3) \
         ON CONFLICT(normalized) DO NOTHING",
        params![Uuid::new_v4().to_string(), normalized, display],
    )?;
    Ok(connection.query_row(
        "SELECT id FROM keywords WHERE normalized = ?1",
        [normalized],
        |row| row.get(0),
    )?)
}

pub(crate) fn set_tag_edit(
    connection: &Connection,
    asset: &str,
    keyword: &str,
    op: EditOp,
) -> Result<(), DbError> {
    connection.execute(
        "INSERT INTO asset_tag_edits(asset_id, keyword_id, op) VALUES (?1, ?2, ?3) \
         ON CONFLICT(asset_id, keyword_id) DO UPDATE SET op = excluded.op, \
         updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
        params![asset, keyword, op.as_str()],
    )?;
    Ok(())
}

fn current_analysis(
    connection: &Connection,
    asset: &str,
) -> Result<Option<(CurrentAnalysis, String, Vec<String>)>, DbError> {
    let row: Option<(String, String, String, String, String, String)> = connection
        .query_row(
            "SELECT id, model_identity, prompt_version, completed_at, description, \
             categories_json FROM analyses WHERE asset_id = ?1 \
             ORDER BY completed_at DESC, rowid DESC LIMIT 1",
            [asset],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            },
        )
        .optional()?;
    let Some((id, model_identity, prompt_version, completed_at, description, categories)) = row
    else {
        return Ok(None);
    };
    let categories: Vec<String> = serde_json::from_str(&categories)
        .map_err(|_| DbError::InvalidStoredValue("analyses.categories_json"))?;
    Ok(Some((
        CurrentAnalysis {
            id,
            model_identity,
            prompt_version,
            completed_at,
        },
        description,
        categories,
    )))
}

/// The normalized tags of an asset's current analysis, without plugin tags.
pub(crate) fn current_analysis_tags(
    connection: &Connection,
    asset: &str,
) -> Result<Vec<String>, DbError> {
    let mut statement = connection.prepare(
        "SELECT k.normalized FROM analysis_tags t JOIN keywords k ON k.id = t.keyword_id \
         WHERE t.analysis_id = (SELECT id FROM analyses WHERE asset_id = ?1 \
                                ORDER BY completed_at DESC, rowid DESC LIMIT 1) \
         ORDER BY t.position",
    )?;
    let tags = statement
        .query_map([asset], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    Ok(tags)
}

/// Every stored layer of one asset, plus its current analysis.
pub(crate) fn load_layers(
    connection: &Connection,
    asset: &str,
) -> Result<(AnnotationLayers, Option<CurrentAnalysis>), DbError> {
    let mut layers = AnnotationLayers::default();
    let mut lightroom = connection.prepare(
        "SELECT k.normalized, lk.display FROM location_keywords lk \
         JOIN file_locations l ON l.id = lk.location_id \
         JOIN keywords k ON k.id = lk.keyword_id \
         WHERE l.asset_id = ?1 AND l.availability != 'missing' \
         ORDER BY k.normalized, lk.display",
    )?;
    for row in lightroom.query_map([asset], |row| {
        Ok(LightroomKeyword {
            normalized: row.get(0)?,
            display: row.get(1)?,
        })
    })? {
        let keyword = row?;
        if layers
            .lightroom
            .last()
            .is_none_or(|last| last.normalized != keyword.normalized)
        {
            layers.lightroom.push(keyword);
        }
    }
    let analysis = match current_analysis(connection, asset)? {
        Some((current, description, categories)) => {
            layers.ai_description = Some(description);
            layers.ai_categories = categories;
            let mut tags = connection.prepare(
                "SELECT k.normalized FROM analysis_tags t JOIN keywords k ON k.id = t.keyword_id \
                 WHERE t.analysis_id = ?1 ORDER BY t.position",
            )?;
            let model_tags: Vec<String> = tags
                .query_map([&current.id], |row| row.get(0))?
                .collect::<Result<_, _>>()?;
            let plugin_tags = crate::plugins::plugin_tags(connection, asset, &model_tags)?;
            // While the vision packs are on, an image they have looked at
            // takes its tags from them; the description model keeps its
            // description and categories (ADR 0029). Its tags still trigger
            // plugins.
            if !crate::vision::scene_pack_tags_asset(connection, asset)? {
                layers.ai_tags = model_tags;
            }
            for tag in plugin_tags {
                if !layers.ai_tags.contains(&tag) {
                    layers.ai_tags.push(tag);
                }
            }
            Some(current)
        }
        None => None,
    };
    // Scene-pack tags need no analysis: they come from the image embedding.
    for tag in crate::vision::scene_tags_for(connection, asset)? {
        if !layers.ai_tags.iter().any(|existing| existing == tag) {
            layers.ai_tags.push(tag.to_owned());
        }
    }
    for tag in crate::animals::animal_tags_for(connection, asset)? {
        if !layers.ai_tags.contains(&tag) {
            layers.ai_tags.push(tag);
        }
    }
    layers.description_override = connection
        .query_row(
            "SELECT description FROM asset_description_overrides WHERE asset_id = ?1",
            [asset],
            |row| row.get(0),
        )
        .optional()?;
    let mut tag_edits = connection.prepare(
        "SELECT k.normalized, e.op FROM asset_tag_edits e \
         JOIN keywords k ON k.id = e.keyword_id WHERE e.asset_id = ?1",
    )?;
    for row in tag_edits.query_map([asset], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })? {
        let (keyword, op) = row?;
        let op =
            EditOp::from_stored(&op).ok_or(DbError::InvalidStoredValue("asset_tag_edits.op"))?;
        layers.tag_edits.insert(keyword, op);
    }
    let mut category_edits =
        connection.prepare("SELECT category, op FROM asset_category_edits WHERE asset_id = ?1")?;
    for row in category_edits.query_map([asset], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })? {
        let (category, op) = row?;
        let op = EditOp::from_stored(&op)
            .ok_or(DbError::InvalidStoredValue("asset_category_edits.op"))?;
        layers.category_edits.insert(category, op);
    }
    Ok((layers, analysis))
}

pub(crate) fn load_vocabulary(connection: &Connection) -> Result<Vocabulary, DbError> {
    let mut statement = connection.prepare(
        "SELECT r.kind, s.normalized, t.normalized FROM vocabulary_rules r \
         JOIN keywords s ON s.id = r.source_keyword_id \
         LEFT JOIN keywords t ON t.id = r.target_keyword_id ORDER BY r.rowid",
    )?;
    let rules = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })?
        .map(|row| {
            let (kind, source, target) = row?;
            Ok(VocabularyRule {
                kind: RuleKind::from_stored(&kind)
                    .ok_or(DbError::InvalidStoredValue("vocabulary_rules.kind"))?,
                source,
                target,
            })
        })
        .collect::<Result<Vec<_>, DbError>>()?;
    Vocabulary::new(rules).map_err(|_| DbError::InvalidStoredValue("vocabulary_rules"))
}

/// Retained file names and folders, one per line, for search.
fn location_text(connection: &Connection, asset: &str) -> Result<(String, String), DbError> {
    let mut statement = connection.prepare(
        "SELECT relative_display_path FROM file_locations \
         WHERE asset_id = ?1 AND availability != 'missing' ORDER BY relative_display_path",
    )?;
    let mut paths = statement
        .query_map([asset], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    if paths.is_empty() {
        let orphan: Option<String> = connection.query_row(
            "SELECT orphan_display_path FROM content_assets WHERE id = ?1",
            [asset],
            |row| row.get(0),
        )?;
        if let Some(path) = orphan {
            paths.push(path);
        }
    }
    let mut names = Vec::with_capacity(paths.len());
    let mut folders = Vec::with_capacity(paths.len());
    for path in &paths {
        match path.rfind(['/', '\\']) {
            Some(split) => {
                folders.push(&path[..split]);
                names.push(&path[split + 1..]);
            }
            None => names.push(path.as_str()),
        }
    }
    Ok((names.join("\n"), folders.join("\n")))
}

/// Rebuild the derived keyword, category, and search rows of one asset.
pub(crate) fn write_projection(
    connection: &Connection,
    asset: &str,
    vocabulary: &Vocabulary,
) -> Result<Projection, DbError> {
    let (layers, _) = load_layers(connection, asset)?;
    let projection = project(&layers, vocabulary);
    connection.execute("DELETE FROM asset_keywords WHERE asset_id = ?1", [asset])?;
    for tag in &projection.tags {
        let keyword = keyword_id(connection, &tag.normalized, &tag.display)?;
        for origin in &tag.origins {
            connection.execute(
                "INSERT INTO asset_keywords(asset_id, keyword_id, origin, display) \
                 VALUES (?1, ?2, ?3, ?4)",
                params![asset, keyword, origin.as_str(), tag.display],
            )?;
        }
    }
    connection.execute("DELETE FROM asset_categories WHERE asset_id = ?1", [asset])?;
    for category in &projection.categories {
        connection.execute(
            "INSERT INTO asset_categories(asset_id, category) VALUES (?1, ?2)",
            params![asset, category],
        )?;
    }
    let (filename, folder) = location_text(connection, asset)?;
    let tags = projection
        .tags
        .iter()
        .map(|tag| tag.display.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    write_search_document(
        connection,
        asset,
        &SearchDocument {
            description: projection.description.as_deref().unwrap_or(""),
            tags: &tags,
            categories: &projection.categories.join(" "),
            filename: &filename,
            folder: &folder,
        },
    )?;
    Ok(projection)
}

/// Rebuild one asset's projection with the current vocabulary.
pub(crate) fn refresh(connection: &Connection, asset: &str) -> Result<Projection, DbError> {
    let vocabulary = load_vocabulary(connection)?;
    write_projection(connection, asset, &vocabulary)
}

#[cfg(test)]
mod tests {
    use crate::test_support::{analyze, analyze_with, key, register, strings};
    use crate::{Database, DbError, TagEdits};

    /// `normalized:origin` for each projected keyword, sorted.
    fn keywords(db: &Database, asset: uuid::Uuid) -> Vec<String> {
        let mut statement = db
            .connection
            .prepare(
                "SELECT k.normalized || ':' || a.origin FROM asset_keywords a \
                 JOIN keywords k ON k.id = a.keyword_id WHERE a.asset_id = ?1 \
                 ORDER BY k.normalized, a.origin",
            )
            .unwrap();
        statement
            .query_map([asset.to_string()], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn analysis<'a>(tags: &'a [String], categories: &'a [String]) -> crate::NewAnalysis<'a> {
        crate::NewAnalysis {
            model_identity: "m",
            prompt_version: "p",
            preview_sha256: None,
            description: "d",
            tags,
            categories,
            duration_ms: 1,
        }
    }

    #[test]
    fn migration_creates_the_annotation_tables() {
        let db = Database::open_in_memory_for_tests();
        let tables: i64 = db
            .connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name IN \
                 ('keywords', 'analyses', 'asset_tag_edits', 'vocabulary_rules', \
                  'asset_keywords', 'projection_dirty', 'bulk_edit_prior_rows')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(tables, 7);
    }

    #[test]
    fn a_recorded_analysis_is_projected_and_searchable() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let asset = register(&mut db, source, "2026/trip/IMG_1.CR3", 1, 0);
        analyze(
            &mut db,
            asset,
            &["Dog", "green_grass", "dog"],
            &["animals", "nature"],
        );
        assert_eq!(
            keywords(&db, asset),
            ["dog:loupe_ai", "green grass:loupe_ai"]
        );
        assert_eq!(db.search_assets("grass", None, 10).unwrap().len(), 1);
        assert_eq!(db.search_assets("animals", None, 10).unwrap().len(), 1);
        assert_eq!(db.search_assets("trip", None, 10).unwrap().len(), 1);
        assert_eq!(db.search_assets("IMG_1", None, 10).unwrap().len(), 1);
    }

    #[test]
    fn registration_projects_file_names_before_any_analysis() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        register(&mut db, source, "iceland/DSC_0042.ARW", 1, 0);
        assert_eq!(db.search_assets("iceland", None, 10).unwrap().len(), 1);
        assert_eq!(db.search_assets("DSC_0042", None, 10).unwrap().len(), 1);
    }

    #[test]
    fn reanalysis_replaces_the_ai_layer_and_the_newest_model_is_current() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let asset = register(&mut db, source, "a.cr3", 1, 0);
        analyze(&mut db, asset, &["dog", "grass"], &["animals"]);
        analyze(&mut db, asset, &["dog", "meadow"], &["animals"]);
        assert_eq!(keywords(&db, asset), ["dog:loupe_ai", "meadow:loupe_ai"]);
        analyze_with(&mut db, asset, "custom-gguf", &["cat"], &["animals"]);
        assert_eq!(keywords(&db, asset), ["cat:loupe_ai"]);
        let analyses: i64 = db
            .connection
            .query_row("SELECT COUNT(*) FROM analyses", [], |row| row.get(0))
            .unwrap();
        assert_eq!(analyses, 2);
    }

    #[test]
    fn analyses_reject_unknown_assets_and_categories() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let asset = register(&mut db, source, "a.cr3", 1, 0);
        let tags = vec!["dog".to_owned()];
        let unknown = vec!["pets".to_owned()];
        assert!(matches!(
            db.record_analysis(uuid::Uuid::new_v4(), &analysis(&tags, &[])),
            Err(DbError::UnknownAsset)
        ));
        assert!(matches!(
            db.record_analysis(asset, &analysis(&tags, &unknown)),
            Err(DbError::Annotation(_))
        ));
    }

    fn categories(db: &Database, asset: uuid::Uuid) -> Vec<String> {
        let mut statement = db
            .connection
            .prepare("SELECT category FROM asset_categories WHERE asset_id = ?1 ORDER BY category")
            .unwrap();
        statement
            .query_map([asset.to_string()], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn edits(add: &[&str], remove: &[&str], restore: &[&str]) -> TagEdits {
        TagEdits {
            add: strings(add),
            remove: strings(remove),
            restore: strings(restore),
        }
    }

    #[test]
    fn user_edits_survive_reanalysis_with_the_same_and_a_new_model() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let asset = register(&mut db, source, "a.cr3", 1, 0);
        analyze(&mut db, asset, &["dog", "grass"], &["animals"]);
        db.edit_asset_tags(asset, &edits(&["Rex"], &["grass"], &[]))
            .unwrap();
        db.set_description_override(asset, " My dog Rex. ").unwrap();
        db.edit_asset_categories(asset, &strings(&["animals", "people"]))
            .unwrap();
        for model in ["bonsai-27b-q1", "custom-gguf"] {
            analyze_with(
                &mut db,
                asset,
                model,
                &["dog", "grass", "ball"],
                &["animals"],
            );
            assert_eq!(
                keywords(&db, asset),
                ["ball:loupe_ai", "dog:loupe_ai", "rex:loupe_user"]
            );
            assert_eq!(categories(&db, asset), ["animals", "people"]);
            assert_eq!(db.search_assets("Rex", None, 10).unwrap().len(), 1);
            assert!(db.search_assets("grass", None, 10).unwrap().is_empty());
        }
    }

    #[test]
    fn restore_and_revert_return_to_the_ai_layer() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let asset = register(&mut db, source, "a.cr3", 1, 0);
        analyze(&mut db, asset, &["dog", "grass"], &["animals"]);
        db.edit_asset_tags(asset, &edits(&[], &["grass"], &[]))
            .unwrap();
        db.set_description_override(asset, "Edited.").unwrap();
        db.edit_asset_tags(asset, &edits(&[], &[], &["grass"]))
            .unwrap();
        db.revert_description(asset).unwrap();
        assert_eq!(keywords(&db, asset).len(), 2);
        assert_eq!(db.search_assets("grass", None, 10).unwrap().len(), 1);
        assert!(db.search_assets("Edited", None, 10).unwrap().is_empty());
    }

    #[test]
    fn duplicate_copies_share_edits() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let first = register(&mut db, source, "a.cr3", 1, 0);
        let copy = register(&mut db, source, "backup/a.cr3", 1, 0);
        assert_eq!(first, copy);
        db.edit_asset_tags(first, &edits(&["rex"], &[], &[]))
            .unwrap();
        assert_eq!(keywords(&db, copy), ["rex:loupe_user"]);
        let document: String = db
            .connection
            .query_row(
                "SELECT folder FROM search_documents WHERE asset_id = ?1",
                [first.to_string()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(document, "backup");
    }

    #[test]
    fn invalid_edits_change_nothing() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let asset = register(&mut db, source, "a.cr3", 1, 0);
        analyze(&mut db, asset, &["dog"], &["animals"]);
        assert!(matches!(
            db.edit_asset_categories(asset, &[]),
            Err(DbError::Annotation(_))
        ));
        assert!(matches!(
            db.edit_asset_tags(asset, &edits(&["  "], &[], &[])),
            Err(DbError::Annotation(_))
        ));
        assert!(matches!(
            db.set_description_override(uuid::Uuid::new_v4(), "x"),
            Err(DbError::UnknownAsset)
        ));
        assert_eq!(categories(&db, asset), ["animals"]);
    }
}
