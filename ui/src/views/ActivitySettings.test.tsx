import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import type { AnalysisStatusDto } from "../bindings/AnalysisStatusDto";
import type { DashboardDto } from "../bindings/DashboardDto";
import type { SystemCapabilitiesDto } from "../bindings/SystemCapabilitiesDto";
import { DownloadProgress } from "../components/AiDownload";
import { LegacyFoldersPrompt } from "../components/LegacyFoldersPrompt";
import { ToastProvider } from "../components/Toast";
import { emptyFilter } from "../filters";
import { applyLanguage } from "../i18n";
import { ThemeProvider } from "../useSettings";
import { ActivityView } from "./ActivityView";
import { LibraryView } from "./LibraryView";
import { SettingsView } from "./SettingsView";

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
const settings = {
  theme: "system", language: "system", backend: "cuda", activeModelProfile: null, analysisPaused: false,
};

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

it("shows each folder's hashing speed and time left, and which are still measuring", () => {
  respond({ get_settings: () => settings, list_jobs: () => ({ jobs: [], next: null }) });
  const progress = (hashed: number, remainingBytes: number | null) => ({
    hashed, total: 1000, failed: 0, scanning: false, paused: 0, remainingBytes,
  });
  const hashingFolders = [
    {
      sourceId: "a", displayPath: "/media/PHOTOS/photos", volumeLabel: "PHOTOS",
      indexing: progress(250, 30 * 1024 ** 3),
      speed: { bytesPerSecond: 85 * 1024 ** 2, filesPerSecond: 2.5, secondsLeft: 725 },
    },
    {
      sourceId: "b", displayPath: "/media/2TBP/raw", volumeLabel: null,
      indexing: progress(10, null), speed: null,
    },
  ];
  render(<ThemeProvider><ToastProvider>
    <ActivityView dashboard={{ ...dashboard(analysis({})), hashingFolders }} onOpenLibrary={() => undefined} />
  </ToastProvider></ThemeProvider>);
  const lines = within(screen.getByRole("list", { name: "Hashing by folder" })).getAllByRole("status");
  expect(lines[0]).toHaveTextContent(
    "PHOTOS 250 of 1,000 files indexed (25%) · 2.5 files/s · 85.0 MB/s · 30.0 GB left · about 12 min left");
  expect(lines[1]).toHaveTextContent("/media/2TBP/raw 10 of 1,000 files indexed (1%) · measuring speed…");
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
          assetId: "a1", target: "2026/IMG_9.CR3", folder: "D:\\Photos",
        }] : [],
        next: null,
      };
    },
  });
  renderActivity(analysis({}));
  expect(await screen.findByText("No running jobs.")).toBeInTheDocument();
  const user = userEvent.setup();
  await user.click(screen.getByRole("tab", { name: "Failed" }));
  const row = (await screen.findByText("in D:\\Photos")).closest("tr");
  if (row === null) throw new Error("job row missing");
  expect(within(row).getAllByText("2026/IMG_9.CR3")[0]).toBeInTheDocument();
  expect(within(row).getByText("D:\\Photos")).toBeInTheDocument();
  expect(within(row).getByText("By you")).toBeInTheDocument();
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
      requiredFiles: [
        { fileName: "llama-prism-b10735-842b188-bin-win-cuda-13.3-x64.zip", description: "llama.cpp runtime for NVIDIA CUDA", sizeBytes: 146021367 },
        { fileName: "cudart-llama-bin-win-cuda-13.3-x64.zip", description: "NVIDIA CUDA runtime libraries", sizeBytes: 390970417 },
      ],
    },
    {
      backend: "cpu", label: "Processor (CPU)", available: true, reason: null,
      runtimeInstalled: true, verified: false, imagesPerHour: 20.54, rateSource: "reference",
      qualityNote: "Quality on CPU is not yet verified.", recommended: true,
      requiredFiles: [{ fileName: "llama-prism-b10735-842b188-bin-win-cpu-x64.zip", description: "llama.cpp runtime for CPU", sizeBytes: 19030039 }],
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
      requiredFiles: [],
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
      assets: [{ id: "a1", name: "one.cr3", displayPath: "one.cr3", fileCopies: 1, online: true, orphaned: false, preview: "ready" }],
      next: null,
    }),
    get_library_facets: () => ({
      years: [], months: [], cameraModels: [], lenses: [], iso: [], apertures: [],
      focalLengths: [], tags: [], categories: [],
    }),
    analyze_assets: () => ({ queued: 1, alreadyAnalyzed: 0, alreadyQueued: 0, sceneQueued: 0, sceneAlready: 0, animalQueued: 0 }),
  });
  const onOpenActivity = vi.fn();
  render(<ThemeProvider><ToastProvider>
    <LibraryView dashboard={dashboard(analysis({}))} initialFilter={emptyFilter()}
      onFilterChange={() => undefined} onOpenGroup={() => undefined} onOpenActivity={onOpenActivity}
      onOpenFolders={() => undefined} />
  </ToastProvider></ThemeProvider>);
  const user = userEvent.setup();
  await user.click(await screen.findByRole("checkbox", { name: /one\.cr3/ }));
  await user.click(screen.getByRole("button", { name: "Analyze" }));
  expect(invoke).toHaveBeenCalledWith("analyze_assets", { scope: { kind: "assets", assetIds: ["a1"] } });
  expect(await screen.findByText("Queued 1 image for analysis.")).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "View activity" }));
  expect(onOpenActivity).toHaveBeenCalled();
});

it("analyzes one image, or the whole selection, from a tile's right-click menu", async () => {
  const tile = (id: string, name: string) =>
    ({ id, name, displayPath: name, fileCopies: 1, online: true, orphaned: false, preview: "ready" });
  respond({
    get_settings: () => settings,
    list_assets: () => ({ assets: [tile("a1", "one.cr3"), tile("a2", "two.cr3"), tile("a3", "three.cr3")], next: null }),
    get_library_facets: () => ({
      years: [], months: [], cameraModels: [], lenses: [], iso: [], apertures: [],
      focalLengths: [], tags: [], categories: [],
    }),
    analyze_assets: (args) => ({
      queued: (args as { scope: { assetIds: string[] } }).scope.assetIds.length, alreadyAnalyzed: 0, alreadyQueued: 0, sceneQueued: 0, sceneAlready: 0, animalQueued: 0,
    }),
  });
  render(<ThemeProvider><ToastProvider>
    <LibraryView dashboard={dashboard(analysis({}))} initialFilter={emptyFilter()}
      onFilterChange={() => undefined} onOpenGroup={() => undefined} onOpenActivity={() => undefined}
      onOpenFolders={() => undefined} />
  </ToastProvider></ThemeProvider>);
  const user = userEvent.setup();
  await user.pointer({ keys: "[MouseRight]", target: await screen.findByTitle("three.cr3") });
  await user.click(screen.getByRole("menuitem", { name: "Analyze image" }));
  expect(invoke).toHaveBeenCalledWith("analyze_assets", { scope: { kind: "assets", assetIds: ["a3"] } });

  await user.click(screen.getByRole("checkbox", { name: /one\.cr3/ }));
  await user.click(screen.getByRole("checkbox", { name: /two\.cr3/ }));
  await user.pointer({ keys: "[MouseRight]", target: screen.getByTitle("two.cr3") });
  await user.click(screen.getByRole("menuitem", { name: "Analyze 2 selected images" }));
  expect(invoke).toHaveBeenCalledWith("analyze_assets", { scope: { kind: "assets", assetIds: ["a1", "a2"] } });
  expect(await screen.findByText("Queued 2 images for analysis.")).toBeInTheDocument();
  await waitFor(() => expect(screen.queryByText("2 selected")).not.toBeInTheDocument());
});

it("opens images in Lightroom Classic or LightCraft from a tile's right-click menu", async () => {
  const tile = (id: string, name: string) =>
    ({ id, name, displayPath: name, fileCopies: 1, online: true, orphaned: false, preview: "ready" });
  let finish: (value: unknown) => void = () => undefined;
  respond({
    get_settings: () => settings,
    list_assets: () => ({ assets: [tile("a1", "one.cr3"), tile("a2", "two.cr3")], next: null }),
    get_library_facets: () => ({
      years: [], months: [], cameraModels: [], lenses: [], iso: [], apertures: [],
      focalLengths: [], tags: [], categories: [],
    }),
    get_lightroom_plugin: () => ({ status: "installed" }),
    get_lightcraft: () => ({ installed: true }),
    open_assets_in_lightroom: () => ({ sent: 1, offline: 0, missing: 0, unrepresentable: 0, lightroomStarted: true }),
    open_assets_in_lightcraft: () => new Promise((resolve) => { finish = resolve; }),
    cancel_lightcraft_handoff: () => null,
  });
  render(<ThemeProvider><ToastProvider>
    <LibraryView dashboard={dashboard(analysis({}))} initialFilter={emptyFilter()}
      onFilterChange={() => undefined} onOpenGroup={() => undefined} onOpenActivity={() => undefined}
      onOpenFolders={() => undefined} />
  </ToastProvider></ThemeProvider>);
  const user = userEvent.setup();
  await user.pointer({ keys: "[MouseRight]", target: await screen.findByTitle("two.cr3") });
  await user.click(await screen.findByRole("menuitem", { name: "Open in Lightroom Classic" }));
  expect(invoke).toHaveBeenCalledWith("open_assets_in_lightroom", { ids: ["a2"] });
  expect(await screen.findByText("Sent 1 image to Lightroom Classic.")).toBeInTheDocument();

  await user.click(screen.getByRole("checkbox", { name: /one\.cr3/ }));
  await user.click(screen.getByRole("checkbox", { name: /two\.cr3/ }));
  await user.pointer({ keys: "[MouseRight]", target: screen.getByTitle("one.cr3") });
  await user.click(screen.getByRole("menuitem", { name: "Open 2 images in LightCraft" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("open_assets_in_lightcraft",
    { ids: ["a1", "a2"], request: expect.stringMatching(/^images-/) as unknown }));
  const call = invoke.mock.calls.find(([command]) => command === "open_assets_in_lightcraft");
  const request = (call?.[1] as { request: string }).request;
  act(() => listeners.get("lightcraft-progress")?.({ payload: { groupId: "other", done: 1, total: 9 } }));
  act(() => listeners.get("lightcraft-progress")?.({ payload: { groupId: request, done: 1, total: 2 } }));
  expect(await screen.findByText("Sending to LightCraft… 1 of 2")).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Stop sending" }));
  expect(invoke).toHaveBeenCalledWith("cancel_lightcraft_handoff", undefined);
  act(() => finish({ added: 1, alreadyThere: 0, failed: 0, offline: 0, missing: 0, unrepresentable: 0,
    lightcraftStarted: false, cancelled: true }));
  expect(await screen.findByText("Stopped. LightCraft album updated: added 1 image.")).toBeInTheDocument();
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

it("sizes hashing automatically and saves a chosen number of files read at once", async () => {
  respond({
    get_settings: () => settings,
    get_system_capabilities: () => capabilities,
    list_model_profiles: () => [],
    get_hashing_settings: () => ({ streams: null, automatic: 4, max: 8 }),
    set_hash_streams: (args) => ({ streams: (args as { streams: number | null }).streams, automatic: 4, max: 8 }),
  });
  render(<ThemeProvider><ToastProvider><SettingsView /></ToastProvider></ThemeProvider>);
  const select = await screen.findByRole("combobox", { name: /Photos processed at once/ });
  expect(select).toHaveValue("automatic");
  expect(within(select).getAllByRole("option")).toHaveLength(9);
  const user = userEvent.setup();
  await user.selectOptions(select, "8");
  expect(invoke).toHaveBeenCalledWith("set_hash_streams", { streams: 8 });
  await waitFor(() => expect(select).toHaveValue("8"));
  await user.selectOptions(select, "automatic");
  expect(invoke).toHaveBeenLastCalledWith("set_hash_streams", { streams: null });
});

it("installs a missing CUDA runtime from the hardware card and lists what was not found", async () => {
  const withGpu: SystemCapabilitiesDto = {
    ...capabilities,
    gpuProbe: "detected",
    gpus: [{ name: "NVIDIA GeForce RTX 5060 Ti", memoryBytes: 16 * 2 ** 30, driverVersion: "617.14" }],
    backends: capabilities.backends.map((option) => option.backend === "cuda"
      ? { ...option, reason: "The CUDA runtime is not installed yet." } : option),
  };
  respond({
    get_settings: () => settings,
    get_system_capabilities: () => withGpu,
    list_model_profiles: () => [],
    locate_ai_files: () => ({
      modelReady: false, installedRuntimes: [], missing: ["NVIDIA CUDA runtime libraries"],
    }),
  });
  render(<ThemeProvider><ToastProvider><SettingsView /></ToastProvider></ThemeProvider>);
  const user = userEvent.setup();
  await user.click(await screen.findByText(/Files needed/));
  expect(screen.getByText("cudart-llama-bin-win-cuda-13.3-x64.zip")).toBeInTheDocument();
  const cuda = screen.getByRole("radio", { name: /NVIDIA GPU/ });
  await user.click(screen.getByRole("button", { name: "Install from a folder…" }));
  expect(invoke).toHaveBeenCalledWith("locate_ai_files", undefined);
  expect(await screen.findByText(/Not found in that folder: NVIDIA CUDA runtime libraries/)).toBeInTheDocument();
  expect(invoke).not.toHaveBeenCalledWith("update_settings", expect.anything());
  expect(cuda).toBeChecked();
});

it("downloads the approved AI files, shows progress, and refreshes when done", async () => {
  const withGpu: SystemCapabilitiesDto = {
    ...capabilities,
    gpus: [{ name: "NVIDIA GeForce RTX 5060 Ti", memoryBytes: 16 * 2 ** 30, driverVersion: "617.14" }],
  };
  const item = (artifactId: string, purpose: string, sizeBytes: number, source: string) => ({
    artifactId, fileName: `${artifactId}.bin`, description: `${artifactId} file`, sizeBytes, source, purpose,
  });
  respond({
    get_settings: () => settings,
    get_system_capabilities: () => withGpu,
    list_model_profiles: () => [],
    get_download_status: () => null,
    get_download_plan: () => ({
      items: [
        item("model", "model", 3_803_452_480, "huggingface.co"),
        item("cpu-runtime", "cpu", 19_030_039, "github.com"),
        item("cuda-runtime", "cuda", 146_021_367, "github.com"),
      ],
      totalBytes: 3_968_503_886, requiredBytes: 4_500_000_000, freeBytes: 200 * 2 ** 30,
      enoughSpace: true, destination: "C:\\Users\\me\\AppData\\Local\\Mochi\\Data\\models", note: null,
    }),
    start_ai_download: () => null,
    cancel_ai_download: () => null,
  });
  render(<ThemeProvider><ToastProvider><SettingsView /></ToastProvider></ThemeProvider>);
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Download runtime…" }));
  const dialog = await screen.findByRole("dialog", { name: "Download and set up AI" });
  expect(within(dialog).getByRole("checkbox", { name: /model file/ })).not.toBeChecked();
  expect(within(dialog).getByRole("checkbox", { name: /cuda-runtime file/ })).toBeChecked();
  expect(within(dialog).getByText("Download").nextElementSibling).toHaveTextContent(/from github\.com$/);
  await user.click(within(dialog).getByRole("button", { name: /^Download / }));
  expect(invoke).toHaveBeenCalledWith("start_ai_download", { artifactIds: ["cpu-runtime", "cuda-runtime"], profileId: null });

  const emit = listeners.get("ai-download-progress");
  expect(emit).toBeDefined();
  act(() => emit?.({ payload: {
    running: true, artifactId: "cuda-runtime", description: "cuda-runtime file", stage: "downloading",
    done: 50, total: 100, overallDone: 60, overallTotal: 120, message: null, result: null,
  } }));
  expect(screen.getAllByText(/Downloading: cuda-runtime file/).length).toBeGreaterThan(0);
  await user.click(screen.getAllByRole("button", { name: "Cancel" })[0] as HTMLElement);
  expect(invoke).toHaveBeenCalledWith("cancel_ai_download", undefined);

  act(() => emit?.({ payload: {
    running: false, artifactId: null, description: "", stage: "done", done: 0, total: 0,
    overallDone: 120, overallTotal: 120, message: "AI is set up and will run on the NVIDIA GPU.", result: null,
  } }));
  expect(await screen.findByText("AI is set up and will run on the NVIDIA GPU.")).toBeInTheDocument();
  await waitFor(() => expect(invoke.mock.calls.filter(([command]) => command === "get_system_capabilities").length)
    .toBeGreaterThan(1));
});

it("downloads one chosen model from its card", async () => {
  const model = (id: string, name: string, state: string) => ({
    id, name, description: `${name} model.`, sizeBytes: 1_552_463_168, state, verified: true,
    verifiedAt: null, requiredFiles: [],
  });
  respond({
    get_settings: () => settings,
    get_system_capabilities: () => capabilities,
    list_model_profiles: () => [
      model("qwen3vl-2b-q4_k_m", "Qwen3-VL 2B", "active"),
      model("qwen3vl-4b-q4_k_m", "Qwen3-VL 4B", "notInstalled"),
    ],
    get_download_status: () => null,
    get_download_plan: () => ({
      items: [{ artifactId: "qwen3vl-4b-q4_k_m", fileName: "Qwen3VL-4B-Instruct-Q4_K_M.gguf",
        description: "Qwen3-VL 4B model (Q4_K_M)", sizeBytes: 2_497_281_664, source: "huggingface.co", purpose: "model" }],
      totalBytes: 2_497_281_664, requiredBytes: 2_700_000_000, freeBytes: 200 * 2 ** 30,
      enoughSpace: true, destination: "/home/me/.local/share/mochi/models", note: null,
    }),
    start_ai_download: () => null,
  });
  render(<ThemeProvider><ToastProvider><SettingsView /></ToastProvider></ThemeProvider>);
  const user = userEvent.setup();
  const card = (await screen.findByText("Qwen3-VL 4B")).closest("[role=listitem]") as HTMLElement;
  expect(within((await screen.findByText("Qwen3-VL 2B")).closest("[role=listitem]") as HTMLElement)
    .queryByRole("button", { name: "Download…" })).toBeNull();
  await user.click(within(card).getByRole("button", { name: "Download…" }));
  expect(invoke).toHaveBeenCalledWith("get_download_plan", { profileId: "qwen3vl-4b-q4_k_m" });
  const dialog = await screen.findByRole("dialog", { name: "Download and set up AI" });
  await user.click(within(dialog).getByRole("button", { name: /^Download / }));
  expect(invoke).toHaveBeenCalledWith("start_ai_download", {
    artifactIds: ["qwen3vl-4b-q4_k_m"], profileId: "qwen3vl-4b-q4_k_m",
  });
});

it("lists analysis plugins, switches one off, and runs one on analyzed images", async () => {
  const aurora = {
    id: "aurora", name: "Aurora colour", summary: "Tags green aurora and red aurora",
    tags: ["green aurora", "red aurora"], enabled: true, images: 12, pending: 0,
  };
  const moon = {
    id: "moon", name: "Moon phase", summary: "Tags the Moon's phase from the capture time",
    tags: ["new moon", "full moon"], enabled: true, images: 0, pending: 0,
  };
  respond({
    get_settings: () => settings,
    get_system_capabilities: () => capabilities,
    list_model_profiles: () => [],
    get_hashing_settings: () => ({ streams: null, automatic: 4, max: 8 }),
    list_analysis_plugins: () => [aurora, moon],
    set_analysis_plugin_enabled: (args) => {
      const { id, enabled } = args as { id: string; enabled: boolean };
      return [aurora, moon].map((plugin) => (plugin.id === id ? { ...plugin, enabled } : plugin));
    },
    run_analysis_plugin: () => ({ queued: 3, computed: 0, skipped: 12 }),
  });
  render(<ThemeProvider><ToastProvider><SettingsView /></ToastProvider></ThemeProvider>);
  const section = await screen.findByRole("region", { name: "Analysis plugins" });
  expect(await within(section).findByText("Aurora colour")).toBeInTheDocument();
  expect(within(section).getByText(/green aurora, red aurora/)).toBeInTheDocument();
  expect(within(section).getByText("12 images with results.")).toBeInTheDocument();

  const user = userEvent.setup();
  await user.click(within(section).getByRole("button", { name: "Run Aurora colour on analyzed images" }));
  expect(invoke).toHaveBeenCalledWith("run_analysis_plugin", { id: "aurora" });
  expect(await screen.findByText("Aurora colour: 3 images queued for analysis.")).toBeInTheDocument();

  await user.click(within(section).getByRole("checkbox", { name: "Use Moon phase" }));
  expect(invoke).toHaveBeenCalledWith("set_analysis_plugin_enabled", { id: "moon", enabled: false });
  await waitFor(() =>
    expect(within(section).getByRole("checkbox", { name: "Use Moon phase" })).not.toBeChecked());
  expect(within(section).getByRole("checkbox", { name: "Use Aurora colour" })).toBeChecked();
  expect(within(section).getByRole("button", { name: "Run Moon phase on analyzed images" })).toBeDisabled();
});

it("shows the Activity view in Spanish", async () => {
  applyLanguage("es");
  respond({ list_jobs: () => ({ jobs: [], next: null }) });
  render(<ToastProvider><ActivityView dashboard={dashboard(analysis({ paused: true }))}
    onOpenLibrary={vi.fn()} /></ToastProvider>);
  expect(screen.getByRole("heading", { name: "Actividad" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Reanudar" })).toBeInTheDocument();
  await screen.findByText("No hay tareas en curso.");
});

it("localizes download progress and preserves the artifact description", () => {
  applyLanguage("es");
  render(<DownloadProgress status={{
    running: true, artifactId: "cpu", description: "CPU runtime", stage: "downloading",
    done: 0, total: 100, overallDone: 0, overallTotal: 100, message: null, result: null,
  }} />);
  expect(screen.getByText("Descargando: CPU runtime")).toBeInTheDocument();
  expect(screen.getByRole("progressbar", { name: "Archivo actual" })).toBeInTheDocument();
});

it("offers to rename the legacy folders in Spanish", async () => {
  applyLanguage("es");
  respond({ get_legacy_folders: () => ({ inUse: true, renameFailed: false }) });
  render(<LegacyFoldersPrompt />);
  expect(await screen.findByRole("dialog", { name: "¿Renombrar las carpetas de Loupe?" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Renombrar y reiniciar" })).toBeInTheDocument();
});
