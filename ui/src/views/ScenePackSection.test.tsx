import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import type { DownloadPlanDto } from "../bindings/DownloadPlanDto";
import type { ScenePackDto } from "../bindings/ScenePackDto";
import { ToastProvider } from "../components/Toast";
import { applyLanguage } from "../i18n";
import { ScenePackSection } from "./ScenePackSection";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (command: string, args?: unknown) => invoke(command, args),
  convertFileSrc: (path: string) => path,
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: () => Promise.resolve(() => undefined),
}));

const pack = (overrides: Partial<ScenePackDto>): ScenePackDto => ({
  available: true, installed: false, active: false, enabled: false, problem: null,
  tags: ["milky way", "aurora", "fireworks"], embedded: 0, pending: 0, missing: 0, estimatedSeconds: 0, updating: 0, diskBytes: 0,
  ...overrides,
});

const plan: DownloadPlanDto = {
  items: [
    { artifactId: "siglip2-base-patch16-256-onnx", fileName: "vision_model.onnx", description: "SigLIP 2 scene model (ONNX)",
      sizeBytes: 371_992_072, source: "huggingface.co", purpose: "model" },
    { artifactId: "onnxruntime-1.31.1-linux-x64", fileName: "onnxruntime-linux-x64-1.31.1.tgz", description: "ONNX Runtime for CPU",
      sizeBytes: 11_413_655, source: "github.com", purpose: "cpu" },
  ],
  totalBytes: 383_405_727, requiredBytes: 440_000_000, freeBytes: 10_000_000_000, enoughSpace: true,
  destination: "/home/me/.local/share/mochi/models", note: null,
};

function respond(state: ScenePackDto, extra: Record<string, (args: unknown) => unknown> = {}) {
  invoke.mockImplementation((command: string, args?: unknown) => {
    const handlers: Record<string, (args: unknown) => unknown> = {
      get_scene_pack: () => state,
      get_scene_pack_install_status: () => null,
      get_scene_pack_plan: () => plan,
      ...extra,
    };
    const handler = handlers[command];
    return handler ? Promise.resolve(handler(args)) : Promise.reject(new Error(command));
  });
}

const renderSection = () => render(<ToastProvider><ScenePackSection /></ToastProvider>);

// A block body: a function returned from `beforeEach` would run as cleanup.
beforeEach(() => { invoke.mockReset(); });

test("setting up downloads every listed file after approval", async () => {
  respond(pack({}), { start_scene_pack_install: () => null });
  renderSection();
  expect(await screen.findByText("Not set up")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Download and set up…" }));
  const dialog = await screen.findByRole("dialog", { name: "Set up scene tags" });
  // The pack needs both files, so neither can be left out.
  const boxes = within(dialog).getAllByRole("checkbox");
  expect(boxes).toHaveLength(2);
  boxes.forEach((box) => { expect(box).toBeChecked(); expect(box).toBeDisabled(); });
  expect(within(dialog).getByText(/huggingface\.co and github\.com/)).toBeInTheDocument();
  await userEvent.click(within(dialog).getByRole("button", { name: /^Download/ }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("start_scene_pack_install",
    { artifactIds: ["siglip2-base-patch16-256-onnx", "onnxruntime-1.31.1-linux-x64"] }));
});

test("an active pack can be switched off and run on existing images", async () => {
  respond(pack({ installed: true, active: true, enabled: true, embedded: 1200, missing: 300, estimatedSeconds: 75,
    diskBytes: 401_000_000 }),
    { set_scene_pack_enabled: () => null, run_scene_pack: () => 300 });
  renderSection();
  expect(await screen.findByText(/1,200 images tagged · 300 images not yet · .* on disk/)).toBeInTheDocument();
  // The pill shows the pack's state; the switch shows whether tags are on.
  expect(screen.getByText("Ready")).toBeInTheDocument();
  expect(screen.getByRole("checkbox", { name: "Show scene tags" })).toBeChecked();

  await userEvent.click(screen.getByRole("checkbox", { name: "Show scene tags" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("set_scene_pack_enabled", { enabled: false }));
  expect(await screen.findByText("Hiding scene tags on 1,200 images…")).toBeInTheDocument();

  await userEvent.click(screen.getByRole("button", { name: "Run on existing images" }));
  const dialog = await screen.findByRole("dialog", { name: "Tag existing images" });
  expect(within(dialog).getByText(/about 1 min on this computer/)).toBeInTheDocument();
  await userEvent.click(within(dialog).getByRole("button", { name: "Tag 300 images" }));
  expect(await screen.findByText("300 images queued for scene tags.")).toBeInTheDocument();
});

test("remove asks first", async () => {
  respond(pack({ installed: true, active: true, enabled: true, embedded: 5 }), { remove_scene_pack: () => null });
  renderSection();
  await userEvent.click(await screen.findByRole("button", { name: "Remove…" }));
  const dialog = await screen.findByRole("dialog", { name: "Remove scene tags" });
  expect(invoke).not.toHaveBeenCalledWith("remove_scene_pack", undefined);
  await userEvent.click(within(dialog).getByRole("button", { name: "Remove" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("remove_scene_pack", undefined));
});

test("a pack that failed its check says why and cannot be run", async () => {
  respond(pack({ installed: true, active: false, problem: "The scene model is missing or changed. Set it up again.", missing: 10 }));
  renderSection();
  expect(await screen.findByText("Needs attention")).toBeInTheDocument();
  expect(screen.getByRole("alert")).toHaveTextContent("The scene model is missing or changed.");
  expect(screen.queryByRole("button", { name: "Run on existing images" })).not.toBeInTheDocument();
});

test("a tag rebuild in progress is shown", async () => {
  respond(pack({ installed: true, active: true, enabled: false, embedded: 1200, updating: 800 }));
  renderSection();
  expect(await screen.findByRole("status")).toHaveTextContent("Updating tags on 800 images…");
});

test("shows the section heading in Spanish", async () => {
  applyLanguage("es");
  respond(pack({}));
  renderSection();
  expect(screen.getByRole("heading", { name: "Etiquetas de escena" })).toBeInTheDocument();
  await userEvent.click(await screen.findByRole("button", { name: "Descargar y configurar…" }));
  expect(await screen.findByRole("dialog", { name: "Configurar etiquetas de escena" })).toBeInTheDocument();
});
