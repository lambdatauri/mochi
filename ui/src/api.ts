// Typed access to the Rust commands. The interface holds no domain rules:
// every value here comes from SQLite through a narrow command.
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import type { AddedSourceDto } from "./bindings/AddedSourceDto";
import type { AiDownloadStatusDto } from "./bindings/AiDownloadStatusDto";
import type { AiSetupProgressDto } from "./bindings/AiSetupProgressDto";
import type { AiSetupResultDto } from "./bindings/AiSetupResultDto";
import type { AnalysisPluginDto } from "./bindings/AnalysisPluginDto";
import type { AnalysisRequestDto } from "./bindings/AnalysisRequestDto";
import type { AnalysisScopeDto } from "./bindings/AnalysisScopeDto";
import type { AssetDetailDto } from "./bindings/AssetDetailDto";
import type { AssetPageDto } from "./bindings/AssetPageDto";
import type { CursorDto } from "./bindings/CursorDto";
import type { DashboardDto } from "./bindings/DashboardDto";
import type { DownloadPlanDto } from "./bindings/DownloadPlanDto";
import type { ExportedDatabaseDto } from "./bindings/ExportedDatabaseDto";
import type { GroupCursorDto } from "./bindings/GroupCursorDto";
import type { GroupDetailDto } from "./bindings/GroupDetailDto";
import type { GroupPageDto } from "./bindings/GroupPageDto";
import type { HashingSettingsDto } from "./bindings/HashingSettingsDto";
import type { AssetTileDto } from "./bindings/AssetTileDto";
import type { DuplicatePageDto } from "./bindings/DuplicatePageDto";
import type { LegacyFoldersDto } from "./bindings/LegacyFoldersDto";
import type { LibraryImportedDto } from "./bindings/LibraryImportedDto";
import type { LibraryImportStagedDto } from "./bindings/LibraryImportStagedDto";
import type { LightcraftDto } from "./bindings/LightcraftDto";
import type { LightcraftProgressDto } from "./bindings/LightcraftProgressDto";
import type { LightroomPluginDto } from "./bindings/LightroomPluginDto";
import type { OpenedInLightcraftDto } from "./bindings/OpenedInLightcraftDto";
import type { OpenedInLightroomDto } from "./bindings/OpenedInLightroomDto";
import type { SequenceDetailDto } from "./bindings/SequenceDetailDto";
import type { SequenceSummaryDto } from "./bindings/SequenceSummaryDto";
import type { JobCursorDto } from "./bindings/JobCursorDto";
import type { JobPageDto } from "./bindings/JobPageDto";
import type { JobStateDto } from "./bindings/JobStateDto";
import type { LibraryFacetsDto } from "./bindings/LibraryFacetsDto";
import type { LibraryFilterDto } from "./bindings/LibraryFilterDto";
import type { ModelProfileDto } from "./bindings/ModelProfileDto";
import type { OnThisDayDto } from "./bindings/OnThisDayDto";
import type { OpenedInEditorDto } from "./bindings/OpenedInEditorDto";
import type { PixelEditorsDto } from "./bindings/PixelEditorsDto";
import type { PluginRunDto } from "./bindings/PluginRunDto";
import type { ScenePackDto } from "./bindings/ScenePackDto";
import type { AnimalPackDto } from "./bindings/AnimalPackDto";
import type { RelocateOutcomeDto } from "./bindings/RelocateOutcomeDto";
import type { RemovedSourceDto } from "./bindings/RemovedSourceDto";
import type { SourceDto } from "./bindings/SourceDto";
import type { SourceRemovalImpactDto } from "./bindings/SourceRemovalImpactDto";
import type { StorageDto } from "./bindings/StorageDto";
import type { StorageMovePlanDto } from "./bindings/StorageMovePlanDto";
import type { StorageMoveStatusDto } from "./bindings/StorageMoveStatusDto";
import type { SystemAccentDto } from "./bindings/SystemAccentDto";
import type { SystemCapabilitiesDto } from "./bindings/SystemCapabilitiesDto";
import type { SettingsDto } from "./types/settings";
import { activeLanguage, defineMessages } from "./i18n";

const messages = defineMessages({
  en: {
    unexpected: "Something went wrong.",
  },
  es: {
    unexpected: "Ocurrió un error.",
  },
});

export const PAGE_SIZE = 200;

export type SourceRemovalMode = "deleteIndex" | "keepOrphans";
export type StorageKind = "cache" | "models";

export const api = {
  dashboard: () => invoke<DashboardDto>("get_dashboard"),
  sources: () => invoke<SourceDto[]>("list_sources"),
  addSource: () => invoke<AddedSourceDto | null>("add_source"),
  rescan: (id: string) => invoke<null>("rescan_source", { id }),
  /** Rescan reusing hashes by path, size, and modification time. */
  quickRescan: (id: string) => invoke<null>("quick_rescan_source", { id }),
  reattachSource: (id: string) => invoke<RelocateOutcomeDto>("reattach_source", { id }),
  locateSource: (id: string) => invoke<RelocateOutcomeDto>("locate_source", { id }),
  confirmLocateSource: (id: string) => invoke<RelocateOutcomeDto>("confirm_locate_source", { id }),
  setSourceIndexingPaused: (id: string, paused: boolean) =>
    invoke<null>("set_source_indexing_paused", { id, paused }),
  sourceRemovalImpact: (id: string) => invoke<SourceRemovalImpactDto>("get_source_removal_impact", { id }),
  removeSource: (id: string, mode: SourceRemovalMode) =>
    invoke<RemovedSourceDto>("remove_source", { id, mode }),
  assets: (filter: LibraryFilterDto | null, after: CursorDto | null) =>
    invoke<AssetPageDto>("list_assets", { filter, after, limit: PAGE_SIZE }),
  facets: (filter: LibraryFilterDto) => invoke<LibraryFacetsDto>("get_library_facets", { filter }),
  asset: (id: string) => invoke<AssetDetailDto | null>("get_asset", { id }),
  systemAccent: () => invoke<SystemAccentDto>("get_system_accent"),
  legacyFolders: () => invoke<LegacyFoldersDto>("get_legacy_folders"),
  renameLegacyFolders: () => invoke<null>("rename_legacy_folders"),
  keywords: (prefix: string) => invoke<string[]>("list_keywords", { prefix }),
  groups: (after: GroupCursorDto | null, limit = PAGE_SIZE) =>
    invoke<GroupPageDto>("list_groups", { after, limit }),
  group: (id: string) => invoke<GroupDetailDto | null>("get_group", { id }),
  groupAssets: (id: string, after: CursorDto | null) =>
    invoke<AssetPageDto>("list_group_assets", { id, after, limit: PAGE_SIZE }),
  createGroup: (name: string, assetIds: string[], tags: string[]) =>
    invoke<string>("create_group", { name, assetIds, tags }),
  renameGroup: (id: string, name: string) => invoke<null>("rename_group", { id, name }),
  deleteGroup: (id: string) => invoke<null>("delete_group", { id }),
  addToGroup: (id: string, assetIds: string[]) => invoke<null>("add_to_group", { id, assetIds }),
  removeFromGroup: (id: string, assetIds: string[]) => invoke<null>("remove_from_group", { id, assetIds }),
  setGroupTags: (id: string, tags: string[]) => invoke<null>("set_group_tags", { id, tags }),
  openGroupInLightroom: (id: string) => invoke<OpenedInLightroomDto>("open_group_in_lightroom", { id }),
  lightcraft: () => invoke<LightcraftDto>("get_lightcraft"),
  openGroupInLightcraft: (id: string) =>
    invoke<OpenedInLightcraftDto>("open_group_in_lightcraft", { id }),
  /** Images chosen in the library; progress events carry `request`. */
  openAssetsInLightcraft: (ids: string[], request: string) =>
    invoke<OpenedInLightcraftDto>("open_assets_in_lightcraft", { ids, request }),
  pixelEditors: () => invoke<PixelEditorsDto>("get_pixel_editors"),
  openAssetsInEditor: (ids: string[], editor: "photoshop" | "photocraft") =>
    invoke<OpenedInEditorDto>("open_assets_in_editor", { ids, editor }),
  openAssetsInLightroom: (ids: string[]) =>
    invoke<OpenedInLightroomDto>("open_assets_in_lightroom", { ids }),
  cancelLightcraftHandoff: () => invoke<null>("cancel_lightcraft_handoff"),
  duplicates: (after: CursorDto | null) =>
    invoke<DuplicatePageDto>("list_duplicates", { after, limit: PAGE_SIZE }),
  sequences: () => invoke<SequenceSummaryDto[]>("list_sequences"),
  sequence: (id: string) => invoke<SequenceDetailDto | null>("get_sequence", { id }),
  /** Tiles for up to PAGE_SIZE images, in the order given. */
  assetsById: (ids: string[]) => invoke<AssetTileDto[]>("list_assets_by_id", { ids }),
  onThisDay: (month: number, day: number) => invoke<OnThisDayDto>("on_this_day", { month, day }),
  getSettings: () => invoke<SettingsDto>("get_settings"),
  updateSettings: (settings: SettingsDto) => invoke<SettingsDto>("update_settings", { settings }),
  /** Open the author's Ko-fi page in the default browser; Rust holds the address. */
  openSupportPage: () => invoke<null>("open_support_page"),
  hashingSettings: () => invoke<HashingSettingsDto>("get_hashing_settings"),
  /** `null` sizes hashing for this computer. */
  setHashStreams: (streams: number | null) => invoke<HashingSettingsDto>("set_hash_streams", { streams }),
  capabilities: () => invoke<SystemCapabilitiesDto>("get_system_capabilities"),
  modelProfiles: () => invoke<ModelProfileDto[]>("list_model_profiles"),
  activateModel: (id: string) => invoke<null>("activate_model", { id }),
  locateAiFiles: () => invoke<AiSetupResultDto | null>("locate_ai_files"),
  /** `profileId` names a model to set up; omitted, the default model is included until one is set up. */
  downloadPlan: (profileId: string | null = null) => invoke<DownloadPlanDto>("get_download_plan", { profileId }),
  downloadStatus: () => invoke<AiDownloadStatusDto | null>("get_download_status"),
  startAiDownload: (artifactIds: string[], profileId: string | null = null) =>
    invoke<null>("start_ai_download", { artifactIds, profileId }),
  cancelAiDownload: () => invoke<null>("cancel_ai_download"),
  analyze: (scope: AnalysisScopeDto) => invoke<AnalysisRequestDto>("analyze_assets", { scope }),
  pauseAnalysis: () => invoke<null>("pause_analysis"),
  resumeAnalysis: () => invoke<null>("resume_analysis"),
  cancelAnalysis: () => invoke<number>("cancel_analysis"),
  analysisPlugins: () => invoke<AnalysisPluginDto[]>("list_analysis_plugins"),
  setAnalysisPluginEnabled: (id: string, enabled: boolean) =>
    invoke<AnalysisPluginDto[]>("set_analysis_plugin_enabled", { id, enabled }),
  runAnalysisPlugin: (id: string) => invoke<PluginRunDto>("run_analysis_plugin", { id }),
  scenePack: () => invoke<ScenePackDto>("get_scene_pack"),
  scenePackPlan: () => invoke<DownloadPlanDto>("get_scene_pack_plan"),
  scenePackInstallStatus: () => invoke<AiDownloadStatusDto | null>("get_scene_pack_install_status"),
  startScenePackInstall: (artifactIds: string[]) =>
    invoke<null>("start_scene_pack_install", { artifactIds }),
  cancelScenePackInstall: () => invoke<null>("cancel_scene_pack_install"),
  setScenePackEnabled: (enabled: boolean) => invoke<null>("set_scene_pack_enabled", { enabled }),
  runScenePack: () => invoke<number>("run_scene_pack"),
  removeScenePack: () => invoke<null>("remove_scene_pack"),
  animalPack: () => invoke<AnimalPackDto>("get_animal_pack"),
  animalPackPlan: () => invoke<DownloadPlanDto>("get_animal_pack_plan"),
  animalPackInstallStatus: () => invoke<AiDownloadStatusDto | null>("get_animal_pack_install_status"),
  startAnimalPackInstall: (artifactIds: string[]) =>
    invoke<null>("start_animal_pack_install", { artifactIds }),
  cancelAnimalPackInstall: () => invoke<null>("cancel_animal_pack_install"),
  setAnimalPackEnabled: (enabled: boolean) => invoke<null>("set_animal_pack_enabled", { enabled }),
  runAnimalPack: () => invoke<number>("run_animal_pack"),
  removeAnimalPack: () => invoke<null>("remove_animal_pack"),
  storage: () => invoke<StorageDto>("get_storage"),
  planStorageMove: (kind: StorageKind, useDefault: boolean) =>
    invoke<StorageMovePlanDto | null>("plan_storage_move", { kind, useDefault }),
  startStorageMove: (id: string, removeOld: boolean) =>
    invoke<null>("start_storage_move", { id, removeOld }),
  cancelStorageMove: () => invoke<null>("cancel_storage_move"),
  exportDatabase: () => invoke<ExportedDatabaseDto | null>("export_database"),
  /** Choose an exported library; it replaces this one when Mochi restarts. */
  importLibrary: () => invoke<LibraryImportStagedDto | null>("import_library"),
  cancelLibraryImport: () => invoke<null>("cancel_library_import"),
  restartForLibraryImport: () => invoke<null>("restart_for_library_import"),
  /** What an import applied at this start did; `null` after the first call. */
  takeLibraryImport: () => invoke<LibraryImportedDto | null>("take_library_import"),
  lightroomPlugin: () => invoke<LightroomPluginDto>("get_lightroom_plugin"),
  installLightroomPlugin: () => invoke<LightroomPluginDto>("install_lightroom_plugin"),
  removeLightroomPlugin: () => invoke<LightroomPluginDto>("remove_lightroom_plugin"),
  useFoundLightroomWine: () => invoke<LightroomPluginDto>("use_found_lightroom_wine"),
  /** Asks for the Wine folder in a native dialog; null when canceled. */
  chooseLightroomWinePrefix: () =>
    invoke<LightroomPluginDto | null>("choose_lightroom_wine_prefix"),
  forgetLightroomWine: () => invoke<LightroomPluginDto>("forget_lightroom_wine"),
  jobs: (states: JobStateDto[], after: JobCursorDto | null = null, limit = 50) =>
    invoke<JobPageDto>("list_jobs", { states, after, limit }),
};

export const onAiSetupProgress = (
  callback: (progress: AiSetupProgressDto) => void,
): Promise<UnlistenFn> =>
  listen<AiSetupProgressDto>("ai-setup-progress", (event) => callback(event.payload));

/** Cached images are served by the `mochi-preview` protocol, never by path. */
export const imageUrl = (kind: "thumb" | "preview", assetId: string): string =>
  convertFileSrc(`${kind}/${assetId}`, "mochi-preview");

export const onLibraryChanged = (
  callback: (dashboard: DashboardDto) => void,
): Promise<UnlistenFn> =>
  listen<DashboardDto>("library-changed", (event) => callback(event.payload));

export const onLightcraftProgress = (
  callback: (progress: LightcraftProgressDto) => void,
): Promise<UnlistenFn> =>
  listen<LightcraftProgressDto>("lightcraft-progress", (event) => callback(event.payload));

/** Fresh filter counts are ready; re-request them for the current filter. */
export const onFacetsReady = (callback: () => void): Promise<UnlistenFn> =>
  listen("facets-ready", () => callback());

export const errorMessage = (error: unknown): string =>
  typeof error === "string" ? error : messages[activeLanguage()].unexpected;

export const onAiDownloadProgress = (
  callback: (status: AiDownloadStatusDto) => void,
): Promise<UnlistenFn> =>
  listen<AiDownloadStatusDto>("ai-download-progress", (event) => callback(event.payload));

export const onScenePackProgress = (
  callback: (status: AiDownloadStatusDto) => void,
): Promise<UnlistenFn> =>
  listen<AiDownloadStatusDto>("scene-pack-progress", (event) => callback(event.payload));

export const onAnimalPackProgress = (
  callback: (status: AiDownloadStatusDto) => void,
): Promise<UnlistenFn> =>
  listen<AiDownloadStatusDto>("animal-pack-progress", (event) => callback(event.payload));

export const onStorageMoveProgress = (
  callback: (status: StorageMoveStatusDto) => void,
): Promise<UnlistenFn> =>
  listen<StorageMoveStatusDto>("storage-move-progress", (event) => callback(event.payload));
