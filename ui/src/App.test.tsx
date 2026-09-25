import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";

import { App } from "./App";
import type { AssetPageDto } from "./bindings/AssetPageDto";
import type { DashboardDto } from "./bindings/DashboardDto";
import { AssetGrid } from "./components/AssetGrid";
import { Dialog } from "./components/Dialog";
import { TagInput } from "./components/TagInput";
import { ToastProvider, useToast } from "./components/Toast";
import { ThemeProvider } from "./useSettings";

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
  }),
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: () => Promise.resolve(() => undefined) }));

const idle = { queued: 0, running: 0, failed: 0 };
const dashboard = (overrides: Partial<DashboardDto>): DashboardDto => ({
  uniqueImages: 0,
  fileCopies: 0,
  duplicateCopies: 0,
  offlineImages: 0,
  sources: 0,
  previewsReady: 0,
  previewsFailed: 0,
  scans: idle,
  hashing: idle,
  previews: idle,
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

it("shows images and their details without exposing file paths to image URLs", async () => {
  const page: AssetPageDto = {
    assets: [
      {
        id: "a1",
        name: "IMG_0001.CR2",
        displayPath: "2026/IMG_0001.CR2",
        fileCopies: 2,
        online: true,
        preview: "ready",
      },
    ],
    next: null,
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
          locations: [
            { sourcePath: "/photos", relativePath: "2026/IMG_0001.CR2", byteLength: 12, availability: "online" },
            { sourcePath: "/photos", relativePath: "copy/IMG_0001.CR2", byteLength: 12, availability: "missing" },
          ],
          preview: { ready: true, origin: "embedded", width: 1536, height: 1024, errorKind: null, errorMessage: null },
          metadata: {
            make: "Canon", model: "EOS 5D", lens: null, capturedAt: null, iso: 800,
            shutterSeconds: 0.004, aperture: 2.8, focalLengthMm: 35, rawWidth: 5616, rawHeight: 3744,
          },
        });
      default:
        return Promise.reject(new Error(command));
    }
  });
  render(<ThemeProvider><App /></ThemeProvider>);
  const tile = await screen.findByTitle("2026/IMG_0001.CR2");
  expect(tile.querySelector("img")?.getAttribute("src")).toBe("loupe-preview://localhost/thumb/a1");
  expect(screen.getByText("×2")).toBeInTheDocument();
  await userEvent.click(tile);
  expect(await screen.findByText("Canon EOS 5D")).toBeInTheDocument();
  expect(screen.getByText("1/250 s")).toBeInTheDocument();
  expect(screen.getByText("f/2.8")).toBeInTheDocument();
  expect(screen.getByText("2 locations")).toBeInTheDocument();
  expect(screen.getByAltText("Preview").getAttribute("src")).toBe(
    "loupe-preview://localhost/preview/a1",
  );
  expect(await screen.findByText(/1 image · 1 duplicate/)).toBeInTheDocument();
});

it("searches indexed text and clears results when the query changes", async () => {
  const tile = {
    id: "a1", name: "IMG_0001.CR2", displayPath: "oak/IMG_0001.CR2",
    fileCopies: 1, online: true, preview: "pending" as const,
  };
  invoke.mockImplementation((command: string, args?: { query?: string }) => {
    if (command === "get_dashboard") return Promise.resolve(dashboard({ sources: 1, uniqueImages: 1 }));
    if (command === "list_assets") return Promise.resolve({ assets: [tile], next: null });
    if (command === "search_assets") return Promise.resolve({ assets: args?.query === "oak" ? [tile] : [], next: null });
    return Promise.reject(new Error(command));
  });
  render(<ThemeProvider><App /></ThemeProvider>);
  const search = screen.getByRole("searchbox", { name: "Search library" });
  expect(await screen.findByTitle("oak/IMG_0001.CR2")).toBeInTheDocument();

  fireEvent.change(search, { target: { value: "oak" } });
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("search_assets", {
    query: "oak", after: null, limit: 200,
  }));
  expect(await screen.findByTitle("oak/IMG_0001.CR2")).toBeInTheDocument();

  fireEvent.change(search, { target: { value: "pine" } });
  expect(await screen.findByText("No images match your search.")).toBeInTheDocument();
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
  expect(nav.querySelectorAll("button")[4]).toHaveTextContent("Settings");
  await userEvent.click(screen.getByRole("button", { name: "Settings" }));
  expect(screen.getByRole("heading", { name: "Appearance" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Settings" })).toHaveAttribute("aria-current", "page");
  await userEvent.click(screen.getByRole("radio", { name: "Light" }));
  expect(document.documentElement).toHaveAttribute("data-theme", "light");
  expect(localStorage.getItem("loupe.theme")).toBe("light");
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("update_settings", {
    settings: { theme: "light", backend: "cpu", activeModelProfile: null, analysisPaused: false },
  }));
});

it("reconciles the cached theme with saved settings", async () => {
  localStorage.setItem("loupe.theme", "light");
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
  expect(localStorage.getItem("loupe.theme")).toBe("dark");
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
    fileCopies: 1, online: true, preview: "pending" }]} hasMore={false}
    loadMore={() => undefined} onOpen={onOpen} selectedIds={new Set()}
    onToggleSelect={onToggleSelect} />);
  fireEvent.click(screen.getByRole("checkbox", { name: "Select Oak.CR2" }), { shiftKey: true });
  expect(onToggleSelect).toHaveBeenCalledWith("a1", { shiftKey: true });
  expect(onOpen).not.toHaveBeenCalled();
});
