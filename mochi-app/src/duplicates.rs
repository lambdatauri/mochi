//! The Duplicates view (ADR 0020): images stored more than once, and where
//! each copy is. Read-only; Mochi never deletes or moves a file.

use tauri::State;

use crate::commands::asset_cursor;
use crate::ipc::{CursorDto, DuplicatePageDto};
use crate::shell::{AppState, CommandResult, read};

#[tauri::command]
pub async fn list_duplicates(
    state: State<'_, AppState>,
    after: Option<CursorDto>,
    limit: u32,
) -> CommandResult<DuplicatePageDto> {
    let after = asset_cursor(after)?;
    read(&state, move |reader| {
        reader.duplicate_page(after.as_ref(), limit).map(Into::into)
    })
    .await
}
