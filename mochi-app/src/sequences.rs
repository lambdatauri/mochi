//! The Sequences view (ADR 0019): interval sequences such as timelapses,
//! detected from capture metadata on each request.

use mochi_core::sequences::{Sequence, detect_sequences};
use mochi_db::MAX_BROWSE_PAGE;
use tauri::State;

use crate::ipc::{AssetTileDto, SequenceDetailDto, SequenceSummaryDto};
use crate::shell::{AppState, CommandResult, parse_id, read};

async fn sequences(state: &State<'_, AppState>) -> CommandResult<Vec<Sequence>> {
    read(state, |reader| {
        Ok(detect_sequences(reader.sequence_frames()?))
    })
    .await
}

/// Every detected sequence, newest first.
#[tauri::command]
pub async fn list_sequences(state: State<'_, AppState>) -> CommandResult<Vec<SequenceSummaryDto>> {
    Ok(sequences(&state).await?.iter().map(Into::into).collect())
}

/// One sequence and its frames, or `None` once it is no longer detected.
#[tauri::command]
pub async fn get_sequence(
    state: State<'_, AppState>,
    id: String,
) -> CommandResult<Option<SequenceDetailDto>> {
    let id = parse_id(&id)?;
    Ok(sequences(&state)
        .await?
        .iter()
        .find(|sequence| sequence.id == id)
        .map(|sequence| SequenceDetailDto {
            summary: sequence.into(),
            asset_ids: sequence.asset_ids.iter().map(ToString::to_string).collect(),
        }))
}

/// Grid tiles for up to one page of images, in the order given.
#[tauri::command]
pub async fn list_assets_by_id(
    state: State<'_, AppState>,
    ids: Vec<String>,
) -> CommandResult<Vec<AssetTileDto>> {
    if ids.len() > MAX_BROWSE_PAGE as usize {
        return Err("Too many images for one request.".to_owned());
    }
    let ids = ids
        .iter()
        .map(|id| parse_id(id))
        .collect::<CommandResult<Vec<_>>>()?;
    read(&state, move |reader| {
        Ok(reader
            .library_assets(&ids)?
            .into_iter()
            .map(Into::into)
            .collect())
    })
    .await
}
