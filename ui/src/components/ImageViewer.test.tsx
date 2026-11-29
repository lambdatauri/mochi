import { fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";

import { applyLanguage } from "../i18n";
import { ImageViewer } from "./ImageViewer";

vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (path: string, protocol: string) => `${protocol}://localhost/${path}`,
}));

/** A view holding a paged list, as the Library, groups, and sequences do. */
function Harness({ pages, startAt = "a", onClose = () => undefined }: {
  pages: string[][]; startAt?: string; onClose?: () => void;
}) {
  const [loaded, setLoaded] = useState(1);
  const [active, setActive] = useState(startAt);
  const ids = pages.slice(0, loaded).flat();
  return <ImageViewer assetId={active} title={`${active}.arw`} onClose={onClose} navigation={{
    ids, total: pages.flat().length, hasMore: loaded < pages.length,
    loadMore: () => setLoaded((count) => count + 1), onOpen: setActive,
  }} />;
}

const shown = () => screen.getByRole("img").getAttribute("src");

it("moves through the view's images with buttons and arrow keys", async () => {
  render(<Harness pages={[["a", "b", "c"]]} />);
  expect(shown()).toBe("mochi-preview://localhost/preview/a");
  expect(screen.getByRole("button", { name: "Previous image" })).toBeDisabled();
  await userEvent.click(screen.getByRole("button", { name: "Next image" }));
  expect(shown()).toContain("/preview/b");
  expect(screen.getByText("b.arw · 2 of 3")).toBeInTheDocument();
  await userEvent.keyboard("{ArrowRight}");
  expect(shown()).toContain("/preview/c");
  expect(screen.getByRole("button", { name: "Next image" })).toBeDisabled();
  await userEvent.keyboard("{ArrowLeft}");
  expect(shown()).toContain("/preview/b");
});

it("loads the next page when Next reaches the end of what is loaded", async () => {
  render(<Harness pages={[["a", "b"], ["c"]]} startAt="b" />);
  expect(screen.getByText("b.arw · 2 of 3")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Next image" }));
  expect(shown()).toContain("/preview/c");
});

it("closes with Escape, the close button, or a click outside the image", async () => {
  const onClose = vi.fn();
  const behind = vi.fn();
  document.addEventListener("keydown", behind);
  render(<Harness pages={[["a", "b"]]} onClose={onClose} />);
  await userEvent.keyboard("{Escape}");
  // The view behind does not also see Escape, so its selection is kept.
  expect(behind).not.toHaveBeenCalled();
  await userEvent.click(screen.getByRole("button", { name: "Close image" }));
  fireEvent.click(screen.getByRole("dialog"));
  expect(onClose).toHaveBeenCalledTimes(3);
  fireEvent.click(screen.getByRole("img"));
  expect(onClose).toHaveBeenCalledTimes(3);
  document.removeEventListener("keydown", behind);
});

it("renders the viewer controls and position in Spanish", () => {
  applyLanguage("es");
  render(<Harness pages={[["a", "b"]]} />);
  expect(screen.getByRole("button", { name: "Cerrar imagen" })).toBeInTheDocument();
  expect(screen.getByText("a.arw · 1 de 2")).toBeInTheDocument();
});
