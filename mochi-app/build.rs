//! Tauri build step. Every command the frontend may call is listed here, so
//! each needs an explicit `allow-*` permission in a capability file.

const COMMANDS: &[&str] = &[
    "get_dashboard",
    "list_sources",
    "add_source",
    "rescan_source",
    "set_source_indexing_paused",
    "reattach_source",
    "locate_source",
    "confirm_locate_source",
    "list_assets",
    "get_asset",
    "get_system_accent",
    "get_legacy_folders",
    "rename_legacy_folders",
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
    "list_duplicates",
    "list_sequences",
    "get_sequence",
    "list_assets_by_id",
    "list_jobs",
    "get_settings",
    "update_settings",
    "get_system_capabilities",
    "list_model_profiles",
    "activate_model",
    "locate_ai_files",
    "analyze_assets",
    "pause_analysis",
    "resume_analysis",
    "cancel_analysis",
    "get_download_plan",
    "get_download_status",
    "start_ai_download",
    "cancel_ai_download",
    "get_source_removal_impact",
    "remove_source",
    "get_storage",
    "plan_storage_move",
    "start_storage_move",
    "cancel_storage_move",
    "export_database",
];

fn main() {
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands(COMMANDS)),
    )
    .expect("Tauri build configuration is valid");
}
