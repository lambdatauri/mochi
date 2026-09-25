import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import type { AnalysisStatusDto } from "../bindings/AnalysisStatusDto";
import type { DashboardDto } from "../bindings/DashboardDto";
import type { SystemCapabilitiesDto } from "../bindings/SystemCapabilitiesDto";
import { ToastProvider } from "../components/Toast";
import { emptyFilter } from "../filters";
import { ThemeProvider } from "../useSettings";
import { ActivityView } from "./ActivityView";
import { LibraryView } from "./LibraryView";
import { SettingsView } from "./SettingsView";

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
  }),
}));
globalThis.ResizeObserver = class {
  observe() {}
  unobserve() {}
  disconnect() {}
};

const idle = { queued: 0, running: 0, failed: 0 };
const analysis = (overrides: Partial<AnalysisStatusDto>): AnalysisStatusDto => ({
  queued: 0, running: 0, failed: 0, cancelled: 0, completed: 0, paused: false,
  currentAssetId: null, currentFile: null, currentStartedAt: null, runtime: "stopped",
  backend: null, runtimeReason: null, imagesPerHour: null, etaSeconds: null,
  ...overrides,
});
const dashboard = (status: AnalysisStatusDto): DashboardDto => ({
  uniqueImages: 3, fileCopies: 3, duplicateCopies: 0, offlineImages: 0, sources: 1,
  previewsReady: 3, previewsFailed: 0, scans: idle, hashing: idle, previews: idle,
  analysis: status,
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

function renderActivity(status: AnalysisStatusDto) {
  return render(<ThemeProvider><ToastProvider>
    <ActivityView dashboard={dashboard(status)} onOpenLibrary={() => undefined} />
  </ToastProvider></ThemeProvider>);
}

it("shows the image being categorized and pauses and stops analysis", async () => {
  respond({
    get_settings: () => settings,
    list_jobs: () => ({ jobs: [], next: null }),
    pause_analysis: () => null,
    cancel_analysis: () => 4,
  });
  renderActivity(analysis({
    queued: 4, running: 1, completed: 10, currentAssetId: "a1", currentFile: "IMG_1.CR3",
    currentStartedAt: new Date().toISOString(), runtime: "ready", backend: "cuda",
    imagesPerHour: 700, etaSeconds: 26,
  }));
  expect(screen.getByText("IMG_1.CR3")).toBeInTheDocument();
  expect(screen.getByText(/on NVIDIA GPU/)).toBeInTheDocument();
  expect(screen.getByText("700 / hour")).toBeInTheDocument();
  expect(screen.getByText("about 26 s")).toBeInTheDocument();

  const user = userEvent.setup();
  await user.click(screen.getByRole("button", { name: "Pause" }));
  expect(invoke).toHaveBeenCalledWith("pause_analysis", undefined);
  expect(await screen.findByText("Pausing after the current image.")).toBeInTheDocument();

  await user.click(screen.getByRole("button", { name: "Stop" }));
  const dialog = screen.getByRole("dialog", { name: "Stop categorization?" });
  expect(within(dialog).getByText(/4 queued images will be cancelled/)).toBeInTheDocument();
  expect(invoke).not.toHaveBeenCalledWith("cancel_analysis", undefined);
  await user.click(within(dialog).getByRole("button", { name: "Stop" }));
  expect(invoke).toHaveBeenCalledWith("cancel_analysis", undefined);
});

it("offers resume while paused and warns after a GPU fallback", () => {
  respond({ get_settings: () => settings, list_jobs: () => ({ jobs: [], next: null }) });
  renderActivity(analysis({
    queued: 2, paused: true, runtime: "fellBack", backend: "cpu", runtimeReason: "CUDA failed",
  }));
  expect(screen.getByRole("button", { name: "Resume" })).toBeEnabled();
  expect(screen.getByText("Paused")).toBeInTheDocument();
  expect(screen.getByRole("alert")).toHaveTextContent("switched to the CPU");
});

it("lists jobs by state with their target and last error", async () => {
  respond({
    get_settings: () => settings,
    list_jobs: (args) => {
      const { states } = args as { states: string[] };
      return {
        jobs: states.includes("failed") ? [{
          id: "j1", kind: "ai_analysis", state: "failed", attempts: 4, maxAttempts: 4,
          createdAt: "2026-09-25T10:00:00.000Z", updatedAt: "2026-09-25T10:05:00.000Z",
          leaseExpiresAt: null, lastError: "the model returned an invalid result", origin: "user",
          assetId: "a1", target: "2026/IMG_9.CR3",
        }] : [],
        next: null,
      };
    },
  });
  renderActivity(analysis({}));
  expect(await screen.findByText("No running jobs.")).toBeInTheDocument();
  const user = userEvent.setup();
  await user.click(screen.getByRole("tab", { name: "Failed" }));
  expect(await screen.findByText("2026/IMG_9.CR3")).toBeInTheDocument();
  expect(within(screen.getByRole("tabpanel")).getByText("Categorization")).toBeInTheDocument();
  expect(screen.getByText("4 of 4")).toBeInTheDocument();
  expect(screen.getByText("the model returned an invalid result")).toBeInTheDocument();
  expect(invoke).toHaveBeenCalledWith("list_jobs", { states: ["failed"], after: null, limit: 50 });
});

const capabilities: SystemCapabilitiesDto = {
  os: "Windows 11", architecture: "X86_64", logicalCpus: 16, cpuFeatures: ["Avx2"],
  memoryBytes: 64 * 2 ** 30, gpuProbe: "unavailable", gpus: [],
  backends: [
    {
      backend: "cuda", label: "NVIDIA GPU (CUDA)", available: false,
      reason: "No NVIDIA GPU was detected.", runtimeInstalled: false, verified: false,
      imagesPerHour: 699.47, rateSource: "reference", qualityNote: null, recommended: false,
    },
    {
      backend: "cpu", label: "Processor (CPU)", available: true, reason: null,
      runtimeInstalled: true, verified: false, imagesPerHour: 20.54, rateSource: "reference",
      qualityNote: "Quality on CPU is not yet verified.", recommended: true,
    },
  ],
};

it("explains unavailable hardware, recommends the CPU, and saves the choice", async () => {
  respond({
    get_settings: () => settings,
    update_settings: (args) => (args as { settings: unknown }).settings,
    get_system_capabilities: () => capabilities,
    list_model_profiles: () => [{
      id: "bonsai-27b-q1_0", name: "Bonsai 27B", description: "Default photo model.",
      sizeBytes: 4_432_699_360, state: "notInstalled", verified: true, verifiedAt: null,
    }],
  });
  render(<ThemeProvider><ToastProvider><SettingsView /></ToastProvider></ThemeProvider>);
  expect(await screen.findByText("No NVIDIA GPU was detected.")).toBeInTheDocument();
  expect(screen.getByText("Not set up")).toBeInTheDocument();
  const cuda = screen.getByRole("radio", { name: /NVIDIA GPU/ });
  const cpu = screen.getByRole("radio", { name: /Processor/ });
  await waitFor(() => expect(cuda).toBeChecked());
  expect(within(screen.getByText(/Recommended for this computer/))
    .getByText("Processor (CPU)")).toBeInTheDocument();

  await userEvent.setup().click(cpu);
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("update_settings", {
    settings: { ...settings, backend: "cpu" },
  }));
  expect(await screen.findByText(/New images will be analyzed on the Processor/)).toBeInTheDocument();
});

it("analyzes selected images from the Library selection bar", async () => {
  respond({
    get_settings: () => settings,
    list_assets: () => ({
      assets: [{ id: "a1", name: "one.cr3", displayPath: "one.cr3", fileCopies: 1, online: true, preview: "ready" }],
      next: null,
    }),
    get_library_facets: () => ({
      years: [], months: [], cameraModels: [], lenses: [], iso: [], apertures: [],
      focalLengths: [], tags: [], categories: [],
    }),
    analyze_assets: () => ({ queued: 1, alreadyAnalyzed: 0, alreadyQueued: 0 }),
  });
  const onOpenActivity = vi.fn();
  render(<ThemeProvider><ToastProvider>
    <LibraryView dashboard={dashboard(analysis({}))} initialFilter={emptyFilter()}
      onOpenGroup={() => undefined} onOpenActivity={onOpenActivity} />
  </ToastProvider></ThemeProvider>);
  const user = userEvent.setup();
  await user.click(await screen.findByRole("checkbox", { name: /one\.cr3/ }));
  await user.click(screen.getByRole("button", { name: "Analyze" }));
  expect(invoke).toHaveBeenCalledWith("analyze_assets", { scope: { kind: "assets", assetIds: ["a1"] } });
  expect(await screen.findByText("Queued 1 image for analysis.")).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "View activity" }));
  expect(onOpenActivity).toHaveBeenCalled();
});

it("keeps a saved backend when the theme changes afterwards", async () => {
  respond({
    get_settings: () => settings,
    update_settings: (args) => (args as { settings: unknown }).settings,
    get_system_capabilities: () => capabilities,
    list_model_profiles: () => [],
  });
  render(<ThemeProvider><ToastProvider><SettingsView /></ToastProvider></ThemeProvider>);
  const user = userEvent.setup();
  await user.click(await screen.findByRole("radio", { name: /Processor/ }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("update_settings", {
    settings: { ...settings, backend: "cpu" },
  }));
  await user.click(screen.getByRole("radio", { name: "Light" }));
  await waitFor(() => expect(invoke).toHaveBeenLastCalledWith("update_settings", {
    settings: { ...settings, backend: "cpu", theme: "light" },
  }));
});
