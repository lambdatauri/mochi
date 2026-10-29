use mochi_core::annotations::normalize_tags;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use uuid::Uuid;

use crate::browse::{AssetCursor, AssetPage};
use crate::{Database, DbError, PooledReader};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GroupSummary {
    pub id: Uuid,
    pub name: String,
    pub name_key: String,
    pub member_count: u64,
    pub cover_asset_id: Option<Uuid>,
    pub manual_tags: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InheritedTag {
    pub keyword: String,
    pub member_count: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GroupDetail {
    pub id: Uuid,
    pub name: String,
    pub created_at: String,
    pub updated_at: String,
    pub member_count: u64,
    pub manual_tags: Vec<String>,
    pub inherited_tags: Vec<InheritedTag>,
}

fn name_key(name: &str) -> Result<(String, String), DbError> {
    let name = name.trim();
    if !(1..=120).contains(&name.chars().count()) {
        return Err(DbError::InvalidGroupName);
    }
    // Names compare case-insensitively with whitespace runs collapsed.
    let key = name
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    Ok((name.to_owned(), key))
}

fn ensure_group(connection: &Connection, id: Uuid) -> Result<(), DbError> {
    if connection
        .query_row(
            "SELECT 1 FROM asset_groups WHERE id = ?1",
            [id.to_string()],
            |_| Ok(()),
        )
        .optional()?
        .is_none()
    {
        return Err(DbError::UnknownGroup);
    }
    Ok(())
}

fn add_members(transaction: &Transaction<'_>, group: Uuid, ids: &[Uuid]) -> Result<(), DbError> {
    for id in ids {
        if transaction
            .query_row(
                "SELECT 1 FROM content_assets WHERE id = ?1",
                [id.to_string()],
                |_| Ok(()),
            )
            .optional()?
            .is_none()
        {
            return Err(DbError::UnknownAsset);
        }
        transaction.execute(
            "INSERT OR IGNORE INTO asset_group_members(group_id, asset_id) VALUES (?1, ?2)",
            params![group.to_string(), id.to_string()],
        )?;
    }
    Ok(())
}

fn set_tags(transaction: &Transaction<'_>, group: Uuid, tags: &[String]) -> Result<(), DbError> {
    let tags = normalize_tags(tags)?;
    transaction.execute(
        "DELETE FROM asset_group_tags WHERE group_id = ?1",
        [group.to_string()],
    )?;
    for tag in tags {
        let keyword = crate::annotations::keyword_id(transaction, &tag, &tag)?;
        transaction.execute(
            "INSERT INTO asset_group_tags(group_id, keyword_id) VALUES (?1, ?2)",
            params![group.to_string(), keyword],
        )?;
    }
    Ok(())
}

impl Database {
    pub fn create_group(
        &mut self,
        name: &str,
        asset_ids: &[Uuid],
        tags: &[String],
    ) -> Result<Uuid, DbError> {
        let (name, key) = name_key(name)?;
        let transaction = self.connection.transaction()?;
        if transaction
            .query_row(
                "SELECT 1 FROM asset_groups WHERE name_key = ?1",
                [&key],
                |_| Ok(()),
            )
            .optional()?
            .is_some()
        {
            return Err(DbError::GroupNameTaken);
        }
        let id = Uuid::new_v4();
        transaction.execute(
            "INSERT INTO asset_groups(id, name, name_key) VALUES (?1, ?2, ?3)",
            params![id.to_string(), name, key],
        )?;
        add_members(&transaction, id, asset_ids)?;
        set_tags(&transaction, id, tags)?;
        transaction.commit()?;
        Ok(id)
    }

    pub fn rename_group(&mut self, id: Uuid, name: &str) -> Result<(), DbError> {
        let (name, key) = name_key(name)?;
        let transaction = self.connection.transaction()?;
        ensure_group(&transaction, id)?;
        if transaction
            .query_row(
                "SELECT 1 FROM asset_groups WHERE name_key = ?1 AND id != ?2",
                params![key, id.to_string()],
                |_| Ok(()),
            )
            .optional()?
            .is_some()
        {
            return Err(DbError::GroupNameTaken);
        }
        transaction.execute("UPDATE asset_groups SET name = ?2, name_key = ?3, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ?1", params![id.to_string(), name, key])?;
        transaction.commit()?;
        Ok(())
    }

    pub fn delete_group(&mut self, id: Uuid) -> Result<(), DbError> {
        if self
            .connection
            .execute("DELETE FROM asset_groups WHERE id = ?1", [id.to_string()])?
            == 0
        {
            return Err(DbError::UnknownGroup);
        }
        Ok(())
    }

    pub fn add_to_group(&mut self, id: Uuid, asset_ids: &[Uuid]) -> Result<(), DbError> {
        let transaction = self.connection.transaction()?;
        ensure_group(&transaction, id)?;
        add_members(&transaction, id, asset_ids)?;
        transaction.execute("UPDATE asset_groups SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ?1", [id.to_string()])?;
        transaction.commit()?;
        Ok(())
    }

    pub fn remove_from_group(&mut self, id: Uuid, asset_ids: &[Uuid]) -> Result<(), DbError> {
        let transaction = self.connection.transaction()?;
        ensure_group(&transaction, id)?;
        for asset in asset_ids {
            transaction.execute(
                "DELETE FROM asset_group_members WHERE group_id = ?1 AND asset_id = ?2",
                params![id.to_string(), asset.to_string()],
            )?;
        }
        transaction.execute("UPDATE asset_groups SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ?1", [id.to_string()])?;
        transaction.commit()?;
        Ok(())
    }

    pub fn set_group_tags(&mut self, id: Uuid, tags: &[String]) -> Result<(), DbError> {
        let transaction = self.connection.transaction()?;
        ensure_group(&transaction, id)?;
        set_tags(&transaction, id, tags)?;
        transaction.execute("UPDATE asset_groups SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ?1", [id.to_string()])?;
        transaction.commit()?;
        Ok(())
    }
}

fn manual_tags(connection: &Connection, id: Uuid) -> Result<Vec<String>, DbError> {
    Ok(connection.prepare("SELECT k.display FROM asset_group_tags t JOIN keywords k ON k.id = t.keyword_id WHERE t.group_id = ?1 ORDER BY k.normalized")?.query_map([id.to_string()], |r| r.get(0))?.collect::<Result<_, _>>()?)
}

pub(crate) fn list_groups(
    connection: &Connection,
    after: Option<(&str, Uuid)>,
    limit: u32,
) -> Result<Vec<GroupSummary>, DbError> {
    let (key, id) = after.map_or((String::new(), String::new()), |(key, id)| {
        (key.to_owned(), id.to_string())
    });
    let mut statement = connection.prepare("SELECT g.id, g.name, g.name_key, (SELECT COUNT(*) FROM asset_group_members m WHERE m.group_id = g.id), (SELECT m.asset_id FROM asset_group_members m LEFT JOIN previews p ON p.asset_id = m.asset_id AND p.status = 'ready' AND p.generator_version = ?4 WHERE m.group_id = g.id ORDER BY (p.asset_id IS NOT NULL) DESC, m.added_at DESC, m.asset_id DESC LIMIT 1) FROM asset_groups g WHERE (g.name_key, g.id) > (?1, ?2) ORDER BY g.name_key, g.id LIMIT ?3")?;
    let rows: Vec<(String, String, String, i64, Option<String>)> = statement
        .query_map(
            params![
                key,
                id,
                i64::from(limit.clamp(1, 200)),
                mochi_core::preview::PREVIEW_GENERATOR_VERSION
            ],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )?
        .collect::<Result<_, _>>()?;
    rows.into_iter()
        .map(|(id, name, name_key, count, cover)| {
            let id = Uuid::parse_str(&id)?;
            Ok(GroupSummary {
                id,
                name,
                name_key,
                member_count: count as u64,
                cover_asset_id: cover.map(|v| Uuid::parse_str(&v)).transpose()?,
                manual_tags: manual_tags(connection, id)?,
            })
        })
        .collect()
}

pub(crate) fn group_detail(connection: &Connection, id: Uuid) -> Result<GroupDetail, DbError> {
    let (name,created_at,updated_at,count): (String,String,String,i64) = connection.query_row("SELECT name, created_at, updated_at, (SELECT COUNT(*) FROM asset_group_members WHERE group_id = ?1) FROM asset_groups WHERE id = ?1", [id.to_string()], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?.ok_or(DbError::UnknownGroup)?;
    let inherited_tags = connection.prepare("SELECT k.display, COUNT(DISTINCT m.asset_id) FROM asset_group_members m JOIN asset_keywords ak ON ak.asset_id = m.asset_id JOIN keywords k ON k.id = ak.keyword_id WHERE m.group_id = ?1 AND NOT EXISTS (SELECT 1 FROM asset_group_tags gt WHERE gt.group_id = m.group_id AND gt.keyword_id = ak.keyword_id) AND NOT EXISTS (SELECT 1 FROM vocabulary_rules vr WHERE vr.source_keyword_id = ak.keyword_id AND vr.kind IN ('hide','block')) GROUP BY ak.keyword_id ORDER BY COUNT(DISTINCT m.asset_id) DESC, k.normalized")?.query_map([id.to_string()], |r| Ok(InheritedTag { keyword: r.get(0)?, member_count: r.get::<_,i64>(1)? as u64 }))?.collect::<Result<Vec<_>,_>>()?;
    Ok(GroupDetail {
        id,
        name,
        created_at,
        updated_at,
        member_count: count as u64,
        manual_tags: manual_tags(connection, id)?,
        inherited_tags,
    })
}

impl PooledReader {
    pub fn list_groups(
        &self,
        after: Option<(&str, Uuid)>,
        limit: u32,
    ) -> Result<Vec<GroupSummary>, DbError> {
        list_groups(self, after, limit)
    }
    pub fn group_detail(&self, id: Uuid) -> Result<GroupDetail, DbError> {
        group_detail(self, id)
    }
    pub fn list_group_assets(
        &self,
        id: Uuid,
        after: Option<&AssetCursor>,
        limit: u32,
    ) -> Result<AssetPage, DbError> {
        ensure_group(self, id)?;
        let filter = crate::LibraryFilter {
            group_id: Some(id),
            ..Default::default()
        };
        crate::filter::filtered_asset_page(self, &filter, after, limit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{analyze, key, register};

    #[test]
    fn groups_are_atomic_unique_and_count_logical_assets() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let asset = register(&mut db, source, "a.raw", 1, 0);
        assert_eq!(asset, register(&mut db, source, "copy.raw", 1, 0));
        assert!(matches!(
            db.create_group("No", &[Uuid::new_v4()], &[]),
            Err(DbError::UnknownAsset)
        ));
        assert!(list_groups(&db.connection, None, 10).unwrap().is_empty());
        let group = db
            .create_group("  Picks  ", &[asset, asset], &[" Portrait ".into()])
            .unwrap();
        assert!(matches!(
            db.create_group("pICKS", &[], &[]),
            Err(DbError::GroupNameTaken)
        ));
        db.create_group("Río  Negro", &[], &[]).unwrap();
        assert!(matches!(
            db.create_group("RÍO NEGRO", &[], &[]),
            Err(DbError::GroupNameTaken)
        ));
        assert_eq!(group_detail(&db.connection, group).unwrap().member_count, 1);
        assert_eq!(
            group_detail(&db.connection, group).unwrap().manual_tags,
            vec!["portrait"]
        );
        db.rename_group(group, "New").unwrap();
        db.remove_from_group(group, &[asset]).unwrap();
        assert_eq!(group_detail(&db.connection, group).unwrap().member_count, 0);
        db.add_to_group(group, &[asset]).unwrap();
        assert_eq!(
            list_groups(&db.connection, None, 10).unwrap()[0].name,
            "New"
        );
        db.delete_group(group).unwrap();
        assert!(matches!(
            group_detail(&db.connection, group),
            Err(DbError::UnknownGroup)
        ));
    }

    #[test]
    fn inherited_tags_count_distinct_members_and_exclude_manual_and_hidden() {
        let mut db = Database::open_in_memory_for_tests();
        let source = db.add_source(&key("/photos"), "/photos").unwrap();
        let a = register(&mut db, source, "a.raw", 1, 0);
        let b = register(&mut db, source, "b.raw", 2, 0);
        analyze(&mut db, a, &["dog", "shared", "hidden"], &[]);
        analyze(&mut db, b, &["dog", "hidden"], &[]);
        let group = db.create_group("G", &[a, b], &["Shared".into()]).unwrap();
        let hidden: String = db
            .connection
            .query_row(
                "SELECT id FROM keywords WHERE normalized = 'hidden'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        db.connection
            .execute(
                "INSERT INTO vocabulary_rules(id,kind,source_keyword_id) VALUES (?1,'hide',?2)",
                params![Uuid::new_v4().to_string(), hidden],
            )
            .unwrap();
        let tags = group_detail(&db.connection, group).unwrap().inherited_tags;
        assert_eq!(
            tags,
            vec![InheritedTag {
                keyword: "dog".into(),
                member_count: 2
            }]
        );
    }
}
