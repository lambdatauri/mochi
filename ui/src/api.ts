// Typed access to the Rust commands. The interface holds no domain rules:
// every value here comes from SQLite through a narrow command.
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import type { AddedSourceDto } from "./bindings/AddedSourceDto";
import type { AssetDetailDto } from "./bindings/AssetDetailDto";
import type { AssetPageDto } from "./bindings/AssetPageDto";
import type { CursorDto } from "./bindings/CursorDto";
import type { DashboardDto } from "./bindings/DashboardDto";
import type { GroupCursorDto } from "./bindings/GroupCursorDto";
import type { GroupDetailDto } from "./bindings/GroupDetailDto";
import type { GroupPageDto } from "./bindings/GroupPageDto";
import type { LibraryFacetsDto } from "./bindings/LibraryFacetsDto";
import type { LibraryFilterDto } from "./bindings/LibraryFilterDto";
import type { SourceDto } from "./bindings/SourceDto";
import type { SettingsDto } from "./types/settings";

export const PAGE_SIZE = 200;

export const api = {
  dashboard: () => invoke<DashboardDto>("get_dashboard"),
  sources: () => invoke<SourceDto[]>("list_sources"),
  addSource: () => invoke<AddedSourceDto | null>("add_source"),
  rescan: (id: string) => invoke<null>("rescan_source", { id }),
  assets: (filter: LibraryFilterDto | null, after: CursorDto | null) =>
    invoke<AssetPageDto>("list_assets", { filter, after, limit: PAGE_SIZE }),
  facets: (filter: LibraryFilterDto) => invoke<LibraryFacetsDto>("get_library_facets", { filter }),
  asset: (id: string) => invoke<AssetDetailDto | null>("get_asset", { id }),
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
  getSettings: () => invoke<SettingsDto>("get_settings"),
  updateSettings: (settings: SettingsDto) => invoke<SettingsDto>("update_settings", { settings }),
};

/** Cached images are served by the `loupe-preview` protocol, never by path. */
export const imageUrl = (kind: "thumb" | "preview", assetId: string): string =>
  convertFileSrc(`${kind}/${assetId}`, "loupe-preview");

export const onLibraryChanged = (
  callback: (dashboard: DashboardDto) => void,
): Promise<UnlistenFn> =>
  listen<DashboardDto>("library-changed", (event) => callback(event.payload));

export const errorMessage = (error: unknown): string =>
  typeof error === "string" ? error : "Something went wrong.";
