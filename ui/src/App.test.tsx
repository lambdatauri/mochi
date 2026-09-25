import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import { App } from "./App";
import type { AssetPageDto } from "./bindings/AssetPageDto";
import type { DashboardDto } from "./bindings/DashboardDto";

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
});

it("opens on folder onboarding when the library has no sources", async () => {
  invoke.mockImplementation((command: string) => {
    if (command === "get_dashboard") return Promise.resolve(dashboard({}));
    if (command === "list_sources") return Promise.resolve([]);
    if (command === "list_assets") return Promise.resolve({ assets: [], next: null });
    return Promise.reject(new Error(command));
  });
  render(<App />);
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
  render(<App />);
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
  render(<App />);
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
