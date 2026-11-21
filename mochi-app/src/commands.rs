//! Library filter, group, keyword, and job commands (plan §2.4, ADR 0008).
//! Inputs are bounded and validated here; every rule about what they mean
//! lives in `mochi-db`.

use mochi_db::{
    ApertureBucket, AssetCursor, DbError, FocalBucket, IsoBucket, JobCursor, JobOrigin,
    LibraryFilter, MAX_KEYWORD_SUGGESTIONS,
};
use tauri::State;
use uuid::Uuid;

use crate::ipc::{
    AssetPageDto, CursorDto, GroupCursorDto, GroupDetailDto, GroupPageDto, JobCursorDto, JobDto,
    JobPageDto, JobStateDto, LibraryFacetsDto, LibraryFilterDto,
};
use crate::shell::{AppState, CommandResult, parse_id, read};

/// Longest search text accepted from the interface.
const MAX_QUERY_BYTES: usize = 512;
/// Most values accepted in one filter field.
const MAX_FILTER_VALUES: usize = 200;
/// Most assets named in one group request; larger sets use a filter scope.
const MAX_GROUP_ASSETS: usize = 10_000;
/// Most manual tags on one group.
const MAX_GROUP_TAGS: usize = 50;
const MAX_GROUP_PAGE: u32 = 200;
const MAX_JOB_PAGE: u32 = 200;

const INVALID_FILTER: &str = "invalid library filter";

fn bounded<T>(values: Vec<T>) -> CommandResult<Vec<T>> {
    if values.len() > MAX_FILTER_VALUES {
        return Err(INVALID_FILTER.to_owned());
    }
    Ok(values)
}

fn bucket<T: Copy>(
    ids: Vec<String>,
    all: &[T],
    id: fn(T) -> &'static str,
) -> CommandResult<Vec<T>> {
    bounded(ids)?
        .iter()
        .map(|wanted| {
            all.iter()
                .copied()
                .find(|value| id(*value) == wanted)
                .ok_or_else(|| INVALID_FILTER.to_owned())
        })
        .collect()
}

fn month(value: &str) -> Option<(i32, u32)> {
    let (year, month) = value.split_once('-')?;
    let month = month
        .parse()
        .ok()
        .filter(|month| (1..=12).contains(month))?;
    Some((year.parse().ok()?, month))
}

impl TryFrom<LibraryFilterDto> for LibraryFilter {
    type Error = String;

    fn try_from(filter: LibraryFilterDto) -> CommandResult<Self> {
        let query = filter
            .query
            .map(|query| query.trim().to_owned())
            .filter(|query| !query.is_empty());
        if query
            .as_ref()
            .is_some_and(|query| query.len() > MAX_QUERY_BYTES)
        {
            return Err(INVALID_FILTER.to_owned());
        }
        Ok(Self {
            kind: filter.kind.map(Into::into),
            include_orphaned: filter.include_orphaned,
            query,
            years: bounded(filter.years)?,
            months: bounded(filter.months)?
                .iter()
                .map(|value| month(value).ok_or_else(|| INVALID_FILTER.to_owned()))
                .collect::<CommandResult<_>>()?,
            camera_models: bounded(filter.camera_models)?,
            lenses: bounded(filter.lenses)?,
            iso: bucket(filter.iso, &IsoBucket::ALL, IsoBucket::id)?,
            apertures: bucket(filter.apertures, &ApertureBucket::ALL, ApertureBucket::id)?,
            focal_lengths: bucket(filter.focal_lengths, &FocalBucket::ALL, FocalBucket::id)?,
            keyword_ids: bounded(filter.keyword_ids)?,
            categories: bounded(filter.categories)?,
            group_id: filter.group_id.as_deref().map(parse_id).transpose()?,
        })
    }
}

pub(crate) fn asset_cursor(cursor: Option<CursorDto>) -> CommandResult<Option<AssetCursor>> {
    cursor
        .map(|cursor| {
            Ok(AssetCursor {
                discovered_at: cursor.discovered_at,
                taken_at: cursor.taken_at,
                asset_id: parse_id(&cursor.asset_id)?,
            })
        })
        .transpose()
}

pub(crate) fn asset_ids(ids: &[String]) -> CommandResult<Vec<Uuid>> {
    if ids.len() > MAX_GROUP_ASSETS {
        return Err("Too many images for one request.".to_owned());
    }
    ids.iter().map(|id| parse_id(id)).collect()
}

fn group_tags(tags: Vec<String>) -> CommandResult<Vec<String>> {
    if tags.len() > MAX_GROUP_TAGS {
        return Err(format!("A group can have at most {MAX_GROUP_TAGS} tags."));
    }
    Ok(tags)
}

/// Run a group write on the writer thread and turn domain errors into
/// messages the interface can show next to the field that caused them.
async fn write_group<T, F>(state: &State<'_, AppState>, command: F) -> CommandResult<T>
where
    T: Send + 'static,
    F: FnOnce(&mut mochi_db::Database) -> Result<T, DbError> + Send + 'static,
{
    match state.writer.call(command).await {
        Ok(Ok(value)) => {
            crate::lightroom::spawn_group_index_refresh(state);
            Ok(value)
        }
        Ok(Err(DbError::GroupNameTaken)) => {
            Err("A group with this name already exists.".to_owned())
        }
        Ok(Err(DbError::InvalidGroupName)) => {
            Err("Group names need between 1 and 120 characters.".to_owned())
        }
        Ok(Err(DbError::UnknownGroup)) => Err("This group no longer exists.".to_owned()),
        Ok(Err(DbError::UnknownAsset)) => {
            Err("Some images are no longer in the library.".to_owned())
        }
        Ok(Err(DbError::Annotation(_))) => Err("A tag is empty or too long.".to_owned()),
        Ok(Err(error)) => {
            tracing::warn!(%error, "group update failed");
            Err("The library could not be updated.".to_owned())
        }
        Err(_) => Err("The library could not be updated.".to_owned()),
    }
}

/// Browse the library with an optional filter. An empty filter lists every
/// visible image in discovery order.
#[tauri::command]
pub async fn list_assets(
    state: State<'_, AppState>,
    filter: Option<LibraryFilterDto>,
    after: Option<CursorDto>,
    limit: u32,
) -> CommandResult<AssetPageDto> {
    let filter = LibraryFilter::try_from(filter.unwrap_or_default())?;
    let after = asset_cursor(after)?;
    read(&state, move |reader| {
        reader
            .filtered_assets(&filter, after.as_ref(), limit)
            .map(Into::into)
    })
    .await
}

#[tauri::command]
pub async fn get_library_facets(
    state: State<'_, AppState>,
    filter: Option<LibraryFilterDto>,
) -> CommandResult<LibraryFacetsDto> {
    let filter = LibraryFilter::try_from(filter.unwrap_or_default())?;
    let index = state.facets.clone();
    tauri::async_runtime::spawn_blocking(move || {
        index.facets(&filter).map(Into::into).map_err(|error| {
            tracing::warn!(%error, "library facets failed");
            "could not read the library".to_owned()
        })
    })
    .await
    .map_err(|_| "the library read was interrupted".to_owned())?
}

#[tauri::command]
pub async fn list_keywords(
    state: State<'_, AppState>,
    prefix: String,
) -> CommandResult<Vec<String>> {
    if prefix.len() > MAX_QUERY_BYTES {
        return Err("invalid tag prefix".to_owned());
    }
    read(&state, move |reader| {
        reader.keywords_with_prefix(&prefix, MAX_KEYWORD_SUGGESTIONS)
    })
    .await
}

#[tauri::command]
pub async fn list_groups(
    state: State<'_, AppState>,
    after: Option<GroupCursorDto>,
    limit: u32,
) -> CommandResult<GroupPageDto> {
    let after = after
        .map(|cursor| Ok::<_, String>((cursor.name_key, parse_id(&cursor.id)?)))
        .transpose()?;
    let limit = limit.clamp(1, MAX_GROUP_PAGE);
    read(&state, move |reader| {
        let groups =
            reader.list_groups(after.as_ref().map(|(key, id)| (key.as_str(), *id)), limit)?;
        let next = (groups.len() == limit as usize)
            .then(|| groups.last())
            .flatten()
            .map(|last| GroupCursorDto {
                name_key: last.name_key.clone(),
                id: last.id.to_string(),
            });
        Ok(GroupPageDto {
            groups: groups.into_iter().map(Into::into).collect(),
            next,
        })
    })
    .await
}

#[tauri::command]
pub async fn get_group(
    state: State<'_, AppState>,
    id: String,
) -> CommandResult<Option<GroupDetailDto>> {
    let id = parse_id(&id)?;
    read(&state, move |reader| match reader.group_detail(id) {
        Ok(detail) => Ok(Some(detail.into())),
        Err(DbError::UnknownGroup) => Ok(None),
        Err(error) => Err(error),
    })
    .await
}

#[tauri::command]
pub async fn list_group_assets(
    state: State<'_, AppState>,
    id: String,
    after: Option<CursorDto>,
    limit: u32,
) -> CommandResult<AssetPageDto> {
    let id = parse_id(&id)?;
    let after = asset_cursor(after)?;
    read(&state, move |reader| {
        reader
            .list_group_assets(id, after.as_ref(), limit)
            .map(Into::into)
    })
    .await
}

/// Create a group from selected images. Returns the new group's id.
#[tauri::command]
pub async fn create_group(
    state: State<'_, AppState>,
    name: String,
    asset_ids: Vec<String>,
    tags: Vec<String>,
) -> CommandResult<String> {
    let ids = self::asset_ids(&asset_ids)?;
    let tags = group_tags(tags)?;
    write_group(&state, move |db| db.create_group(&name, &ids, &tags))
        .await
        .map(|id| id.to_string())
}

#[tauri::command]
pub async fn rename_group(
    state: State<'_, AppState>,
    id: String,
    name: String,
) -> CommandResult<()> {
    let id = parse_id(&id)?;
    write_group(&state, move |db| db.rename_group(id, &name)).await
}

#[tauri::command]
pub async fn delete_group(state: State<'_, AppState>, id: String) -> CommandResult<()> {
    let id = parse_id(&id)?;
    write_group(&state, move |db| db.delete_group(id)).await
}

#[tauri::command]
pub async fn add_to_group(
    state: State<'_, AppState>,
    id: String,
    asset_ids: Vec<String>,
) -> CommandResult<()> {
    let id = parse_id(&id)?;
    let ids = self::asset_ids(&asset_ids)?;
    write_group(&state, move |db| db.add_to_group(id, &ids)).await
}

#[tauri::command]
pub async fn remove_from_group(
    state: State<'_, AppState>,
    id: String,
    asset_ids: Vec<String>,
) -> CommandResult<()> {
    let id = parse_id(&id)?;
    let ids = self::asset_ids(&asset_ids)?;
    write_group(&state, move |db| db.remove_from_group(id, &ids)).await
}

#[tauri::command]
pub async fn set_group_tags(
    state: State<'_, AppState>,
    id: String,
    tags: Vec<String>,
) -> CommandResult<()> {
    let id = parse_id(&id)?;
    let tags = group_tags(tags)?;
    write_group(&state, move |db| db.set_group_tags(id, &tags)).await
}

/// Jobs in the given states, most recently updated first.
#[tauri::command]
pub async fn list_jobs(
    state: State<'_, AppState>,
    states: Vec<JobStateDto>,
    after: Option<JobCursorDto>,
    limit: u32,
) -> CommandResult<JobPageDto> {
    let states: Vec<_> = states.into_iter().map(Into::into).collect();
    let after = after
        .map(|cursor| {
            Ok::<_, String>(JobCursor {
                updated_at: cursor.updated_at,
                id: parse_id(&cursor.id)?,
            })
        })
        .transpose()?;
    let limit = limit.clamp(1, MAX_JOB_PAGE);
    read(&state, move |reader| {
        let rows = reader.list_jobs(&states, after.as_ref(), limit)?;
        let next = (rows.len() == limit as usize)
            .then(|| rows.last())
            .flatten()
            .map(|row| {
                let cursor = row.cursor();
                JobCursorDto {
                    updated_at: cursor.updated_at,
                    id: cursor.id.to_string(),
                }
            });
        let mut jobs = Vec::with_capacity(rows.len());
        for row in rows {
            let source = row
                .target
                .source_id
                .map(|source| reader.source_label(source))
                .transpose()?
                .flatten();
            let (folder, target) = match (row.target.asset_id, &row.target.display_path) {
                (Some(asset), _) => match reader.asset_location(asset)? {
                    Some((folder, path)) => (Some(folder), Some(path)),
                    None => (source, None),
                },
                (None, Some(path)) => (source, Some(path.clone())),
                (None, None) => (source.clone(), source),
            };
            jobs.push(JobDto {
                id: row.id.to_string(),
                kind: row.kind.as_str().to_owned(),
                state: row.state.into(),
                attempts: row.attempts,
                max_attempts: row.max_attempts,
                created_at: row.created_at,
                updated_at: row.updated_at,
                lease_expires_at: row.lease_expires_at,
                last_error: row.last_error,
                origin: match row.origin {
                    JobOrigin::User => "user",
                    JobOrigin::Automatic => "automatic",
                }
                .to_owned(),
                asset_id: row.target.asset_id.map(|id| id.to_string()),
                target,
                folder,
            });
        }
        Ok(JobPageDto { jobs, next })
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_accept_facet_ids_and_reject_unknown_values() {
        let filter = LibraryFilter::try_from(LibraryFilterDto {
            query: Some("  oak ".into()),
            months: vec!["2024-07".into()],
            iso: vec![IsoBucket::High.id().into()],
            ..LibraryFilterDto::default()
        })
        .unwrap();
        assert_eq!(filter.query.as_deref(), Some("oak"));
        assert_eq!(filter.months, [(2024, 7)]);
        assert_eq!(filter.iso, [IsoBucket::High]);

        for bad in [
            LibraryFilterDto {
                months: vec!["2024-13".into()],
                ..Default::default()
            },
            LibraryFilterDto {
                iso: vec!["iso-any".into()],
                ..Default::default()
            },
            LibraryFilterDto {
                query: Some("x".repeat(513)),
                ..Default::default()
            },
            LibraryFilterDto {
                years: vec![2024; 201],
                ..Default::default()
            },
            LibraryFilterDto {
                group_id: Some("nope".into()),
                ..Default::default()
            },
        ] {
            assert!(LibraryFilter::try_from(bad).is_err());
        }
    }

    #[test]
    fn blank_queries_do_not_restrict() {
        let filter = LibraryFilter::try_from(LibraryFilterDto {
            query: Some("   ".into()),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(filter, LibraryFilter::default());
    }

    #[test]
    fn group_requests_are_bounded() {
        assert!(asset_ids(&vec![Uuid::nil().to_string(); MAX_GROUP_ASSETS + 1]).is_err());
        assert!(group_tags(vec!["t".into(); MAX_GROUP_TAGS + 1]).is_err());
        assert!(asset_ids(&["x".into()]).is_err());
    }
}
