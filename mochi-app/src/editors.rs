//! Open chosen images in Photoshop or PhotoCraft (ADR 0039).

use std::path::PathBuf;

use mochi_core::handoff::CHOSEN_IMAGES_COLLECTION;
use mochi_core::{MediaKind, PathCodec};
use mochi_db::{GroupHandoff, HandoffLocation};
use mochi_platform::{NativePathCodec, PixelEditor, find_editor, open_in_editor, path_from_key};
use tauri::State;

use crate::commands::asset_ids;
use crate::ipc::{OpenedInEditorDto, PixelEditorsDto};
use crate::shell::{AppState, CommandResult, read};

/// Images one request may open; each becomes a window or tab.
pub const MAX_EDITOR_IMAGES: usize = 20;

fn editor_from_name(name: &str) -> CommandResult<PixelEditor> {
    match name {
        "photoshop" => Ok(PixelEditor::Photoshop),
        "photocraft" => Ok(PixelEditor::PhotoCraft),
        _ => Err("Unknown editor.".to_owned()),
    }
}

/// Which pixel editors are installed, so the menu offers only those.
#[tauri::command]
pub async fn get_pixel_editors() -> CommandResult<PixelEditorsDto> {
    tauri::async_runtime::spawn_blocking(|| PixelEditorsDto {
        photoshop: find_editor(PixelEditor::Photoshop).is_some(),
        photocraft: find_editor(PixelEditor::PhotoCraft).is_some(),
    })
    .await
    .map_err(|_| "the editors could not be checked".to_owned())
}

fn native_path(location: &HandoffLocation) -> Option<PathBuf> {
    let root = path_from_key(&location.source_root).ok()?;
    Some(root.join(NativePathCodec.decode(&location.relative_path).ok()?))
}

/// The files to open: each image's first copy that can be named here,
/// leaving out camera RAW files when `editor` cannot open them.
pub(crate) fn editor_files(
    images: &GroupHandoff,
    editor: PixelEditor,
) -> (Vec<PathBuf>, OpenedInEditorDto) {
    let mut files = Vec::new();
    let mut report = OpenedInEditorDto {
        opened: 0,
        skipped_raw: 0,
        offline: images.offline,
        missing: images.missing,
        unrepresentable: 0,
    };
    for asset in &images.available {
        let Some(path) = asset.locations.iter().find_map(native_path) else {
            report.unrepresentable += 1;
            continue;
        };
        let raw = path
            .file_name()
            .and_then(MediaKind::of_file_name)
            .is_none_or(|kind| kind == MediaKind::Raw);
        if raw && !editor.opens_raw() {
            report.skipped_raw += 1;
            continue;
        }
        files.push(path);
    }
    report.opened = files.len() as u64;
    (files, report)
}

/// Open the chosen images' originals in `editor` ("photoshop" or
/// "photocraft"). Nothing is copied; the editor opens the files in place.
#[tauri::command]
pub async fn open_assets_in_editor(
    state: State<'_, AppState>,
    ids: Vec<String>,
    editor: String,
) -> CommandResult<OpenedInEditorDto> {
    let editor = editor_from_name(&editor)?;
    if ids.len() > MAX_EDITOR_IMAGES {
        return Err(format!(
            "Open at most {MAX_EDITOR_IMAGES} images in {} at a time.",
            editor.name()
        ));
    }
    let ids = asset_ids(&ids)?;
    let images = read(&state, move |reader| {
        reader.assets_handoff(&ids, CHOSEN_IMAGES_COLLECTION)
    })
    .await?;
    let (files, report) = editor_files(&images, editor);
    if files.is_empty() {
        return Err(if report.skipped_raw > 0 {
            format!("{} cannot open camera RAW files.", editor.name())
        } else {
            "None of these images are available. Connect their folders and try again.".to_owned()
        });
    }
    tauri::async_runtime::spawn_blocking(move || {
        let launcher =
            find_editor(editor).ok_or_else(|| format!("{} is not installed.", editor.name()))?;
        open_in_editor(&launcher, &files).map_err(|error| {
            tracing::warn!(editor = editor.name(), kind = ?error.kind(), "editor could not start");
            format!("{} could not be started.", editor.name())
        })
    })
    .await
    .map_err(|_| "the request was interrupted".to_owned())??;
    tracing::info!(
        editor = editor.name(),
        opened = report.opened,
        "opened images in editor"
    );
    Ok(report)
}

#[cfg(test)]
mod tests {
    use mochi_db::{HandoffAsset, HandoffLocation};
    use mochi_platform::path_key;
    use uuid::Uuid;

    use super::*;

    fn image(name: &str) -> HandoffAsset {
        let root = std::env::temp_dir();
        HandoffAsset {
            asset_id: Uuid::new_v4(),
            locations: vec![HandoffLocation {
                source_root: path_key(&root),
                relative_path: NativePathCodec.encode(std::path::Path::new(name)),
            }],
        }
    }

    #[test]
    fn raw_files_go_only_to_editors_that_open_them() {
        let images = GroupHandoff {
            name: CHOSEN_IMAGES_COLLECTION.to_owned(),
            available: vec![image("a.CR3"), image("b.tif"), image("c.dng")],
            offline: 1,
            missing: 2,
        };
        let (files, report) = editor_files(&images, PixelEditor::PhotoCraft);
        assert_eq!(files, [std::env::temp_dir().join("b.tif")]);
        assert_eq!(
            (
                report.opened,
                report.skipped_raw,
                report.offline,
                report.missing
            ),
            (1, 2, 1, 2)
        );
        let (files, report) = editor_files(&images, PixelEditor::Photoshop);
        assert_eq!(files.len(), 3);
        assert_eq!(report.skipped_raw, 0);
    }

    #[test]
    fn unknown_editors_are_refused() {
        assert!(editor_from_name("gimp").is_err());
        assert_eq!(editor_from_name("photoshop"), Ok(PixelEditor::Photoshop));
    }
}
