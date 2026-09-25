//! Tauri build step. Every command the frontend may call is listed here, so
//! each needs an explicit `allow-*` permission in a capability file.

const COMMANDS: &[&str] = &[
    "get_dashboard",
    "list_sources",
    "add_source",
    "rescan_source",
    "list_assets",
    "search_assets",
    "get_asset",
    "get_library_facets",
    "list_keywords",
    "list_groups",
    "get_group",
    "list_group_assets",
    "create_group",
    "rename_group",
    "delete_group",
    "add_to_group",
    "remove_from_group",
    "set_group_tags",
    "list_jobs",
];

fn main() {
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands(COMMANDS)),
    )
    .expect("Tauri build configuration is valid");
}
