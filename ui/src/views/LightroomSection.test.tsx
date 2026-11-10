import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import type { LightroomPluginStatusDto } from "../bindings/LightroomPluginStatusDto";
import { ToastProvider } from "../components/Toast";
import { LightroomSection, openedInLightroomMessage } from "./LightroomSection";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (command: string, args?: unknown) => invoke(command, args),
  convertFileSrc: (path: string) => path,
}));

function respond(status: LightroomPluginStatusDto, after: LightroomPluginStatusDto = status) {
  invoke.mockImplementation((command: string) => {
    if (command === "get_lightroom_plugin") return Promise.resolve({ status });
    if (command === "install_lightroom_plugin" || command === "remove_lightroom_plugin")
      return Promise.resolve({ status: after });
    return Promise.reject(new Error(command));
  });
}

const renderSection = () => render(<ToastProvider><LightroomSection /></ToastProvider>);

beforeEach(() => { invoke.mockReset(); });

it("is hidden where Lightroom Classic does not run", async () => {
  respond("unsupported");
  renderSection();
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("get_lightroom_plugin", undefined));
  await waitFor(() => expect(screen.queryByRole("heading", { name: "Lightroom Classic" }))
    .not.toBeInTheDocument());
});

it("asks to open Lightroom Classic once before installing", async () => {
  respond("notDetected");
  renderSection();
  expect(await screen.findByText("Lightroom Classic not found")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Install plug-in" })).toBeDisabled();
});

it("installs the plug-in and asks for a restart", async () => {
  respond("notInstalled", "installed");
  renderSection();
  await userEvent.click(await screen.findByRole("button", { name: "Install plug-in" }));
  expect(invoke).toHaveBeenCalledWith("install_lightroom_plugin", undefined);
  expect(await screen.findByText("Plug-in installed. Restart Lightroom Classic to use it.")).toBeInTheDocument();
  expect(screen.getByText("Installed")).toBeInTheDocument();
});

it("updates an outdated plug-in and removes it after confirming", async () => {
  respond("outdated", "notInstalled");
  renderSection();
  expect(await screen.findByText("Update available")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Remove…" }));
  expect(invoke).not.toHaveBeenCalledWith("remove_lightroom_plugin", undefined);
  await userEvent.click(screen.getByRole("button", { name: "Remove" }));
  expect(await screen.findByText("Not installed")).toBeInTheDocument();
  expect(invoke).toHaveBeenCalledWith("remove_lightroom_plugin", undefined);
});

it("shows install errors from Rust", async () => {
  invoke.mockImplementation((command: string) => command === "get_lightroom_plugin"
    ? Promise.resolve({ status: "notInstalled" })
    // Commands reject with the message Rust chose.
    : Promise.reject("The plug-in could not be installed. Quit Lightroom Classic and try again."));
  renderSection();
  await userEvent.click(await screen.findByRole("button", { name: "Install plug-in" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Quit Lightroom Classic");
});

it("describes a handoff", () => {
  expect(openedInLightroomMessage({ sent: 1, offline: 0, missing: 0, unrepresentable: 0, lightroomStarted: true }))
    .toBe("Sent 1 image to Lightroom Classic.");
  expect(openedInLightroomMessage({ sent: 4, offline: 2, missing: 1, unrepresentable: 1, lightroomStarted: false }))
    .toBe("Sent 4 images. Open Lightroom Classic to see the collection. Left out: 2 images in disconnected "
      + "folders, 1 image no longer on disk, 1 image Lightroom cannot open.");
});
