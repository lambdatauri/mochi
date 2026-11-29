import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import type { AnimalPackDto } from "../bindings/AnimalPackDto";
import type { DownloadPlanDto } from "../bindings/DownloadPlanDto";
import { ToastProvider } from "../components/Toast";
import { applyLanguage } from "../i18n";
import { AnimalPackSection } from "./AnimalPackSection";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (command: string, args?: unknown) => invoke(command, args),
  convertFileSrc: (path: string) => path,
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: () => Promise.resolve(() => undefined),
}));

const pack = (overrides: Partial<AnimalPackDto>): AnimalPackDto => ({
  sceneReady: true, installed: false, active: false, enabled: false, problem: null,
  downloadBytes: 819_430_044, detected: 0, withAnimals: 0, pending: 0, missing: 0, unknown: 0,
  estimatedSeconds: 0, updating: 0, diskBytes: 0,
  ...overrides,
});

const plan: DownloadPlanDto = {
  items: [
    { artifactId: "megadetector-v6-apa-rtdetr-c-onnx", fileName: "detector.onnx", description: "MegaDetector v6 animal detector (ONNX)",
      sizeBytes: 80_351_225, source: "github.com", purpose: "model" },
    { artifactId: "bioclip-2-image-f16-onnx", fileName: "bioclip2-image.onnx", description: "BioCLIP 2 species model (ONNX)",
      sizeBytes: 608_746_749, source: "github.com", purpose: "model" },
  ],
  totalBytes: 689_097_974, requiredBytes: 750_000_000, freeBytes: 10_000_000_000, enoughSpace: true,
  destination: "/home/me/.local/share/mochi/models", note: null,
};

function respond(state: AnimalPackDto, extra: Record<string, (args: unknown) => unknown> = {}) {
  invoke.mockImplementation((command: string, args?: unknown) => {
    const handlers: Record<string, (args: unknown) => unknown> = {
      get_animal_pack: () => state,
      get_animal_pack_install_status: () => null,
      get_animal_pack_plan: () => plan,
      ...extra,
    };
    const handler = handlers[command];
    return handler ? Promise.resolve(handler(args)) : Promise.reject(new Error(command));
  });
}

const renderSection = () => render(<ToastProvider><AnimalPackSection /></ToastProvider>);

beforeEach(() => { invoke.mockReset(); });

test("without scene tags it explains the order and offers no download", async () => {
  respond(pack({ sceneReady: false }));
  renderSection();
  expect(await screen.findByText(/Set up scene tags first/)).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Download and set up…" })).not.toBeInTheDocument();
});

test("setting up downloads every listed file after approval", async () => {
  respond(pack({}), { start_animal_pack_install: () => null });
  renderSection();
  expect(await screen.findByText("Not set up")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Download and set up…" }));
  const dialog = await screen.findByRole("dialog", { name: "Set up animal names" });
  await userEvent.click(within(dialog).getByRole("button", { name: /^Download/ }));
  expect(invoke).toHaveBeenCalledWith("start_animal_pack_install", {
    artifactIds: ["megadetector-v6-apa-rtdetr-c-onnx", "bioclip-2-image-f16-onnx"],
  });
});

test("an installed pack shows its counts and runs on existing images", async () => {
  respond(pack({ installed: true, active: true, enabled: true, detected: 120, withAnimals: 80, missing: 40,
    estimatedSeconds: 60, diskBytes: 819_430_044 }), { run_animal_pack: () => 40 });
  renderSection();
  expect(await screen.findByText("Ready")).toBeInTheDocument();
  expect(screen.getByText(/80 images with animals of 120 images checked/)).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Run on existing images" }));
  const dialog = await screen.findByRole("dialog", { name: "Name animals in existing images" });
  await userEvent.click(within(dialog).getByRole("button", { name: "Start" }));
  expect(invoke).toHaveBeenCalledWith("run_animal_pack", undefined);
  expect(await screen.findByText("40 images queued for animal names.")).toBeInTheDocument();
});

test("the switch shows or hides animal names", async () => {
  respond(pack({ installed: true, active: true, enabled: false, detected: 10, withAnimals: 4 }),
    { set_animal_pack_enabled: () => null });
  renderSection();
  await userEvent.click(await screen.findByRole("checkbox", { name: "Show animal names" }));
  expect(invoke).toHaveBeenCalledWith("set_animal_pack_enabled", { enabled: true });
});

test("shows the section heading in Spanish", async () => {
  applyLanguage("es");
  respond(pack({}));
  renderSection();
  expect(screen.getByRole("heading", { name: "Nombres de animales" })).toBeInTheDocument();
  await userEvent.click(await screen.findByRole("button", { name: "Descargar y configurar…" }));
  expect(await screen.findByRole("dialog", { name: "Configurar nombres de animales" })).toBeInTheDocument();
});
