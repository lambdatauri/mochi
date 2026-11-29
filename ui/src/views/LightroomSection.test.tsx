import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import type { LightroomPluginStatusDto } from "../bindings/LightroomPluginStatusDto";
import { ToastProvider } from "../components/Toast";
import { applyLanguage } from "../i18n";
import { LightroomSection, openedInLightroomMessage } from "./LightroomSection";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (command: string, args?: unknown) => invoke(command, args),
  convertFileSrc: (path: string) => path,
}));

function respond(status: LightroomPluginStatusDto, after: LightroomPluginStatusDto = status) {
  invoke.mockImplementation((command: string) => {
    if (command === "get_lightroom_plugin") return Promise.resolve({ status, wine: null });
    if (command === "install_lightroom_plugin" || command === "remove_lightroom_plugin")
      return Promise.resolve({ status: after, wine: null });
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
    ? Promise.resolve({ status: "notInstalled", wine: null })
    // Commands reject with the message Rust chose.
    : Promise.reject("The plug-in could not be installed. Quit Lightroom Classic and try again."));
  renderSection();
  await userEvent.click(await screen.findByRole("button", { name: "Install plug-in" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Quit Lightroom Classic");
});

const found = { shortcut: "Lightroom Classic", prefix: "/home/ana/Prefixes/Adobe", launcher: "Neutron" };
const wineReady = {
  prefix: "/home/ana/Prefixes/Adobe", shortcut: "Lightroom Classic", launcher: "Neutron", found: null,
};
const notSetUp = { prefix: null, shortcut: null, launcher: null, found: null };

it("offers the Lightroom found under Wine on Linux", async () => {
  invoke.mockImplementation((command: string) => {
    if (command === "get_lightroom_plugin")
      return Promise.resolve({ status: "unsupported", wine: { ...notSetUp, found } });
    if (command === "use_found_lightroom_wine")
      return Promise.resolve({ status: "notInstalled", wine: wineReady });
    return Promise.reject(new Error(command));
  });
  renderSection();
  expect(await screen.findByText(/Found “Lightroom Classic” in \/home\/ana\/Prefixes\/Adobe/))
    .toBeInTheDocument();
  expect(screen.getByText("Lightroom Classic (Neutron)")).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Install plug-in" })).not.toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Use it" }));
  expect(invoke).toHaveBeenCalledWith("use_found_lightroom_wine", undefined);
  expect(await screen.findByText("Wine folder: /home/ana/Prefixes/Adobe")).toBeInTheDocument();
  expect(screen.getByText("Started with “Lightroom Classic”.")).toBeInTheDocument();
  expect(screen.getByText("Lightroom Classic (Neutron) is set up.")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Install plug-in" })).toBeEnabled();
});

it("keeps the setup when choosing a Wine folder is canceled", async () => {
  invoke.mockImplementation((command: string) => {
    if (command === "get_lightroom_plugin")
      return Promise.resolve({ status: "unsupported", wine: notSetUp });
    if (command === "choose_lightroom_wine_prefix") return Promise.resolve(null);
    return Promise.reject(new Error(command));
  });
  renderSection();
  expect(await screen.findByText("Lightroom Classic under Wine")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Choose Wine folder…" }));
  expect(invoke).toHaveBeenCalledWith("choose_lightroom_wine_prefix", undefined);
  expect(screen.getByRole("button", { name: "Choose Wine folder…" })).toBeEnabled();
  expect(screen.queryByRole("alert")).not.toBeInTheDocument();
});

it("stops using Lightroom under Wine after confirming", async () => {
  invoke.mockImplementation((command: string) => {
    if (command === "get_lightroom_plugin")
      return Promise.resolve({ status: "installed", wine: { ...wineReady, shortcut: null, launcher: "Wine" } });
    if (command === "forget_lightroom_wine")
      return Promise.resolve({ status: "unsupported", wine: notSetUp });
    return Promise.reject(new Error(command));
  });
  renderSection();
  expect(await screen.findByText("No Lightroom shortcut was found, so start Lightroom Classic yourself."))
    .toBeInTheDocument();
  expect(screen.getByText("Lightroom Classic (Wine)")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Stop using…" }));
  await userEvent.click(screen.getByRole("button", { name: "Stop using" }));
  expect(invoke).toHaveBeenCalledWith("forget_lightroom_wine", undefined);
  expect(await screen.findByRole("button", { name: "Choose Wine folder…" })).toBeInTheDocument();
  expect(screen.queryByText("Installed")).not.toBeInTheDocument();
});

it("describes a handoff", () => {
  expect(openedInLightroomMessage({ sent: 1, offline: 0, missing: 0, unrepresentable: 0, lightroomStarted: true }))
    .toBe("Sent 1 image to Lightroom Classic.");
  expect(openedInLightroomMessage({ sent: 4, offline: 2, missing: 1, unrepresentable: 1, lightroomStarted: false }))
    .toBe("Sent 4 images. Open Lightroom Classic to see the collection. Left out: 2 images in disconnected "
      + "folders, 1 image no longer on disk, 1 image Lightroom cannot open.");
});

it("localizes plug-in labels in Spanish", async () => {
  applyLanguage("es");
  respond("notInstalled");
  renderSection();
  expect(await screen.findByText("Sin instalar")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Instalar complemento" })).toBeEnabled();
});
