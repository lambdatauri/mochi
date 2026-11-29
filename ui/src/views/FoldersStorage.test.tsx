import { applyLanguage } from "../i18n";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import type { AnalysisStatusDto } from "../bindings/AnalysisStatusDto";
import type { DashboardDto } from "../bindings/DashboardDto";
import { ToastProvider } from "../components/Toast";
import { emptyFilter } from "../filters";
import { ThemeProvider } from "../useSettings";
import { LibraryView } from "./LibraryView";
import { SettingsView } from "./SettingsView";
import { SourcesView } from "./SourcesView";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (command: string, args?: unknown) => invoke(command, args),
  convertFileSrc: (path: string, protocol: string) => `${protocol}://localhost/${path}`,
}));
const listeners = new Map<string, (event: { payload: unknown }) => void>();
vi.mock("@tauri-apps/api/event", () => ({
  listen: (name: string, callback: (event: { payload: unknown }) => void) => {
    listeners.set(name, callback);
    return Promise.resolve(() => undefined);
  },
}));
vi.mock("@tanstack/react-virtual", () => ({
  useVirtualizer: ({ count }: { count: number }) => ({
    getTotalSize: () => count * 230,
    getVirtualItems: () =>
      Array.from({ length: count }, (_, index) => ({ key: index, index, start: index * 230 })),
    measure: () => undefined,
  }),
}));
globalThis.ResizeObserver = class {
  observe() {}
  unobserve() {}
  disconnect() {}
};

const idle = { queued: 0, running: 0, failed: 0 };
const noIndexing = { hashed: 0, total: 0, failed: 0, scanning: false, paused: 0, remainingBytes: 0 };
const analysis = (overrides: Partial<AnalysisStatusDto>): AnalysisStatusDto => ({
  queued: 0, running: 0, failed: 0, cancelled: 0, completed: 0, paused: false,
  currentAssetId: null, currentFile: null, currentStartedAt: null, runtime: "stopped",
  backend: null, runtimeReason: null, imagesPerHour: null, etaSeconds: null,
  ...overrides,
});
const dashboard = (status: AnalysisStatusDto): DashboardDto => ({
  uniqueImages: 3, processedImages: 0, fileCopies: 3, duplicateCopies: 0, offlineImages: 0, orphanedImages: 0, sources: 1, offlineSources: 0,
  previewsReady: 3, previewsFailed: 0, scans: idle, hashing: idle, previews: idle, conversions: idle,
  indexing: noIndexing, hashingSpeed: null, hashingFolders: [], analysis: status,
});
const settings = { theme: "system", backend: "cuda", activeModelProfile: null, analysisPaused: false };

function respond(handlers: Record<string, (args: unknown) => unknown>) {
  invoke.mockImplementation((command: string, args?: unknown) => {
    const handler = handlers[command];
    return handler ? Promise.resolve(handler(args)) : Promise.reject(new Error(command));
  });
}

beforeEach(() => {
  invoke.mockReset();
  localStorage.clear();
});

const source = {
  id: "s1", displayPath: "D:\\Photos", online: true, fileCopies: 5, scanned: true,
  indexingPaused: false, indexing: noIndexing, offlineReason: null, volumeLabel: null,
  reattachCandidate: null,
};
const impact = {
  fileCopies: 5, imagesOnlyHere: 4, imagesAlsoElsewhere: 1, analyzedOnlyHere: 2,
  inGroupsOnlyHere: 1, editedOnlyHere: 0,
};

function renderFolders(onShowOrphans = vi.fn(), orphanedImages = 0) {
  render(<ThemeProvider><ToastProvider>
    <SourcesView dashboard={{ ...dashboard(analysis({})), orphanedImages }} onShowOrphans={onShowOrphans} />
  </ToastProvider></ThemeProvider>);
  return onShowOrphans;
}

it("explains what removing a folder does and keeps its records by default", async () => {
  respond({
    get_settings: () => settings, list_sources: () => [source],
    get_source_removal_impact: () => impact,
    remove_source: () => ({ removedLocations: 5, orphanedImages: 4, deletedImages: 0 }),
  });
  const onShowOrphans = renderFolders();
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Remove D:\\Photos" }));
  const dialog = await screen.findByRole("dialog", { name: "Remove folder from Mochi?" });
  expect(await within(dialog).findByText(/5 indexed files: 4 images only in this folder/)).toBeInTheDocument();
  expect(within(dialog).getByText(/never touched/)).toBeInTheDocument();
  expect(within(dialog).getByRole("radio", { name: /Keep the indexed records/ })).toBeChecked();

  await user.click(within(dialog).getByRole("button", { name: "Remove and keep records" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("remove_source", { id: "s1", mode: "keepOrphans" }));
  expect(await screen.findByText("Folder removed. 4 images kept as orphaned files.")).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Show orphaned files" }));
  expect(onShowOrphans).toHaveBeenCalled();
});

it("shows each folder's indexing progress and pauses only that folder", async () => {
  const indexing = { hashed: 120, total: 400, failed: 0, scanning: false, paused: 0, remainingBytes: null };
  const other = { ...source, id: "s2", displayPath: "E:\\Archive", fileCopies: 7 };
  let paused = false;
  respond({
    get_settings: () => settings,
    list_sources: () => [{ ...source, indexing: { ...indexing, paused: paused ? 1 : 0 }, indexingPaused: paused }, other],
    set_source_indexing_paused: (args) => { paused = (args as { paused: boolean }).paused; return null; },
  });
  renderFolders();
  const user = userEvent.setup();
  expect(await screen.findByText("120 of 400 files indexed (30%)")).toBeInTheDocument();
  const bar = screen.getByRole("progressbar", { name: "Indexing progress for D:\\Photos" });
  expect(bar).toHaveAttribute("value", "120");
  expect(bar).toHaveAttribute("max", "400");
  expect(screen.getByText("7 files")).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Pause indexing E:\\Archive" })).not.toBeInTheDocument();

  await user.click(screen.getByRole("button", { name: "Pause indexing D:\\Photos" }));
  expect(invoke).toHaveBeenCalledWith("set_source_indexing_paused", { id: "s1", paused: true });
  expect(await screen.findByText("Paused · 120 of 400 files indexed (30%)")).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Resume indexing D:\\Photos" }));
  expect(invoke).toHaveBeenCalledWith("set_source_indexing_paused", { id: "s1", paused: false });
  expect(await screen.findByText("120 of 400 files indexed (30%)")).toBeInTheDocument();
});

it("labels deleting a folder index as permanent before doing it", async () => {
  respond({
    get_settings: () => settings, list_sources: () => [source],
    get_source_removal_impact: () => impact,
    remove_source: () => ({ removedLocations: 5, orphanedImages: 0, deletedImages: 4 }),
  });
  renderFolders();
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Remove D:\\Photos" }));
  const dialog = await screen.findByRole("dialog", { name: "Remove folder from Mochi?" });
  await user.click(await within(dialog).findByRole("radio", { name: /Delete the folder index/ }));
  expect(within(dialog).getByText(/cannot be undone/)).toBeInTheDocument();
  const confirm = within(dialog).getByRole("button", { name: "Remove and delete index" });
  expect(confirm).toHaveClass("danger");
  await user.click(confirm);
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("remove_source", { id: "s1", mode: "deleteIndex" }));
  expect(await screen.findByText("Folder removed from Mochi.")).toBeInTheDocument();
});

it("hides orphaned files until the user asks to see them", async () => {
  const tiles = [{ id: "o1", name: "gone.cr3", displayPath: "gone.cr3", fileCopies: 0, online: false,
    orphaned: true, preview: "ready" as const }];
  respond({
    get_settings: () => settings,
    list_assets: (args) => ({ assets: (args as { filter: { includeOrphaned: boolean } }).filter.includeOrphaned
      ? tiles : [], next: null }),
    get_library_facets: () => ({ years: [], months: [], cameraModels: [], lenses: [], iso: [],
      apertures: [], focalLengths: [], tags: [], categories: [] }),
  });
  render(<ThemeProvider><ToastProvider>
    <LibraryView dashboard={{ ...dashboard(analysis({})), orphanedImages: 1 }} initialFilter={emptyFilter()}
      onFilterChange={() => undefined} onOpenGroup={() => undefined} onOpenActivity={() => undefined}
      onOpenFolders={() => undefined} />
  </ToastProvider></ThemeProvider>);
  const toggle = await screen.findByRole("checkbox", { name: /Show orphaned files/ });
  expect(toggle).not.toBeChecked();
  expect(invoke).toHaveBeenCalledWith("list_assets", expect.objectContaining({
    filter: expect.objectContaining({ includeOrphaned: false }),
  }));
  await userEvent.setup().click(toggle);
  expect(await screen.findByText("orphaned")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Remove Including orphaned files" })).toBeInTheDocument();
});

const storage = {
  dataFolder: "C:\\Users\\me\\AppData\\Local\\Mochi\\Data",
  cache: { kind: "cache", path: "C:\\Cache", defaultPath: "C:\\Cache", isDefault: true, unavailable: false },
  models: { kind: "models", path: "E:\\Models", defaultPath: "C:\\Data\\models", isDefault: false, unavailable: false },
  moving: null,
};

function renderSettings() {
  render(<ThemeProvider><ToastProvider><SettingsView /></ToastProvider></ThemeProvider>);
}

it("shows Mochi's folders and moves the cache after the user approves", async () => {
  respond({
    get_settings: () => settings, get_storage: () => storage,
    get_system_capabilities: () => Promise.reject(new Error("skip")),
    list_model_profiles: () => [],
    plan_storage_move: () => ({ id: "m1", kind: "cache", from: "C:\\Cache", to: "E:\\Cache",
      totalBytes: 2 * 2 ** 30, fileCount: 1200, freeBytes: 100 * 2 ** 30, warnings: [] }),
    start_storage_move: () => null,
  });
  renderSettings();
  expect(await screen.findByText("E:\\Models")).toBeInTheDocument();
  expect(screen.getByText("C:\\Users\\me\\AppData\\Local\\Mochi\\Data")).toBeInTheDocument();
  expect(screen.getByText("Custom")).toBeInTheDocument();
  const user = userEvent.setup();
  await user.click(screen.getByRole("button", { name: "Change cache folder" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("plan_storage_move", { kind: "cache", useDefault: false }));
  const dialog = await screen.findByRole("dialog", { name: "Move the cache folder?" });
  expect(within(dialog).getByText("2.0 GB in 1,200 files")).toBeInTheDocument();
  await user.click(within(dialog).getByRole("checkbox", { name: /Remove the copied files/ }));
  await user.click(within(dialog).getByRole("button", { name: "Move and restart" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("start_storage_move", { id: "m1", removeOld: false }));

  const progress = listeners.get("storage-move-progress");
  if (!progress) throw new Error("move progress listener missing");
  progress({ payload: { running: true, kind: "cache", stage: "copying", doneBytes: 2 ** 30,
    totalBytes: 2 * 2 ** 30, message: null } });
  expect(await screen.findByText("Copying and checking files…")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Change cache folder" })).toBeDisabled();
});

it("exports the library database and says where it went", async () => {
  respond({
    get_settings: () => settings, get_storage: () => storage,
    get_system_capabilities: () => Promise.reject(new Error("skip")),
    list_model_profiles: () => [],
    export_database: () => ({ path: "D:\\Backups\\mochi-library.sqlite", sizeBytes: 3 * 2 ** 20 }),
  });
  renderSettings();
  await userEvent.setup().click(await screen.findByRole("button", { name: "Export library…" }));
  expect(await screen.findByText("Library exported to D:\\Backups\\mochi-library.sqlite (3.0 MB).")).toBeInTheDocument();
});

it("stages an exported library and restarts to import it, or cancels", async () => {
  respond({
    get_settings: () => settings, get_storage: () => storage,
    get_system_capabilities: () => Promise.reject(new Error("skip")),
    list_model_profiles: () => [],
    import_library: () => ({ images: 1200, folders: 3 }),
    cancel_library_import: () => null,
    restart_for_library_import: () => null,
  });
  renderSettings();
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Import library…" }));
  let dialog = await screen.findByRole("dialog", { name: "Import a library" });
  await user.click(within(dialog).getByRole("button", { name: "Choose export…" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("import_library", undefined));
  dialog = await screen.findByRole("dialog", { name: "Import a library" });
  expect(within(dialog).getByText(/1,200 images in 3 folders/)).toBeInTheDocument();
  await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
  expect(invoke).toHaveBeenCalledWith("cancel_library_import", undefined);
  expect(screen.queryByRole("dialog")).not.toBeInTheDocument();

  await user.click(screen.getByRole("button", { name: "Import library…" }));
  await user.click(await screen.findByRole("button", { name: "Choose export…" }));
  await user.click(await screen.findByRole("button", { name: "Restart and import" }));
  expect(invoke).toHaveBeenCalledWith("restart_for_library_import", undefined);
});

it("offers a quick rescan that does not reread unchanged files", async () => {
  respond({ get_settings: () => settings, list_sources: () => [source], quick_rescan_source: () => null });
  renderFolders();
  await userEvent.setup().click(await screen.findByRole("button", { name: "Quick rescan D:\\Photos" }));
  expect(invoke).toHaveBeenCalledWith("quick_rescan_source", { id: "s1" });
});

it("shows a disconnected folder and re-attaches it where its disk returned", async () => {
  let online = false;
  respond({
    get_settings: () => settings,
    list_sources: () => [online ? { ...source, displayPath: "F:\\Photos" } : {
      ...source, online: false, offlineReason: "diskNotConnected", volumeLabel: "Photos SSD",
      reattachCandidate: "F:\\Photos",
    }],
    reattach_source: () => { online = true; return { kind: "relocated", matched: 5, sampled: 5 }; },
  });
  renderFolders();
  const user = userEvent.setup();
  expect(await screen.findByText(/^Disk not connected \(Photos SSD\)/)).toBeInTheDocument();
  expect(screen.getByText("Found at")).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Rescan D:\\Photos" })).not.toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Re-attach D:\\Photos at F:\\Photos" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("reattach_source", { id: "s1" }));
  expect(await screen.findByText("D:\\Photos re-attached. Rescanning it now.")).toBeInTheDocument();
  expect(await screen.findByRole("button", { name: "Rescan F:\\Photos" })).toBeInTheDocument();
});

it("asks before pointing a folder at a location without its files", async () => {
  respond({
    get_settings: () => settings,
    list_sources: () => [{ ...source, online: false, offlineReason: "folderMissing" }],
    locate_source: () => ({ kind: "needsConfirmation", displayPath: "G:\\Other", sampled: 5 }),
    confirm_locate_source: () => ({ kind: "relocated", matched: 0, sampled: 5 }),
  });
  renderFolders();
  const user = userEvent.setup();
  expect(await screen.findByText(/^Folder not found/)).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Locate D:\\Photos" }));
  const dialog = await screen.findByRole("dialog", { name: "Use this folder anyway?" });
  expect(within(dialog).getByText("G:\\Other")).toBeInTheDocument();
  expect(within(dialog).getByText(/None of the 5 files/)).toBeInTheDocument();
  await user.click(within(dialog).getByRole("button", { name: "Use this folder" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("confirm_locate_source", { id: "s1" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
});

it("tells the library when folders are offline", async () => {
  respond({
    get_settings: () => settings,
    list_assets: () => ({ assets: [], next: null }),
    get_library_facets: () => ({ years: [], months: [], cameraModels: [], lenses: [], iso: [],
      apertures: [], focalLengths: [], tags: [], categories: [] }),
  });
  const onOpenFolders = vi.fn();
  render(<ThemeProvider><ToastProvider>
    <LibraryView dashboard={{ ...dashboard(analysis({})), offlineSources: 2 }} initialFilter={emptyFilter()}
      onFilterChange={vi.fn()} onOpenGroup={vi.fn()} onOpenActivity={vi.fn()} onOpenFolders={onOpenFolders} />
  </ToastProvider></ThemeProvider>);
  expect(await screen.findByText(/2 folders are offline/)).toBeInTheDocument();
  await userEvent.setup().click(screen.getByRole("button", { name: "Manage folders" }));
  expect(onOpenFolders).toHaveBeenCalled();
});

it("shows the folders view in Spanish", async () => {
  applyLanguage("es");
  respond({ get_settings: () => ({ ...settings, language: "es" }), list_sources: () => [] });
  renderFolders();
  expect(await screen.findByRole("heading", { name: "Carpetas" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Agregar carpeta…" })).toBeInTheDocument();
});
