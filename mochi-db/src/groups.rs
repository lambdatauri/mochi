use mochi_core::PathKey;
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

/// One copy of an image: a folder and the file's path inside it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HandoffLocation {
    pub source_root: PathKey,
    pub relative_path: PathKey,
}

/// A group member and its copies, most preferred first.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HandoffAsset {
    pub asset_id: Uuid,
    pub locations: Vec<HandoffLocation>,
}

/// One group in the list the Lightroom Classic plug-in offers (ADR 0030).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GroupIndexEntry {
    pub id: Uuid,
    pub name: String,
    /// Members with at least one known copy, online or not.
    pub assets: Vec<HandoffAsset>,
}

/// What a group can hand to an external editor by reference (ADR 0030).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GroupHandoff {
    pub name: String,
    pub available: Vec<HandoffAsset>,
    /// Members whose retained copies are all in offline folders.
    pub offline: u64,
    /// Members with no retained copy at all (orphaned images).
    pub missing: u64,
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

/// Copies are ordered by folder and path, so repeated handoffs prefer the
/// same file and never make an editor add a second copy of an image.
pub(crate) fn group_handoff(connection: &Connection, id: Uuid) -> Result<GroupHandoff, DbError> {
    let name: String = connection
        .query_row(
            "SELECT name FROM asset_groups WHERE id = ?1",
            [id.to_string()],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(DbError::UnknownGroup)?;
    let mut statement = connection.prepare(
        "SELECT m.asset_id, l.availability = 'online' AND s.availability = 'online', \
         s.path_key, l.relative_path_key \
         FROM asset_group_members m \
         LEFT JOIN file_locations l ON l.asset_id = m.asset_id AND l.availability != 'missing' \
         LEFT JOIN library_sources s ON s.id = l.source_id \
         WHERE m.group_id = ?1 \
         ORDER BY m.added_at, m.asset_id, s.display_path, l.relative_display_path",
    )?;
    let rows: Vec<HandoffRow> = statement
        .query_map([id.to_string()], handoff_row)?
        .collect::<Result<_, _>>()?;
    handoff_from_rows(name, &rows)
}

/// An image, whether its copy is readable (`None` without a retained copy),
/// and that copy's folder and relative path.
type HandoffRow = (String, Option<bool>, Option<Vec<u8>>, Option<Vec<u8>>);

fn handoff_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<HandoffRow> {
    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
}

/// Rows grouped by image, in order, with each image's readable copies.
fn handoff_from_rows(name: String, rows: &[HandoffRow]) -> Result<GroupHandoff, DbError> {
    let mut handoff = GroupHandoff {
        name,
        available: Vec::new(),
        offline: 0,
        missing: 0,
    };
    let mut index = 0;
    while index < rows.len() {
        let asset = &rows[index].0;
        let end = rows[index..]
            .iter()
            .position(|row| &row.0 != asset)
            .map_or(rows.len(), |offset| index + offset);
        let copies = &rows[index..end];
        let locations: Vec<HandoffLocation> = copies
            .iter()
            .filter_map(
                |(_, readable, root, relative)| match (readable, root, relative) {
                    (Some(true), Some(root), Some(relative)) => Some(HandoffLocation {
                        source_root: PathKey::from_bytes(root.clone()),
                        relative_path: PathKey::from_bytes(relative.clone()),
                    }),
                    _ => None,
                },
            )
            .collect();
        if !locations.is_empty() {
            handoff.available.push(HandoffAsset {
                asset_id: Uuid::parse_str(asset)?,
                locations,
            });
        } else if copies.iter().any(|row| row.1.is_some()) {
            handoff.offline += 1;
        } else {
            handoff.missing += 1;
        }
        index = end;
    }
    Ok(handoff)
}

/// Images chosen in the library, in the order given and without repeats,
/// handed off under `name` like a group. Copies are ordered as in
/// `group_handoff`. Unknown images are skipped.
pub(crate) fn assets_handoff(
    connection: &Connection,
    ids: &[Uuid],
    name: &str,
) -> Result<GroupHandoff, DbError> {
    let mut statement = connection.prepare_cached(
        "SELECT a.id, l.availability = 'online' AND s.availability = 'online', \
         s.path_key, l.relative_path_key \
         FROM content_assets a \
         LEFT JOIN file_locations l ON l.asset_id = a.id AND l.availability != 'missing' \
         LEFT JOIN library_sources s ON s.id = l.source_id \
         WHERE a.id = ?1 \
         ORDER BY s.display_path, l.relative_display_path",
    )?;
    let mut seen = std::collections::HashSet::new();
    let mut rows: Vec<HandoffRow> = Vec::new();
    for id in ids {
        if !seen.insert(*id) {
            continue;
        }
        for row in statement.query_map([id.to_string()], handoff_row)? {
            rows.push(row?);
        }
    }
    handoff_from_rows(name.to_owned(), &rows)
}

/// Every group with a member that has a known copy, by name, with all of
/// those copies whether their folders are online or not. Copies are in the
/// same order as `group_handoff`, so either way the same file is preferred.
pub(crate) fn group_index(connection: &Connection) -> Result<Vec<GroupIndexEntry>, DbError> {
    let mut statement = connection.prepare(
        "SELECT g.id, g.name, m.asset_id, s.path_key, l.relative_path_key \
         FROM asset_groups g \
         JOIN asset_group_members m ON m.group_id = g.id \
         JOIN file_locations l ON l.asset_id = m.asset_id AND l.availability != 'missing' \
         JOIN library_sources s ON s.id = l.source_id \
         ORDER BY g.name_key, g.id, m.added_at, m.asset_id, s.display_path, \
         l.relative_display_path",
    )?;
    let rows = statement.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, Vec<u8>>(3)?,
            r.get::<_, Vec<u8>>(4)?,
        ))
    })?;
    let mut groups: Vec<GroupIndexEntry> = Vec::new();
    for row in rows {
        let (group, name, asset, root, relative) = row?;
        let group = Uuid::parse_str(&group)?;
        let asset = Uuid::parse_str(&asset)?;
        if groups.last().is_none_or(|last| last.id != group) {
            groups.push(GroupIndexEntry {
                id: group,
                name,
                assets: Vec::new(),
            });
        }
        let assets = &mut groups.last_mut().expect("pushed above").assets;
        if assets.last().is_none_or(|last| last.asset_id != asset) {
            assets.push(HandoffAsset {
                asset_id: asset,
                locations: Vec::new(),
            });
        }
        assets
            .last_mut()
            .expect("pushed above")
            .locations
            .push(HandoffLocation {
                source_root: PathKey::from_bytes(root),
                relative_path: PathKey::from_bytes(relative),
            });
    }
    Ok(groups)
}

impl PooledReader {
    pub fn group_index(&self) -> Result<Vec<GroupIndexEntry>, DbError> {
        group_index(self)
    }
    pub fn group_handoff(&self, id: Uuid) -> Result<GroupHandoff, DbError> {
        group_handoff(self, id)
    }
    pub fn assets_handoff(&self, ids: &[Uuid], name: &str) -> Result<GroupHandoff, DbError> {
        assets_handoff(self, ids, name)
    }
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
    fn handoff_lists_readable_copies_in_a_stable_order_and_counts_the_rest() {
        let mut db = Database::open_in_memory_for_tests();
        let backup = db.add_source(&key("/backup"), "/backup").unwrap();
        let photos = db.add_source(&key("/photos"), "/photos").unwrap();
        let away = db.add_source(&key("/away"), "/away").unwrap();
        let copied = register(&mut db, photos, "b.cr3", 1, 0);
        register(&mut db, backup, "b.cr3", 1, 0);
        register(&mut db, photos, "a/b.cr3", 1, 0);
        let mixed = register(&mut db, away, "m.cr3", 2, 0);
        register(&mut db, photos, "m.cr3", 2, 0);
        let offline = register(&mut db, away, "o.cr3", 3, 0);
        let orphan = register(&mut db, photos, "gone.cr3", 4, 0);
        db.connection
            .execute(
                "UPDATE file_locations SET availability = 'missing' \
                 WHERE relative_display_path = 'gone.cr3'",
                [],
            )
            .unwrap();
        db.mark_source_unreachable(away).unwrap();
        let group = db
            .create_group("Trip", &[copied, mixed, offline, orphan], &[])
            .unwrap();

        let handoff = group_handoff(&db.connection, group).unwrap();
        assert_eq!(handoff.name, "Trip");
        assert_eq!((handoff.offline, handoff.missing), (1, 1));
        let paths: Vec<(Uuid, Vec<(String, String)>)> = handoff
            .available
            .iter()
            .map(|asset| {
                let text = |key: &PathKey| String::from_utf8(key.as_bytes().to_vec()).unwrap();
                (
                    asset.asset_id,
                    asset
                        .locations
                        .iter()
                        .map(|l| (text(&l.source_root), text(&l.relative_path)))
                        .collect(),
                )
            })
            .collect();
        let pair = |root: &str, path: &str| (root.to_owned(), path.to_owned());
        let mut expected = vec![
            (
                copied,
                vec![
                    pair("/backup", "b.cr3"),
                    pair("/photos", "a/b.cr3"),
                    pair("/photos", "b.cr3"),
                ],
            ),
            (mixed, vec![pair("/photos", "m.cr3")]),
        ];
        let mut actual = paths;
        expected.sort();
        actual.sort();
        assert_eq!(actual, expected);
        assert!(matches!(
            group_handoff(&db.connection, Uuid::new_v4()),
            Err(DbError::UnknownGroup)
        ));
        let empty = db.create_group("Empty", &[], &[]).unwrap();
        assert!(
            group_handoff(&db.connection, empty)
                .unwrap()
                .available
                .is_empty()
        );
    }

    #[test]
    fn chosen_images_hand_off_in_the_order_given_without_repeats() {
        let mut db = Database::open_in_memory_for_tests();
        let backup = db.add_source(&key("/backup"), "/backup").unwrap();
        let photos = db.add_source(&key("/photos"), "/photos").unwrap();
        let away = db.add_source(&key("/away"), "/away").unwrap();
        let first = register(&mut db, photos, "z.tif", 1, 0);
        register(&mut db, backup, "z.tif", 1, 0);
        let second = register(&mut db, photos, "a.cr3", 2, 0);
        let offline = register(&mut db, away, "o.cr3", 3, 0);
        let orphan = register(&mut db, photos, "gone.cr3", 4, 0);
        db.connection
            .execute(
                "UPDATE file_locations SET availability = 'missing' \
                 WHERE relative_display_path = 'gone.cr3'",
                [],
            )
            .unwrap();
        db.mark_source_unreachable(away).unwrap();

        let handoff = assets_handoff(
            &db.connection,
            &[first, offline, second, first, orphan, Uuid::new_v4()],
            "Opened from Mochi",
        )
        .unwrap();
        assert_eq!(handoff.name, "Opened from Mochi");
        assert_eq!((handoff.offline, handoff.missing), (1, 1));
        let order: Vec<Uuid> = handoff.available.iter().map(|a| a.asset_id).collect();
        assert_eq!(order, [first, second]);
        let roots: Vec<&[u8]> = handoff.available[0]
            .locations
            .iter()
            .map(|l| l.source_root.as_bytes())
            .collect();
        assert_eq!(roots, [b"/backup".as_slice(), b"/photos".as_slice()]);
    }

    #[test]
    fn group_index_lists_every_known_copy_of_every_group_by_name() {
        let mut db = Database::open_in_memory_for_tests();
        let photos = db.add_source(&key("/photos"), "/photos").unwrap();
        let away = db.add_source(&key("/away"), "/away").unwrap();
        let both = register(&mut db, photos, "b.cr3", 1, 0);
        register(&mut db, away, "b.cr3", 1, 0);
        let offline = register(&mut db, away, "o.cr3", 2, 0);
        let orphan = register(&mut db, photos, "gone.cr3", 3, 0);
        db.connection
            .execute(
                "UPDATE file_locations SET availability = 'missing' \
                 WHERE relative_display_path = 'gone.cr3'",
                [],
            )
            .unwrap();
        db.mark_source_unreachable(away).unwrap();
        let zebra = db.create_group("zebra", &[both], &[]).unwrap();
        let alps = db
            .create_group("Alps", &[offline, orphan, both], &[])
            .unwrap();
        db.create_group("Empty", &[], &[]).unwrap();
        db.create_group("Gone", &[orphan], &[]).unwrap();

        let text = |key: &PathKey| String::from_utf8(key.as_bytes().to_vec()).unwrap();
        type Summary = (Uuid, String, Vec<(Uuid, Vec<String>)>);
        let summary: Vec<Summary> = group_index(&db.connection)
            .unwrap()
            .into_iter()
            .map(|group| {
                let mut assets: Vec<(Uuid, Vec<String>)> = group
                    .assets
                    .iter()
                    .map(|asset| {
                        let paths = asset
                            .locations
                            .iter()
                            .map(|l| format!("{}/{}", text(&l.source_root), text(&l.relative_path)))
                            .collect();
                        (asset.asset_id, paths)
                    })
                    .collect();
                // Members added together share a time; their order is the
                // asset id, which the test does not control.
                assets.sort();
                (group.id, group.name, assets)
            })
            .collect();
        let both_copies = vec!["/away/b.cr3".to_owned(), "/photos/b.cr3".to_owned()];
        let mut alps_assets = vec![
            (offline, vec!["/away/o.cr3".to_owned()]),
            (both, both_copies.clone()),
        ];
        alps_assets.sort();
        // Groups by name, ignoring case; offline copies kept, missing ones
        // and groups with nothing to open left out.
        assert_eq!(
            summary,
            vec![
                (alps, "Alps".to_owned(), alps_assets),
                (zebra, "zebra".to_owned(), vec![(both, both_copies)]),
            ]
        );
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
