import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import { ToastProvider } from "../components/Toast";
import { applyLanguage } from "../i18n";
import { ThemeProvider } from "../useSettings";
import { openedInEditorMessage } from "../useOpenInEditor";
import { DuplicatesView } from "./DuplicatesView";
import { GroupsView } from "./GroupsView";
import { SequencesView } from "./SequencesView";
import { OnThisDayView, YEAR_PREVIEW, yearsAgo } from "./OnThisDayView";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (command: string, args?: unknown) => invoke(command, args),
  convertFileSrc: (path: string, protocol: string) => `${protocol}://localhost/${path}`,
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: () => Promise.resolve(() => undefined) }));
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

function respond(handlers: Record<string, (args: unknown) => unknown>) {
  invoke.mockImplementation((command: string, args?: unknown) => {
    const handler = handlers[command];
    return handler ? Promise.resolve(handler(args)) : Promise.reject(new Error(`unexpected ${String(command)}`));
  });
}

beforeEach(() => { invoke.mockReset(); });

const ids = (prefix: string, count: number) => Array.from({ length: count }, (_, index) => `${prefix}${index}`);
const today = () => new Date(2026, 10, 28, 9, 30);

function renderView() {
  render(<ThemeProvider><ToastProvider><OnThisDayView today={today} /></ToastProvider></ThemeProvider>);
}

it("labels how long ago each year was", () => {
  expect(yearsAgo(2026, 2026)).toBe("This year");
  expect(yearsAgo(2025, 2026)).toBe("1 year ago");
  expect(yearsAgo(2019, 2026)).toBe("7 years ago");
});

it("shows today's photos by year and switches to another day of the month", async () => {
  respond({
    get_settings: () => ({ theme: "system", backend: "cpu", activeModelProfile: null, analysisPaused: false }),
    on_this_day: (args) => {
      const { day } = args as { month: number; day: number };
      return day === 28
        ? { month: 11, day: 28, years: [
          { year: 2024, assetIds: ids("a", YEAR_PREVIEW + 3) },
          { year: 2019, assetIds: ["b0"] },
        ] }
        : { month: 11, day, years: [] };
    },
  });
  renderView();
  expect(invoke).toHaveBeenCalledWith("on_this_day", { month: 11, day: 28 });
  const recent = await screen.findByRole("region", { name: "2024" });
  expect(within(recent).getByText(/2 years ago · 15 photos/)).toBeInTheDocument();
  expect(within(recent).getAllByRole("button", { name: /Open photo/ })).toHaveLength(YEAR_PREVIEW);
  expect(within(recent).getByRole("button", { name: "Show all 15 photos" })).toBeInTheDocument();
  const older = screen.getByRole("region", { name: "2019" });
  expect(within(older).queryByRole("button", { name: /Show all/ })).toBeNull();
  expect(screen.queryByRole("button", { name: "Today" })).toBeNull();

  const user = userEvent.setup();
  const picker = screen.getByRole("combobox", { name: "Day" });
  expect(within(picker).getAllByRole("option")).toHaveLength(30);
  await user.selectOptions(picker, "3");
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("on_this_day", { month: 11, day: 3 }));
  expect(await screen.findByText(/No photos on/)).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Today" }));
  expect(await screen.findByRole("region", { name: "2024" })).toBeInTheDocument();
});

it("opens every photo of one year in the grid", async () => {
  const all = ids("a", YEAR_PREVIEW + 3);
  respond({
    on_this_day: () => ({ month: 11, day: 28, years: [{ year: 2024, assetIds: all }] }),
    list_assets_by_id: (args) => (args as { ids: string[] }).ids.map((id) => ({
      id, name: `${id}.cr3`, displayPath: `${id}.cr3`, fileCopies: 1, online: true, orphaned: false, preview: "ready",
    })),
  });
  renderView();
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Show all 15 photos" }));
  expect(invoke).toHaveBeenCalledWith("list_assets_by_id", { ids: all });
  expect(await screen.findByRole("heading", { name: /2024/ })).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "← On this day" }));
  expect(await screen.findByRole("region", { name: "2024" })).toBeInTheDocument();
});

it("opens a photo in Photoshop or PhotoCraft from its right-click menu", async () => {
  respond({
    on_this_day: () => ({ month: 11, day: 28, years: [{ year: 2020, assetIds: ["a0", "a1"] }] }),
    get_pixel_editors: () => ({ photoshop: true, photocraft: true }),
    open_assets_in_editor: () => ({ opened: 1, skippedRaw: 0, offline: 0, missing: 0, unrepresentable: 0 }),
  });
  renderView();
  const user = userEvent.setup();
  const [first] = await screen.findAllByRole("button", { name: /Open photo/ });
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("get_pixel_editors", undefined));
  await user.pointer({ keys: "[MouseRight]", target: first as HTMLElement });
  const menu = await screen.findByRole("menu");
  expect(within(menu).getByRole("menuitem", { name: "Open in PhotoCraft" })).toBeInTheDocument();
  await user.click(within(menu).getByRole("menuitem", { name: "Open in Photoshop" }));
  expect(invoke).toHaveBeenCalledWith("open_assets_in_editor", { ids: ["a0"], editor: "photoshop" });
  expect(await screen.findByText("Opened 1 image in Photoshop.")).toBeInTheDocument();
});

it("explains what a pixel editor left out", () => {
  expect(openedInEditorMessage("photocraft",
    { opened: 2, skippedRaw: 3, offline: 1, missing: 0, unrepresentable: 0 }))
    .toBe("Opened 2 images in PhotoCraft. 3 camera RAW files skipped; PhotoCraft cannot open RAW. 1 image not available.");
});

it("localizes the day picker and empty state in Spanish", async () => {
  applyLanguage("es");
  respond({ on_this_day: () => ({ month: 11, day: 28, years: [] }) });
  renderView();
  expect(screen.getByRole("option", { name: "28 de noviembre (hoy)" })).toHaveProperty("selected", true);
  expect(await screen.findByRole("heading", { name: "No hay fotos del 28 de noviembre" })).toBeInTheDocument();
});

it.each([
  ["No hay duplicados", <DuplicatesView version={null} />],
  ["Aún no hay grupos", <GroupsView groupId={null} onOpenGroup={vi.fn()}
    onShowInLibrary={vi.fn()} onOpenActivity={vi.fn()} />],
  ["No se encontraron secuencias", <SequencesView sequenceId={null}
    onOpenSequence={vi.fn()} onOpenGroup={vi.fn()} />],
] as const)("renders the Spanish empty state %s", async (heading, view) => {
  applyLanguage("es");
  respond({
    list_duplicates: () => ({ images: [], next: null, summary: { images: 0, extraCopies: 0, extraBytes: 0 } }),
    list_groups: () => ({ groups: [], next: null }),
    list_sequences: () => [],
  });
  render(<ToastProvider>{view}</ToastProvider>);
  expect(await screen.findByRole("heading", { name: heading })).toBeInTheDocument();
});
