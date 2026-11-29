import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";

import { App } from "./App";
import type { AssetPageDto } from "./bindings/AssetPageDto";
import type { DashboardDto } from "./bindings/DashboardDto";
import type { LibraryFacetsDto } from "./bindings/LibraryFacetsDto";
import { AssetGrid } from "./components/AssetGrid";
import { Dialog } from "./components/Dialog";
import { TagInput } from "./components/TagInput";
import { ToastProvider, useToast } from "./components/Toast";
import { emptyFilter } from "./filters";
import { ThemeProvider, applySystemAccent } from "./useSettings";
import { AssetPanel } from "./views/AssetPanel";
import { LibraryView } from "./views/LibraryView";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (command: string, args?: unknown) => invoke(command, args),
  convertFileSrc: (path: string, protocol: string) => `${protocol}://localhost/${path}`,
}));
// jsdom has no layout; render every virtual row.
vi.mock("@tanstack/react-virtual", () => ({
  useVirtualizer: ({ count }: { count: number }) => ({
    getTotalSize: () => count * 230,
    getVirtualItems: () =>
      Array.from({ length: count }, (_, index) => ({ key: index, index, start: index * 230 })),
    measure: () => undefined,
  }),
}));
const listeners = new Map<string, (event: { payload: unknown }) => void>();
vi.mock("@tauri-apps/api/event", () => ({
  listen: (name: string, callback: (event: { payload: unknown }) => void) => {
    listeners.set(name, callback);
    return Promise.resolve(() => { listeners.delete(name); });
  },
}));

const idle = { queued: 0, running: 0, failed: 0 };
const facets: LibraryFacetsDto = {
  years: [{ id: "2026", label: "2026", count: 2 }], months: [],
  cameraModels: [{ id: "EOS 5D", label: "EOS 5D", count: 2 }], lenses: [],
  iso: [], apertures: [], focalLengths: [], tags: [], categories: [], stale: false,
};
const dashboard = (overrides: Partial<DashboardDto>): DashboardDto => ({
  uniqueImages: 0,
  processedImages: 0,
  fileCopies: 0,
  duplicateCopies: 0,
  offlineImages: 0,
  orphanedImages: 0,
  sources: 0,
  offlineSources: 0,
  previewsReady: 0,
  previewsFailed: 0,
  scans: idle,
  hashing: idle,
  previews: idle, conversions: idle,
  indexing: { hashed: 0, total: 0, failed: 0, scanning: false, paused: 0, remainingBytes: 0 },
  hashingSpeed: null,
  hashingFolders: [],
  analysis: {
    queued: 0, running: 0, failed: 0, cancelled: 0, completed: 0, paused: false,
    currentAssetId: null, currentFile: null, currentStartedAt: null, runtime: "stopped",
    backend: null, runtimeReason: null, imagesPerHour: null, etaSeconds: null,
  },
  ...overrides,
});

// ResizeObserver is not part of jsdom.
globalThis.ResizeObserver = class {
  observe() {}
  unobserve() {}
  disconnect() {}
};

beforeEach(() => {
  invoke.mockReset();
  listeners.clear();
  localStorage.clear();
  document.documentElement.dataset.theme = "system";
});

it("opens on folder onboarding when the library has no sources", async () => {
  invoke.mockImplementation((command: string) => {
    if (command === "get_dashboard") return Promise.resolve(dashboard({}));
    if (command === "list_sources") return Promise.resolve([]);
    if (command === "list_assets") return Promise.resolve({ assets: [], next: null });
    return Promise.reject(new Error(command));
  });
  render(<ThemeProvider><App /></ThemeProvider>);
  expect(await screen.findByText("Add your photo folders")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Add folder…" })).toBeEnabled();
});

it("offers to rename the Loupe folders and restarts on request", async () => {
  invoke.mockImplementation((command: string) => {
    if (command === "get_dashboard") return Promise.resolve(dashboard({}));
    if (command === "list_sources") return Promise.resolve([]);
    if (command === "list_assets") return Promise.resolve({ assets: [], next: null });
    if (command === "get_legacy_folders") return Promise.resolve({ inUse: true, renameFailed: false });
    if (command === "rename_legacy_folders") return Promise.resolve(null);
    return Promise.reject(new Error(command));
  });
  render(<ThemeProvider><App /></ThemeProvider>);
  const dialog = await screen.findByRole("dialog", { name: "Rename Loupe folders?" });
  await userEvent.click(within(dialog).getByRole("button", { name: "Rename and restart" }));
  expect(invoke).toHaveBeenCalledWith("rename_legacy_folders", undefined);
});

it("does not ask about Loupe folders once Mochi uses its own", async () => {
  invoke.mockImplementation((command: string) => {
    if (command === "get_dashboard") return Promise.resolve(dashboard({}));
    if (command === "list_sources") return Promise.resolve([]);
    if (command === "list_assets") return Promise.resolve({ assets: [], next: null });
    if (command === "get_legacy_folders") return Promise.resolve({ inUse: false, renameFailed: false });
    return Promise.reject(new Error(command));
  });
  render(<ThemeProvider><App /></ThemeProvider>);
  expect(await screen.findByText("Add your photo folders")).toBeInTheDocument();
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("get_legacy_folders", undefined));
  expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
});

it("shows how many files are indexed out of the total in the sidebar", async () => {
  const indexing = {
    hashed: 250, total: 1000, failed: 0, scanning: true, paused: 1, remainingBytes: 30 * 1024 ** 3,
  };
  const hashingSpeed = { bytesPerSecond: 85 * 1024 ** 2, filesPerSecond: 2.5, secondsLeft: 725 };
  invoke.mockImplementation((command: string) => {
    if (command === "get_dashboard") {
      return Promise.resolve(dashboard({ sources: 2, indexing, hashingSpeed }));
    }
    if (command === "list_assets") return Promise.resolve({ assets: [], next: null });
    if (command === "get_library_facets") return Promise.resolve(facets);
    return Promise.reject(new Error(command));
  });
  render(<ThemeProvider><App /></ThemeProvider>);
  expect(await screen.findByText("250 of 1,000 files indexed (25%)")).toHaveAttribute("role", "status");
  expect(screen.getByText("85.0 MB/s · 30.0 GB left · about 12 min left")).toBeInTheDocument();
});

it("says indexing is paused when only paused folders have work left", async () => {
  const indexing = { hashed: 0, total: 0, failed: 0, scanning: false, paused: 1, remainingBytes: 0 };
  invoke.mockImplementation((command: string) => {
    if (command === "get_dashboard") return Promise.resolve(dashboard({ sources: 1, indexing }));
    if (command === "list_assets") return Promise.resolve({ assets: [], next: null });
    if (command === "get_library_facets") return Promise.resolve(facets);
    return Promise.reject(new Error(command));
  });
  render(<ThemeProvider><App /></ThemeProvider>);
  expect(await screen.findByText("Indexing paused")).toBeInTheDocument();
  expect(screen.queryByText("Indexing…")).not.toBeInTheDocument();
});

it("opens an explicit empty Library when there are no folders", async () => {
  invoke.mockImplementation((command: string) => {
    if (command === "get_dashboard") return Promise.resolve(dashboard({}));
    if (command === "list_sources") return Promise.resolve([]);
    if (command === "list_assets") return Promise.resolve({ assets: [], next: null });
    if (command === "get_library_facets") return Promise.resolve(facets);
    return Promise.reject(new Error(command));
  });
  const user = userEvent.setup();
  render(<ThemeProvider><App /></ThemeProvider>);
  await screen.findByText("Add your photo folders");
  await user.click(screen.getByRole("button", { name: "Library" }));
  expect(await screen.findByText("Your library is empty")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Library" })).toHaveAttribute("aria-current", "page");
  expect(screen.queryByRole("button", { name: /View orphaned files/ })).not.toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Add folder" }));
  expect(await screen.findByText("Add your photo folders")).toBeInTheDocument();
});

it("offers orphaned files from the empty Library", async () => {
  invoke.mockImplementation((command: string, args?: { filter?: { includeOrphaned: boolean } | null }) => {
    if (command === "get_dashboard") return Promise.resolve(dashboard({ orphanedImages: 3 }));
    if (command === "list_sources") return Promise.resolve([]);
    if (command === "list_assets") {
      return Promise.resolve(args?.filter?.includeOrphaned
        ? { assets: [{ id: "o1", name: "LOST.NEF", displayPath: "old/LOST.NEF", fileCopies: 1, online: false,
          orphaned: true, preview: "ready" }], next: null }
        : { assets: [], next: null });
    }
    if (command === "get_library_facets") return Promise.resolve(facets);
    return Promise.reject(new Error(command));
  });
  const user = userEvent.setup();
  render(<ThemeProvider><App /></ThemeProvider>);
  // Orphans exist, so the first launch opens the Library rather than onboarding.
  expect(await screen.findByText("Your library is empty")).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "View orphaned files (3)" }));
  expect(await screen.findByText("LOST.NEF")).toBeInTheDocument();
});

it("shows images and their details without exposing file paths to image URLs", async () => {
  const page: AssetPageDto = {
    assets: [
      {
        id: "a1",
        name: "IMG_0001.CR2",
        displayPath: "2026/IMG_0001.CR2",
        fileCopies: 2,
        online: true,
        orphaned: false,
        preview: "ready",
      },
    ],
    next: null,
    total: 1,
  };
  invoke.mockImplementation((command: string) => {
    switch (command) {
      case "get_dashboard":
        return Promise.resolve(dashboard({ sources: 1, uniqueImages: 1, fileCopies: 2, duplicateCopies: 1 }));
      case "list_assets":
        return Promise.resolve(page);
      case "get_asset":
        return Promise.resolve({
          id: "a1",
          contentHash: "blake3:ab:12",
          byteLength: 12,
          discoveredAt: "2026-09-24T00:00:00.000Z",
          orphaned: false,
          displayPath: "/photos/2026/IMG_0001.CR2",
          locations: [
            { sourcePath: "/photos", relativePath: "2026/IMG_0001.CR2", byteLength: 12, availability: "online" },
            { sourcePath: "/photos", relativePath: "copy/IMG_0001.CR2", byteLength: 12, availability: "missing" },
          ],
          preview: { ready: true, origin: "embedded", width: 1536, height: 1024, errorKind: null, errorMessage: null },
          metadata: {
            make: "Canon", model: "EOS 5D", lens: null, capturedAt: null, iso: 800,
            shutterSeconds: 0.004, aperture: 2.8, focalLengthMm: 35, rawWidth: 5616, rawHeight: 3744,
          },
          description: "A dog on grass.",
          descriptionEdited: false,
          tags: [
            { display: "buddy", origins: ["user"] },
            { display: "dog", origins: ["lightroom", "ai"] },
          ],
          categories: ["animals"],
        });
      default:
        return Promise.reject(new Error(command));
    }
  });
  render(<ThemeProvider><App /></ThemeProvider>);
  const tile = await screen.findByTitle("2026/IMG_0001.CR2");
  expect(tile.querySelector("img")?.getAttribute("src")).toBe("mochi-preview://localhost/thumb/a1");
  expect(screen.getByText("×2")).toBeInTheDocument();
  await userEvent.click(tile);
  expect(await screen.findByText("Canon EOS 5D")).toBeInTheDocument();
  expect(screen.getByText("1/250 s")).toBeInTheDocument();
  expect(screen.getByText("f/2.8")).toBeInTheDocument();
  expect(screen.getByText("2 locations")).toBeInTheDocument();
  expect(screen.getByText("A dog on grass.")).toBeInTheDocument();
  const tags = within(screen.getByRole("list", { name: "Tags" })).getAllByRole("listitem");
  expect(tags.map((tag) => tag.textContent)).toEqual(["buddyYou", "dogLightroomAI"]);
  expect(within(screen.getByRole("list", { name: "Categories" })).getByText("animals")).toBeInTheDocument();
  expect(screen.getByAltText("Preview").getAttribute("src")).toBe(
    "mochi-preview://localhost/preview/a1",
  );
  expect(await screen.findByText(/1 image · 1 duplicate/)).toBeInTheDocument();

  // The details image opens the full-window viewer over the Library's images.
  await userEvent.click(screen.getByRole("button", { name: "Open full window" }));
  const viewer = screen.getByRole("dialog", { name: "IMG_0001.CR2" });
  expect(within(viewer).getByText("IMG_0001.CR2 · 1 of 1")).toBeInTheDocument();
  await userEvent.keyboard("{Escape}");
  expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  expect(screen.getByText("Canon EOS 5D")).toBeInTheDocument();
});

it("applies the system accent per theme and keeps the built-in one when absent", async () => {
  const root = document.documentElement;
  invoke.mockImplementation((command: string) => {
    if (command === "get_system_accent") {
      return Promise.resolve({ light: { accent: "#005a9e", contrastText: "#ffffff" }, dark: null });
    }
    if (command === "get_dashboard") return Promise.resolve(dashboard({}));
    if (command === "list_sources") return Promise.resolve([]);
    if (command === "list_assets") return Promise.resolve({ assets: [], next: null });
    return Promise.reject(new Error(command));
  });
  render(<ThemeProvider><App /></ThemeProvider>);
  await waitFor(() => expect(root.style.getPropertyValue("--sys-accent-light")).toBe("#005a9e"));
  expect(root.style.getPropertyValue("--sys-accent-contrast-light")).toBe("#ffffff");
  expect(root.style.getPropertyValue("--sys-accent-dark")).toBe("");

  applySystemAccent({ light: null, dark: null });
  expect(root.style.getPropertyValue("--sys-accent-light")).toBe("");
  expect(root.style.getPropertyValue("--sys-accent-contrast-light")).toBe("");
});

it("searches indexed text and clears results when the query changes", async () => {
  const tile = {
    id: "a1", name: "IMG_0001.CR2", displayPath: "oak/IMG_0001.CR2",
    fileCopies: 1, online: true, orphaned: false, preview: "pending" as const,
  };
  invoke.mockImplementation((command: string, args?: { filter?: { query?: string | null } }) => {
    if (command === "get_dashboard") return Promise.resolve(dashboard({ sources: 1, uniqueImages: 1 }));
    if (command === "list_assets") return Promise.resolve({ assets: !args?.filter?.query || args.filter.query === "oak" ? [tile] : [], next: null });
    if (command === "get_library_facets") return Promise.resolve(facets);
    return Promise.reject(new Error(command));
  });
  render(<ThemeProvider><App /></ThemeProvider>);
  const search = screen.getByRole("searchbox", { name: "Search library" });
  expect(await screen.findByTitle("oak/IMG_0001.CR2")).toBeInTheDocument();

  fireEvent.change(search, { target: { value: "oak" } });
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("list_assets", {
    filter: expect.objectContaining({ query: "oak" }), after: null, limit: 200,
  }));
  expect(await screen.findByTitle("oak/IMG_0001.CR2")).toBeInTheDocument();

  fireEvent.change(search, { target: { value: "pine" } });
  expect(await screen.findByText("No images match your filters.")).toBeInTheDocument();
  fireEvent.change(search, { target: { value: "" } });
  expect(await screen.findByTitle("oak/IMG_0001.CR2")).toBeInTheDocument();
});

it("puts Settings last and saves a light theme", async () => {
  invoke.mockImplementation((command: string, args?: { settings?: unknown }) => {
    if (command === "get_dashboard") return Promise.resolve(dashboard({ sources: 1 }));
    if (command === "list_assets") return Promise.resolve({ assets: [], next: null });
    if (command === "get_settings") return Promise.reject(new Error("missing command"));
    if (command === "update_settings") return Promise.resolve(args?.settings);
    return Promise.reject(new Error(command));
  });
  render(<ThemeProvider><App /></ThemeProvider>);
  const nav = screen.getByRole("navigation", { name: "Sections" });
  expect([...nav.querySelectorAll("button")].at(-1)).toHaveTextContent("Settings");
  await userEvent.click(screen.getByRole("button", { name: "Settings" }));
  expect(screen.getByRole("heading", { name: "Appearance" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Settings" })).toHaveAttribute("aria-current", "page");
  await userEvent.click(screen.getByRole("radio", { name: "Light" }));
  expect(document.documentElement).toHaveAttribute("data-theme", "light");
  expect(localStorage.getItem("mochi.theme")).toBe("light");
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("update_settings", {
    settings: { theme: "light", language: "system", backend: "cpu", activeModelProfile: null, analysisPaused: false },
  }));
});

it("switches the interface to Spanish and saves the choice", async () => {
  invoke.mockImplementation((command: string, args?: { settings?: unknown }) => {
    if (command === "get_dashboard") return Promise.resolve(dashboard({ sources: 1 }));
    if (command === "list_assets") return Promise.resolve({ assets: [], next: null });
    if (command === "get_settings") return Promise.reject(new Error("missing command"));
    if (command === "update_settings") return Promise.resolve(args?.settings);
    return Promise.reject(new Error(command));
  });
  render(<ThemeProvider><App /></ThemeProvider>);
  await userEvent.click(screen.getByRole("button", { name: "Settings" }));
  await userEvent.click(screen.getByRole("radio", { name: "Español" }));
  expect(screen.getByRole("heading", { name: "Ajustes" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Biblioteca" })).toBeInTheDocument();
  expect(document.documentElement).toHaveAttribute("lang", "es");
  expect(localStorage.getItem("mochi.language")).toBe("es");
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("update_settings", {
    settings: { theme: "system", language: "es", backend: "cpu", activeModelProfile: null, analysisPaused: false },
  }));
  await userEvent.click(screen.getByRole("radio", { name: "English" }));
  expect(screen.getByRole("button", { name: "Library" })).toBeInTheDocument();
});

it("follows a saved language and explains the name in About", async () => {
  invoke.mockImplementation((command: string) => {
    if (command === "get_dashboard") return Promise.resolve(dashboard({ sources: 1 }));
    if (command === "list_assets") return Promise.resolve({ assets: [], next: null });
    if (command === "get_settings") return Promise.resolve({
      theme: "system", language: "es", backend: "cpu", activeModelProfile: null, analysisPaused: false,
    });
    if (command === "open_support_page") return Promise.resolve(null);
    return Promise.reject(new Error(command));
  });
  render(<ThemeProvider><App /></ThemeProvider>);
  await userEvent.click(await screen.findByRole("button", { name: "Ajustes" }));
  expect(screen.getByRole("heading", { name: "Acerca de" })).toBeInTheDocument();
  expect(screen.getByText(/mochuelo/)).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Apoyar en Ko-fi" }));
  expect(invoke).toHaveBeenCalledWith("open_support_page", undefined);
});

it("reconciles the cached theme with saved settings", async () => {
  localStorage.setItem("mochi.theme", "light");
  invoke.mockImplementation((command: string) => {
    if (command === "get_dashboard") return Promise.resolve(dashboard({ sources: 1 }));
    if (command === "list_assets") return Promise.resolve({ assets: [], next: null });
    if (command === "get_settings") return Promise.resolve({
      theme: "dark", backend: "cuda", activeModelProfile: "model-1", analysisPaused: true,
    });
    return Promise.reject(new Error(command));
  });
  render(<ThemeProvider><App /></ThemeProvider>);
  await waitFor(() => expect(document.documentElement).toHaveAttribute("data-theme", "dark"));
  expect(localStorage.getItem("mochi.theme")).toBe("dark");
  await userEvent.click(screen.getByRole("button", { name: "Settings" }));
  expect(screen.getByRole("radio", { name: "Dark" })).toBeChecked();
});

it("closes Dialog with Escape and restores opener focus", async () => {
  function Example() {
    const [open, setOpen] = useState(false);
    return <><button onClick={() => setOpen(true)}>Open</button>
      {open && <Dialog title="Confirm" onClose={() => setOpen(false)}>
        <button>Inside</button>
      </Dialog>}</>;
  }
  render(<Example />);
  const opener = screen.getByRole("button", { name: "Open" });
  await userEvent.click(opener);
  expect(screen.getByRole("dialog", { name: "Confirm" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Close dialog" })).toHaveFocus();
  await userEvent.tab({ shift: true });
  expect(screen.getByRole("button", { name: "Inside" })).toHaveFocus();
  await userEvent.tab();
  expect(screen.getByRole("button", { name: "Close dialog" })).toHaveFocus();
  await userEvent.keyboard("{Escape}");
  expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  expect(opener).toHaveFocus();
  await userEvent.click(opener);
  const backdrop = screen.getByRole("dialog").parentElement;
  if (backdrop === null) throw new Error("Dialog backdrop is missing");
  await userEvent.click(backdrop);
  expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
});

it("accepts an autocomplete suggestion with arrow keys", async () => {
  const suggest = vi.fn(async () => ["forest", "fern"]);
  function Example() {
    const [tags, setTags] = useState<string[]>([]);
    return <TagInput value={tags} onChange={setTags} suggest={suggest} />;
  }
  render(<Example />);
  await userEvent.type(screen.getByRole("combobox", { name: "Add tag" }), "f");
  expect(await screen.findByRole("option", { name: "forest" })).toBeInTheDocument();
  await userEvent.keyboard("{ArrowDown}{Enter}");
  expect(screen.getByText("forest")).toBeInTheDocument();
});

it("shows and dismisses an actionable toast", async () => {
  const action = vi.fn();
  function Example() {
    const { showToast } = useToast();
    return <button onClick={() => showToast({ message: "Saved", action: {
      label: "Open", onClick: action,
    } })}>Show</button>;
  }
  render(<ToastProvider><Example /></ToastProvider>);
  await userEvent.click(screen.getByRole("button", { name: "Show" }));
  expect(screen.getByText("Saved")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Open" }));
  expect(action).toHaveBeenCalledOnce();
  expect(screen.queryByText("Saved")).not.toBeInTheDocument();
});

it("adds, deduplicates, and removes tags", async () => {
  function Example() {
    const [tags, setTags] = useState<string[]>([]);
    return <TagInput value={tags} onChange={setTags} />;
  }
  render(<Example />);
  const input = screen.getByRole("textbox", { name: "Add tag" });
  await userEvent.type(input, " Oak {Enter}oak{Enter}pine,");
  expect(screen.getByText("Oak")).toBeInTheDocument();
  expect(screen.getByText("pine")).toBeInTheDocument();
  expect(screen.getAllByRole("button", { name: /^Remove/ })).toHaveLength(2);
  await userEvent.click(screen.getByRole("button", { name: "Remove Oak" }));
  expect(screen.queryByText("Oak")).not.toBeInTheDocument();
  await userEvent.click(input);
  await userEvent.keyboard("{Backspace}");
  expect(screen.queryByText("pine")).not.toBeInTheDocument();
});

it("passes shift selection from AssetGrid checkbox without opening tile", async () => {
  const onOpen = vi.fn();
  const onToggleSelect = vi.fn();
  render(<AssetGrid assets={[{ id: "a1", name: "Oak.CR2", displayPath: "Oak.CR2",
    fileCopies: 1, online: true, orphaned: false, preview: "pending" }]} hasMore={false}
    loadMore={() => undefined} onOpen={onOpen} selectedIds={new Set()}
    onToggleSelect={onToggleSelect} />);
  fireEvent.click(screen.getByRole("checkbox", { name: "Select Oak.CR2" }), { shiftKey: true });
  expect(onToggleSelect).toHaveBeenCalledWith("a1", { shiftKey: true });
  expect(onOpen).not.toHaveBeenCalled();
});

const twoTiles = ["a1", "a2"].map((id) => ({ id, name: `${id}.CR2`, displayPath: `${id}.CR2`,
  fileCopies: 1, online: true, orphaned: false, preview: "pending" as const }));

it("selects photos like a file manager without opening them", async () => {
  const tiles = ["a1", "a2", "a3", "a4"].map((id) => ({ id, name: `${id}.CR2`, displayPath: `${id}.CR2`,
    fileCopies: 1, online: true, orphaned: false, preview: "pending" as const }));
  invoke.mockImplementation((command: string) => {
    if (command === "get_dashboard") return Promise.resolve(dashboard({ sources: 1, uniqueImages: 4 }));
    if (command === "list_assets") return Promise.resolve({ assets: tiles, next: null });
    if (command === "get_library_facets") return Promise.resolve(facets);
    return Promise.reject(new Error(command));
  });
  render(<ThemeProvider><App /></ThemeProvider>);
  const box = (id: string) => screen.getByRole("checkbox", { name: `Select ${id}.CR2` });
  const tile = (id: string) => screen.getByText(`${id}.CR2`);
  const checked = () => tiles.filter(({ id }) => (box(id) as HTMLInputElement).checked).map(({ id }) => id);
  fireEvent.click(await screen.findByRole("checkbox", { name: "Select a1.CR2" }));
  fireEvent.click(tile("a2"), { ctrlKey: true });
  expect(checked()).toEqual(["a1", "a2"]);
  fireEvent.click(tile("a4"), { shiftKey: true });
  expect(checked()).toEqual(["a1", "a2", "a3", "a4"]);
  // Unticking one selected photo keeps the rest of the selection.
  fireEvent.click(box("a3"));
  expect(checked()).toEqual(["a1", "a2", "a4"]);
  expect(screen.getByText("3 selected")).toBeInTheDocument();
  // The anchor click deselected, so a shift range deselects too.
  fireEvent.click(box("a1"), { shiftKey: true });
  expect(checked()).toEqual(["a4"]);
  expect(invoke).not.toHaveBeenCalledWith("get_asset", expect.anything());
});

it("creates a group from selected tiles and opens it from the toast", async () => {
  invoke.mockImplementation((command: string) => {
    if (command === "get_dashboard") return Promise.resolve(dashboard({ sources: 1, uniqueImages: 2 }));
    if (command === "list_assets") return Promise.resolve({ assets: twoTiles, next: null });
    if (command === "get_library_facets") return Promise.resolve(facets);
    if (command === "list_keywords") return Promise.resolve([]);
    if (command === "create_group") return Promise.resolve("g1");
    if (command === "get_group") return Promise.resolve({ id: "g1", name: "Favorites", memberCount: 2,
      manualTags: ["keepers"], inheritedTags: [], createdAt: "", updatedAt: "" });
    if (command === "list_group_assets") return Promise.resolve({ assets: twoTiles, next: null });
    return Promise.reject(new Error(command));
  });
  render(<ThemeProvider><App /></ThemeProvider>);
  await screen.findByRole("checkbox", { name: "Select a1.CR2" });
  await userEvent.click(screen.getByRole("checkbox", { name: "Select a1.CR2" }));
  await userEvent.click(screen.getByRole("checkbox", { name: "Select a2.CR2" }));
  expect(screen.getByText("2 selected")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Create group" }));
  await userEvent.type(screen.getByRole("textbox", { name: "Group name" }), " Favorites ");
  await userEvent.type(screen.getByRole("combobox", { name: "Add group tag" }), "keepers{Enter}");
  const submit = screen.getByRole("dialog").querySelector("button.primary");
  if (!submit) throw new Error("Create group submit missing");
  await userEvent.click(submit);
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("create_group", {
    name: "Favorites", assetIds: ["a1", "a2"], tags: ["keepers"],
  }));
  expect(screen.getByText("Group created")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Open group" }));
  expect(await screen.findByRole("heading", { name: "Favorites" })).toBeInTheDocument();
});

it("filters by camera and clears all active filters", async () => {
  invoke.mockImplementation((command: string) => {
    if (command === "get_dashboard") return Promise.resolve(dashboard({ sources: 1, uniqueImages: 2 }));
    if (command === "list_assets") return Promise.resolve({ assets: twoTiles, next: null });
    if (command === "get_library_facets") return Promise.resolve(facets);
    return Promise.reject(new Error(command));
  });
  render(<ThemeProvider><App /></ThemeProvider>);
  await userEvent.click(await screen.findByRole("checkbox", { name: /EOS 5D/ }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("list_assets", {
    filter: expect.objectContaining({ cameraModels: ["EOS 5D"] }), after: null, limit: 200,
  }));
  expect(screen.getByRole("button", { name: "Remove EOS 5D" })).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Clear all" }));
  await waitFor(() => expect(invoke).toHaveBeenLastCalledWith("list_assets", expect.objectContaining({
    filter: expect.objectContaining({ cameraModels: [] }),
  })));
});

it("keeps applied filters across views and never restores cleared ones", async () => {
  invoke.mockImplementation((command: string) => {
    if (command === "get_dashboard") return Promise.resolve(dashboard({ sources: 1, uniqueImages: 2 }));
    if (command === "list_assets") return Promise.resolve({ assets: twoTiles, next: null });
    if (command === "get_library_facets") return Promise.resolve(facets);
    if (command === "list_groups") return Promise.resolve({ groups: [], next: null });
    if (command === "list_sources") return Promise.resolve([]);
    return Promise.reject(new Error(command));
  });
  render(<ThemeProvider><App /></ThemeProvider>);
  await userEvent.click(await screen.findByRole("checkbox", { name: /EOS 5D/ }));
  await userEvent.click(screen.getByRole("button", { name: "Groups" }));
  await userEvent.click(screen.getByRole("button", { name: "Library" }));
  expect(await screen.findByRole("button", { name: "Remove EOS 5D" })).toBeInTheDocument();
  expect(screen.getByRole("checkbox", { name: /EOS 5D/ })).toBeChecked();

  await userEvent.click(screen.getByRole("button", { name: "Clear all" }));
  await userEvent.click(screen.getByRole("button", { name: "Groups" }));
  invoke.mockClear();
  await userEvent.click(screen.getByRole("button", { name: "Library" }));
  expect(await screen.findByRole("checkbox", { name: /EOS 5D/ })).not.toBeChecked();
  expect(screen.queryByRole("button", { name: "Remove EOS 5D" })).not.toBeInTheDocument();
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("list_assets", expect.objectContaining({
    filter: expect.objectContaining({ cameraModels: [], groupId: null }),
  })));
  expect(invoke).not.toHaveBeenCalledWith("list_assets", expect.objectContaining({
    filter: expect.objectContaining({ cameraModels: ["EOS 5D"] }),
  }));
});

it("clears a group filter opened from Groups for good", async () => {
  invoke.mockImplementation((command: string) => {
    if (command === "get_dashboard") return Promise.resolve(dashboard({ sources: 1, uniqueImages: 2 }));
    if (command === "list_assets") return Promise.resolve({ assets: twoTiles, next: null });
    if (command === "get_library_facets") return Promise.resolve(facets);
    if (command === "list_groups") return Promise.resolve({ groups: [{ id: "g1", name: "Favorites",
      memberCount: 2, coverAssetId: null, manualTags: [] }], next: null });
    if (command === "get_group") return Promise.resolve({ id: "g1", name: "Favorites", memberCount: 2,
      manualTags: [], inheritedTags: [], createdAt: "", updatedAt: "" });
    if (command === "list_group_assets") return Promise.resolve({ assets: twoTiles, next: null });
    return Promise.reject(new Error(command));
  });
  render(<ThemeProvider><App /></ThemeProvider>);
  await userEvent.click(screen.getByRole("button", { name: "Groups" }));
  await userEvent.click(await screen.findByRole("button", { name: /Favorites/ }));
  await userEvent.click(await screen.findByRole("button", { name: "Show in Library" }));
  await userEvent.click(await screen.findByRole("button", { name: "Clear all" }));
  await userEvent.click(screen.getByRole("button", { name: "Activity" }));
  invoke.mockClear();
  await userEvent.click(screen.getByRole("button", { name: "Library" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("list_assets", expect.objectContaining({
    filter: expect.objectContaining({ groupId: null }),
  })));
  expect(screen.queryByRole("button", { name: "Remove Group: Favorites" })).not.toBeInTheDocument();
});

it("shows manual and inherited group tags and renames a group", async () => {
  let name = "Favorites";
  invoke.mockImplementation((command: string, args?: { name?: string }) => {
    if (command === "get_dashboard") return Promise.resolve(dashboard({ sources: 1 }));
    if (command === "list_assets") return Promise.resolve({ assets: [], next: null });
    if (command === "get_library_facets") return Promise.resolve(facets);
    if (command === "list_groups") return Promise.resolve({ groups: [{ id: "g1", name,
      memberCount: 2, coverAssetId: null, manualTags: ["keepers"] }], next: null });
    if (command === "get_group") return Promise.resolve({ id: "g1", name,
      memberCount: 2, manualTags: ["keepers"], inheritedTags: [{ keyword: "forest", memberCount: 1 }],
      createdAt: "", updatedAt: "" });
    if (command === "list_group_assets") return Promise.resolve({ assets: [], next: null });
    if (command === "rename_group") { name = args?.name ?? name; return Promise.resolve(null); }
    return Promise.reject(new Error(command));
  });
  render(<ThemeProvider><App /></ThemeProvider>);
  await userEvent.click(screen.getByRole("button", { name: "Groups" }));
  await userEvent.click(await screen.findByRole("button", { name: /Favorites/ }));
  expect(await screen.findByText("keepers")).toBeInTheDocument();
  expect(screen.getByTitle("From 1 of 2 images")).toHaveTextContent("forest");
  await userEvent.click(screen.getByRole("button", { name: "Rename" }));
  const input = screen.getByRole("textbox", { name: "Group name" });
  await userEvent.clear(input);
  await userEvent.type(input, "Best{Enter}");
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("rename_group", { id: "g1", name: "Best" }));
  expect(await screen.findByRole("heading", { name: "Best" })).toBeInTheDocument();
});

it("opens a group in Lightroom Classic and says what was left out", async () => {
  let status = "unsupported";
  invoke.mockImplementation((command: string) => {
    if (command === "get_dashboard") return Promise.resolve(dashboard({ sources: 1 }));
    if (command === "list_assets") return Promise.resolve({ assets: [], next: null });
    if (command === "get_library_facets") return Promise.resolve(facets);
    if (command === "list_groups") return Promise.resolve({ groups: [{ id: "g1", name: "Trip",
      memberCount: 3, coverAssetId: null, manualTags: [] }], next: null });
    if (command === "get_group") return Promise.resolve({ id: "g1", name: "Trip",
      memberCount: 3, manualTags: [], inheritedTags: [], createdAt: "", updatedAt: "" });
    if (command === "list_group_assets") return Promise.resolve({ assets: [], next: null });
    if (command === "get_lightroom_plugin") return Promise.resolve({ status });
    if (command === "open_group_in_lightroom") return Promise.resolve({
      sent: 2, offline: 1, missing: 0, unrepresentable: 0, lightroomStarted: true });
    return Promise.reject(new Error(command));
  });
  const { unmount } = render(<ThemeProvider><App /></ThemeProvider>);
  await userEvent.click(screen.getByRole("button", { name: "Groups" }));
  await userEvent.click(await screen.findByRole("button", { name: /Trip/ }));
  expect(await screen.findByRole("heading", { name: "Trip" })).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Open in Lightroom Classic" })).not.toBeInTheDocument();
  unmount();

  status = "installed";
  render(<ThemeProvider><App /></ThemeProvider>);
  await userEvent.click(screen.getByRole("button", { name: "Groups" }));
  await userEvent.click(await screen.findByRole("button", { name: /Trip/ }));
  await userEvent.click(await screen.findByRole("button", { name: "Open in Lightroom Classic" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("open_group_in_lightroom", { id: "g1" }));
  expect(await screen.findByText(
    "Sent 2 images to Lightroom Classic. Left out: 1 image in disconnected folders.")).toBeInTheDocument();
});

it("opens a group in LightCraft when it is installed, with progress and stop", async () => {
  let installed = false;
  let finish: (value: unknown) => void = () => undefined;
  invoke.mockImplementation((command: string) => {
    if (command === "get_dashboard") return Promise.resolve(dashboard({ sources: 1 }));
    if (command === "list_assets") return Promise.resolve({ assets: [], next: null });
    if (command === "get_library_facets") return Promise.resolve(facets);
    if (command === "list_groups") return Promise.resolve({ groups: [{ id: "g1", name: "Trip",
      memberCount: 3, coverAssetId: null, manualTags: [] }], next: null });
    if (command === "get_group") return Promise.resolve({ id: "g1", name: "Trip",
      memberCount: 3, manualTags: [], inheritedTags: [], createdAt: "", updatedAt: "" });
    if (command === "list_group_assets") return Promise.resolve({ assets: [], next: null });
    if (command === "get_lightcraft") return Promise.resolve({ installed });
    if (command === "open_group_in_lightcraft") return new Promise((resolve) => { finish = resolve; });
    if (command === "cancel_lightcraft_handoff") return Promise.resolve(null);
    return Promise.reject(new Error(command));
  });
  const { unmount } = render(<ThemeProvider><App /></ThemeProvider>);
  await userEvent.click(screen.getByRole("button", { name: "Groups" }));
  await userEvent.click(await screen.findByRole("button", { name: /Trip/ }));
  expect(await screen.findByRole("heading", { name: "Trip" })).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Open in LightCraft" })).not.toBeInTheDocument();
  unmount();

  installed = true;
  render(<ThemeProvider><App /></ThemeProvider>);
  await userEvent.click(screen.getByRole("button", { name: "Groups" }));
  await userEvent.click(await screen.findByRole("button", { name: /Trip/ }));
  await userEvent.click(await screen.findByRole("button", { name: "Open in LightCraft" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("open_group_in_lightcraft", { id: "g1" }));
  act(() => listeners.get("lightcraft-progress")?.({ payload: { groupId: "g1", done: 2, total: 3 } }));
  expect(await screen.findByRole("button", { name: "Sending to LightCraft… 2 of 3" })).toBeDisabled();
  await userEvent.click(screen.getByRole("button", { name: "Stop sending" }));
  expect(invoke).toHaveBeenCalledWith("cancel_lightcraft_handoff", undefined);
  expect(screen.getByRole("button", { name: "Stopping…" })).toBeDisabled();
  act(() => finish({ added: 2, alreadyThere: 0, failed: 0, offline: 1, missing: 0, unrepresentable: 0,
    lightcraftStarted: true, cancelled: true }));
  expect(await screen.findByText(
    "Stopped. LightCraft album updated: added 2 images. Left out: 1 image in disconnected folders."))
    .toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Open in LightCraft" })).toBeEnabled();
});

it("adds a selection to an existing group and opens the group filter", async () => {
  invoke.mockImplementation((command: string) => {
    if (command === "get_dashboard") return Promise.resolve(dashboard({ sources: 1, uniqueImages: 2 }));
    if (command === "list_assets") return Promise.resolve({ assets: twoTiles, next: null });
    if (command === "get_library_facets") return Promise.resolve(facets);
    if (command === "list_groups") return Promise.resolve({ groups: [{ id: "g1", name: "Favorites",
      memberCount: 2, coverAssetId: null, manualTags: [] }], next: null });
    if (command === "add_to_group") return Promise.resolve(null);
    if (command === "get_group") return Promise.resolve({ id: "g1", name: "Favorites", memberCount: 2,
      manualTags: [], inheritedTags: [], createdAt: "", updatedAt: "" });
    if (command === "list_group_assets") return Promise.resolve({ assets: twoTiles, next: null });
    return Promise.reject(new Error(command));
  });
  render(<ThemeProvider><App /></ThemeProvider>);
  await userEvent.click(await screen.findByRole("checkbox", { name: "Select a1.CR2" }));
  await userEvent.click(screen.getByRole("button", { name: "Add to group" }));
  const addDialog = await screen.findByRole("dialog", { name: "Add to group" });
  const addSubmit = addDialog.querySelector("button.primary");
  if (!addSubmit) throw new Error("Add to group submit missing");
  await userEvent.click(addSubmit);
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("add_to_group", { id: "g1", assetIds: ["a1"] }));
  await userEvent.click(screen.getByRole("button", { name: "Open group" }));
  await userEvent.click(await screen.findByRole("button", { name: "Show in Library" }));
  expect(await screen.findByRole("button", { name: "Remove Group: Favorites" })).toBeInTheDocument();
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("list_assets", {
    filter: expect.objectContaining({ groupId: "g1" }), after: null, limit: 200,
  }));
});

it("hides filter options with no matches unless they are selected", async () => {
  invoke.mockImplementation((command: string) => {
    if (command === "list_assets") return Promise.resolve({ assets: [], next: null });
    if (command === "get_library_facets") return Promise.resolve({
      ...facets,
      years: [{ id: "2026", label: "2026", count: 2 }],
      months: [{ id: "2026-03", label: "2026-03", count: 2 }],
      lenses: [{ id: "FE 85", label: "FE 85", count: 2 }, { id: "RF 50", label: "RF 50", count: 0 },
        { id: "EF 35", label: "EF 35", count: 0 }],
      iso: [{ id: "iso-0-200", label: "ISO 200 or lower", count: 2 }],
    } satisfies LibraryFacetsDto);
    return Promise.reject(new Error(command));
  });
  render(<ThemeProvider><ToastProvider>
    <LibraryView dashboard={dashboard({ sources: 1, uniqueImages: 2 })}
      initialFilter={{ ...emptyFilter(), lenses: ["RF 50"] }} onFilterChange={() => undefined}
      onOpenGroup={() => undefined} onOpenActivity={() => undefined} onOpenFolders={() => undefined} />
  </ToastProvider></ThemeProvider>);
  expect(await screen.findByText("FE 85")).toBeInTheDocument();
  expect(screen.getByRole("checkbox", { name: /RF 50/ })).toBeChecked();
  expect(screen.queryByText("EF 35")).not.toBeInTheDocument();
  expect(screen.getByText("ISO 200 or lower")).toBeInTheDocument();
  // Sections with nothing to offer disappear.
  expect(screen.queryByRole("heading", { name: "Aperture" })).not.toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Expand 2026" }));
  expect(screen.getByText("March")).toBeInTheDocument();
});

it("refreshes stale filter counts when the index is ready without dimming them", async () => {
  let stale = true;
  invoke.mockImplementation((command: string) => {
    if (command === "list_assets") return Promise.resolve({ assets: [], next: null });
    if (command === "get_library_facets") return Promise.resolve({ ...facets, stale });
    return Promise.reject(new Error(command));
  });
  render(<ThemeProvider><ToastProvider>
    <LibraryView dashboard={dashboard({ sources: 1, uniqueImages: 2 })}
      initialFilter={emptyFilter()} onFilterChange={() => undefined}
      onOpenGroup={() => undefined} onOpenActivity={() => undefined} onOpenFolders={() => undefined} />
  </ToastProvider></ThemeProvider>);
  await screen.findByText("EOS 5D");
  const panel = screen.getByText("Filters").closest("details");
  // Stale counts still apply the current filter; only library changes are pending.
  await waitFor(() => expect(panel).toHaveAttribute("aria-busy", "false"));
  const calls = invoke.mock.calls.filter(([command]) => command === "get_library_facets").length;
  stale = false;
  await waitFor(() => expect(listeners.has("facets-ready")).toBe(true));
  listeners.get("facets-ready")?.({ payload: null });
  await waitFor(() => expect(invoke.mock.calls.filter(([command]) => command === "get_library_facets").length)
    .toBeGreaterThan(calls));
  await waitFor(() => expect(screen.getByText("EOS 5D")).toBeInTheDocument());
  expect(panel).not.toHaveClass("updating");
});

it("marks filter counts as updating until the counts for a new selection arrive", async () => {
  let release: (value: LibraryFacetsDto) => void = () => undefined;
  invoke.mockImplementation((command: string, args?: { filter?: { cameraModels: string[] } }) => {
    if (command === "list_assets") return Promise.resolve({ assets: [], next: null });
    if (command === "get_library_facets") {
      if ((args?.filter?.cameraModels.length ?? 0) === 0) return Promise.resolve(facets);
      return new Promise<LibraryFacetsDto>((resolve) => { release = resolve; });
    }
    return Promise.reject(new Error(command));
  });
  render(<ThemeProvider><ToastProvider>
    <LibraryView dashboard={dashboard({ sources: 1, uniqueImages: 2 })}
      initialFilter={emptyFilter()} onFilterChange={() => undefined}
      onOpenGroup={() => undefined} onOpenActivity={() => undefined} onOpenFolders={() => undefined} />
  </ToastProvider></ThemeProvider>);
  await screen.findByText("EOS 5D");
  const panel = screen.getByText("Filters").closest("details");
  await waitFor(() => expect(panel).toHaveAttribute("aria-busy", "false"));
  await userEvent.click(screen.getByRole("checkbox", { name: /EOS 5D/ }));
  expect(panel).toHaveAttribute("aria-busy", "true");
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("get_library_facets",
    { filter: expect.objectContaining({ cameraModels: ["EOS 5D"] }) }));
  release({ ...facets, cameraModels: [{ id: "EOS 5D", label: "EOS 5D", count: 1 }] });
  await waitFor(() => expect(panel).toHaveAttribute("aria-busy", "false"));
});

it("shows only the selected year when the counts contain nothing else", async () => {
  invoke.mockImplementation((command: string) => {
    if (command === "list_assets") return Promise.resolve({ assets: [], next: null });
    if (command === "get_library_facets") return Promise.resolve({
      ...facets, years: [{ id: "2024", label: "2024", count: 2 }],
    } satisfies LibraryFacetsDto);
    return Promise.reject(new Error(command));
  });
  render(<ThemeProvider><ToastProvider>
    <LibraryView dashboard={dashboard({ sources: 1, uniqueImages: 2 })}
      initialFilter={{ ...emptyFilter(), years: [2024] }} onFilterChange={() => undefined}
      onOpenGroup={() => undefined} onOpenActivity={() => undefined} onOpenFolders={() => undefined} />
  </ToastProvider></ThemeProvider>);
  expect(await screen.findByRole("checkbox", { name: /2024/ })).toBeChecked();
  expect(screen.queryByText("2025")).not.toBeInTheDocument();
  expect(screen.queryByText("2026")).not.toBeInTheDocument();
});

it("restores and stores the filter pane width", async () => {
  localStorage.setItem("mochi.layout.filterWidth", "300");
  invoke.mockImplementation((command: string) => {
    if (command === "list_assets") return Promise.resolve({ assets: [], next: null });
    if (command === "get_library_facets") return Promise.resolve(facets);
    return Promise.reject(new Error(command));
  });
  render(<ThemeProvider><ToastProvider>
    <LibraryView dashboard={dashboard({ sources: 1, uniqueImages: 2 })}
      initialFilter={emptyFilter()} onFilterChange={() => undefined}
      onOpenGroup={() => undefined} onOpenActivity={() => undefined} onOpenFolders={() => undefined} />
  </ToastProvider></ThemeProvider>);
  await screen.findByText("EOS 5D");
  const handle = screen.getByRole("separator", { name: "Resize filters" });
  expect(handle).toHaveAttribute("aria-valuenow", "300");
  expect(handle.parentElement).toHaveStyle({ width: "300px" });
  fireEvent.keyDown(handle, { key: "ArrowRight" });
  expect(handle.parentElement).toHaveStyle({ width: "316px" });
  expect(localStorage.getItem("mochi.layout.filterWidth")).toBe("316");
});

it("grows the detail pane leftward and keeps its width", () => {
  invoke.mockImplementation(() => new Promise(() => undefined));
  const { unmount } = render(<AssetPanel assetId="a" version={0} onClose={() => undefined} />);
  const handle = screen.getByRole("separator", { name: "Resize details" });
  expect(handle).toHaveAttribute("aria-valuenow", "380");
  fireEvent.keyDown(handle, { key: "ArrowLeft" });
  expect(handle.parentElement).toHaveStyle({ width: "396px" });
  unmount();
  render(<AssetPanel assetId="b" version={0} onClose={() => undefined} />);
  expect(screen.getByRole("separator", { name: "Resize details" })).toHaveAttribute("aria-valuenow", "396");
});

const renderShell = () => {
  invoke.mockImplementation((command: string) => {
    if (command === "get_dashboard") return Promise.resolve(dashboard({ sources: 1, uniqueImages: 1234 }));
    if (command === "list_assets") return Promise.resolve({ assets: [], next: null });
    if (command === "get_library_facets") return Promise.resolve(facets);
    return Promise.reject(new Error(command));
  });
  return render(<ThemeProvider><App /></ThemeProvider>);
};

it("collapses the sidebar to an icon rail that keeps accessible names", async () => {
  const { unmount } = renderShell();
  const nav = screen.getByRole("navigation", { name: "Sections" });
  await userEvent.click(screen.getByRole("button", { name: "Collapse sidebar" }));
  expect(nav).not.toHaveTextContent("Library");
  for (const name of ["Library", "Groups", "Folders", "Activity", "Settings"]) {
    expect(screen.getByRole("button", { name })).toHaveAttribute("title", name);
  }
  expect(screen.queryByRole("separator", { name: "Resize sidebar" })).not.toBeInTheDocument();
  expect(document.querySelector(".shell")).toHaveClass("nav-collapsed");
  expect((document.querySelector(".shell") as HTMLElement).style.getPropertyValue("--nav-width")).toBe("56px");
  expect(localStorage.getItem("mochi.layout.navCollapsed")).toBe("true");
  unmount();

  renderShell();
  await userEvent.click(screen.getByRole("button", { name: "Expand sidebar" }));
  expect(screen.getByRole("navigation", { name: "Sections" })).toHaveTextContent("Library");
  expect(screen.getByRole("button", { name: "Library" })).not.toHaveAttribute("title");
});

it("restores and stores the sidebar width", () => {
  localStorage.setItem("mochi.layout.navWidth", "260");
  renderShell();
  const shell = document.querySelector(".shell") as HTMLElement;
  expect(shell.style.getPropertyValue("--nav-width")).toBe("260px");
  const handle = screen.getByRole("separator", { name: "Resize sidebar" });
  fireEvent.keyDown(handle, { key: "ArrowRight" });
  expect(shell.style.getPropertyValue("--nav-width")).toBe("276px");
  expect(localStorage.getItem("mochi.layout.navWidth")).toBe("276");
});

it("resizes thumbnails from the Library and remembers the size", async () => {
  localStorage.setItem("mochi.layout.tileSize", "200");
  invoke.mockImplementation((command: string) => {
    if (command === "list_assets") return Promise.resolve({ assets: [], next: null });
    if (command === "get_library_facets") return Promise.resolve(facets);
    return Promise.reject(new Error(command));
  });
  render(<ThemeProvider><ToastProvider>
    <LibraryView dashboard={dashboard({ sources: 1, uniqueImages: 2 })}
      initialFilter={emptyFilter()} onFilterChange={() => undefined}
      onOpenGroup={() => undefined} onOpenActivity={() => undefined} onOpenFolders={() => undefined} />
  </ToastProvider></ThemeProvider>);
  await screen.findByText("EOS 5D");
  const slider = screen.getByRole("slider", { name: "Thumbnail size" });
  expect((slider as HTMLInputElement).value).toBe("200");
  fireEvent.change(slider, { target: { value: "240" } });
  expect((document.querySelector(".grid-scroller") as HTMLElement).style.getPropertyValue("--tile")).toBe("240px");
  expect(localStorage.getItem("mochi.layout.tileSize")).toBe("240");
});

it("shows a compact image count in the collapsed rail", async () => {
  localStorage.setItem("mochi.layout.navCollapsed", "true");
  invoke.mockImplementation((command: string) => {
    if (command === "get_dashboard") return Promise.resolve(dashboard({ sources: 1, uniqueImages: 123456 }));
    if (command === "list_assets") return Promise.resolve({ assets: [], next: null });
    if (command === "get_library_facets") return Promise.resolve(facets);
    return Promise.reject(new Error(command));
  });
  render(<ThemeProvider><App /></ThemeProvider>);
  expect(await screen.findByTitle("123,456 images")).toHaveTextContent(/^123K$/);
});

it("lists detected sequences, opens one in capture order, and groups it", async () => {
  const frames = ["f1", "f2", "f3"];
  const summary = {
    id: "f1", camera: "Sony ILCE-7M3", lens: "FE 24mm", focalLengthMm: 24,
    startedAt: Date.UTC(2026, 6, 15, 2, 49, 13) / 1000, endedAt: Date.UTC(2026, 6, 15, 3, 39, 58) / 1000,
    frameCount: 229, intervalSeconds: 13, shortestShutterSeconds: 13, longestShutterSeconds: 13,
    coverAssetId: "f2",
  };
  invoke.mockImplementation((command: string, args?: { ids?: string[] }) => {
    if (command === "get_dashboard") return Promise.resolve(dashboard({ sources: 1, uniqueImages: 3 }));
    if (command === "list_assets") return Promise.resolve({ assets: [], next: null, total: 0 });
    if (command === "get_library_facets") return Promise.resolve(facets);
    if (command === "list_sequences") return Promise.resolve([summary]);
    if (command === "get_sequence") return Promise.resolve({ summary, assetIds: frames });
    if (command === "list_assets_by_id") return Promise.resolve((args?.ids ?? []).map((id) => ({
      id, name: `${id}.ARW`, displayPath: `${id}.ARW`, fileCopies: 1, online: true,
      preview: "ready", orphaned: false })));
    if (command === "create_group") return Promise.resolve("g1");
    return Promise.reject(new Error(command));
  });
  render(<ThemeProvider><App /></ThemeProvider>);
  await userEvent.click(await screen.findByRole("button", { name: "Sequences" }));
  const card = await screen.findByRole("button", { name: /2026-07-15 02:49/ });
  expect(card).toHaveTextContent("229 photos · every 13 s · 51 min");
  expect(card).toHaveTextContent("Sony ILCE-7M3");
  await userEvent.click(card);
  expect(await screen.findByRole("heading", { name: "2026-07-15 02:49" })).toBeInTheDocument();
  const names = (await screen.findAllByText(/^f\d\.ARW$/)).map((element) => element.textContent);
  expect(names).toEqual(["f1.ARW", "f2.ARW", "f3.ARW"]);
  expect(invoke).toHaveBeenCalledWith("list_assets_by_id", { ids: frames });
  await userEvent.click(screen.getByRole("button", { name: "Create group" }));
  const submit = screen.getByRole("dialog").querySelector("button.primary");
  if (!submit) throw new Error("Create group submit missing");
  await userEvent.click(submit);
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("create_group", {
    name: "Sequence 2026-07-15 02:49", assetIds: frames, tags: [],
  }));
  expect(screen.getByText("Group created")).toBeInTheDocument();
});

it("shows Duplicates only when copies exist and lists where each copy is", async () => {
  let duplicateCopies = 0;
  invoke.mockImplementation((command: string) => {
    if (command === "get_dashboard") return Promise.resolve(dashboard({ sources: 1, uniqueImages: 2, duplicateCopies }));
    if (command === "list_assets") return Promise.resolve({ assets: [], next: null, total: 0 });
    if (command === "get_library_facets") return Promise.resolve(facets);
    if (command === "list_duplicates") return Promise.resolve({
      images: [{
        asset: { id: "d1", name: "DSC06946.ARW", displayPath: "2026/DSC06946.ARW", fileCopies: 3,
          online: true, preview: "ready", orphaned: false },
        byteLength: 49_047_040,
        locations: [
          { sourcePath: "/media/raw", relativePath: "2026/DSC06946-2.ARW", availability: "online", hardLink: false },
          { sourcePath: "/media/raw", relativePath: "2026/DSC06946.ARW", availability: "online", hardLink: true },
          { sourcePath: "/backup", relativePath: "DSC06946.ARW", availability: "offline", hardLink: false },
        ],
      }],
      next: null,
      summary: { images: 1, extraCopies: 2, extraBytes: 49_047_040 },
    });
    return Promise.reject(new Error(command));
  });
  const { unmount } = render(<ThemeProvider><App /></ThemeProvider>);
  await screen.findByRole("button", { name: "Groups" });
  expect(screen.queryByRole("button", { name: "Duplicates" })).not.toBeInTheDocument();
  unmount();

  duplicateCopies = 2;
  render(<ThemeProvider><App /></ThemeProvider>);
  await userEvent.click(await screen.findByRole("button", { name: "Duplicates" }));
  expect(await screen.findByText(/1 image · 2 extra copies · /)).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Show details of DSC06946.ARW" })).toBeInTheDocument();
  expect(screen.getByText("2026/DSC06946-2.ARW")).toBeInTheDocument();
  expect(screen.getByText(/hard link, no extra space/)).toBeInTheDocument();
  expect(screen.getByText(/\/backup · offline/)).toBeInTheDocument();
  expect(invoke).toHaveBeenCalledWith("list_duplicates", { after: null, limit: 200 });
});

it("lists TIFF exports in their own Processed section and keeps RAW files in the Library", async () => {
  const raw = {
    id: "r1", name: "IMG_0001.CR2", displayPath: "2026/IMG_0001.CR2",
    fileCopies: 1, online: true, orphaned: false, preview: "ready" as const,
  };
  const tiff = { ...raw, id: "t1", name: "IMG_0001-edit.tif", displayPath: "exports/IMG_0001-edit.tif" };
  invoke.mockImplementation((command: string, args?: { filter?: { kind?: string | null } }) => {
    if (command === "get_dashboard") {
      return Promise.resolve(dashboard({ sources: 1, uniqueImages: 3, processedImages: 1 }));
    }
    if (command === "list_assets") {
      return Promise.resolve({ assets: args?.filter?.kind === "processed" ? [tiff] : [raw], next: null, total: 1 });
    }
    if (command === "get_library_facets") return Promise.resolve(facets);
    return Promise.reject(new Error(command));
  });
  render(<ThemeProvider><App /></ThemeProvider>);
  expect(await screen.findByTitle("2026/IMG_0001.CR2")).toBeInTheDocument();
  expect(screen.getByText("2 images · 0 duplicates · newest capture first")).toBeInTheDocument();
  expect(invoke).toHaveBeenCalledWith("list_assets", expect.objectContaining({
    filter: expect.objectContaining({ kind: "raw" }),
  }));

  await userEvent.click(screen.getByRole("button", { name: "Processed" }));
  expect(await screen.findByRole("heading", { name: "Processed" })).toBeInTheDocument();
  expect(await screen.findByTitle("exports/IMG_0001-edit.tif")).toBeInTheDocument();
  expect(screen.queryByTitle("2026/IMG_0001.CR2")).not.toBeInTheDocument();
  expect(screen.getByText("1 image · newest capture first")).toBeInTheDocument();
  expect(invoke).toHaveBeenCalledWith("get_library_facets", {
    filter: expect.objectContaining({ kind: "processed" }),
  });
});
