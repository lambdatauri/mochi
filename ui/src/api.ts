// Typed access to the Rust commands. The interface holds no domain rules:
// every value here comes from SQLite through a narrow command.
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import type { AddedSourceDto } from "./bindings/AddedSourceDto";
import type { AssetDetailDto } from "./bindings/AssetDetailDto";
import type { AssetPageDto } from "./bindings/AssetPageDto";
import type { CursorDto } from "./bindings/CursorDto";
import type { DashboardDto } from "./bindings/DashboardDto";
import type { SearchAssetPageDto } from "./bindings/SearchAssetPageDto";
import type { SourceDto } from "./bindings/SourceDto";
import type { SettingsDto } from "./types/settings";

export const PAGE_SIZE = 200;

export const api = {
  dashboard: () => invoke<DashboardDto>("get_dashboard"),
  sources: () => invoke<SourceDto[]>("list_sources"),
  addSource: () => invoke<AddedSourceDto | null>("add_source"),
  rescan: (id: string) => invoke<null>("rescan_source", { id }),
  assets: (after: CursorDto | null) =>
    invoke<AssetPageDto>("list_assets", { after, limit: PAGE_SIZE }),
  search: (query: string, after: number | null) =>
    invoke<SearchAssetPageDto>("search_assets", { query, after, limit: PAGE_SIZE }),
  asset: (id: string) => invoke<AssetDetailDto | null>("get_asset", { id }),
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
