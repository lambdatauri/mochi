import { applyLanguage } from "../i18n";
import { fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";

import { ResizeHandle } from "./ResizeHandle";

function Harness({ side = "end", onCommit = () => undefined }: {
  side?: "start" | "end"; onCommit?: (width: number) => void;
}) {
  const [value, setValue] = useState(200);
  return <ResizeHandle label="Resize pane" value={value} min={100} max={300} defaultValue={200}
    side={side} onChange={setValue} onCommit={(width) => { setValue(width); onCommit(width); }} />;
}

const handle = () => screen.getByRole("separator", { name: "Resize pane" });

afterEach(() => document.body.classList.remove("resizing"));

it("exposes separator semantics", () => {
  render(<Harness />);
  expect(handle()).toHaveAttribute("aria-orientation", "vertical");
  expect(handle()).toHaveAttribute("aria-valuenow", "200");
  expect(handle()).toHaveAttribute("aria-valuemin", "100");
  expect(handle()).toHaveAttribute("aria-valuemax", "300");
  expect(handle()).toHaveAttribute("tabindex", "0");
});

it("steps with the arrow keys toward the pane's growing edge", () => {
  const onCommit = vi.fn();
  render(<Harness onCommit={onCommit} />);
  fireEvent.keyDown(handle(), { key: "ArrowRight" });
  expect(handle()).toHaveAttribute("aria-valuenow", "216");
  expect(onCommit).toHaveBeenLastCalledWith(216);
  fireEvent.keyDown(handle(), { key: "ArrowLeft" });
  expect(handle()).toHaveAttribute("aria-valuenow", "200");
});

it("grows a start-side pane with ArrowLeft", () => {
  render(<Harness side="start" />);
  fireEvent.keyDown(handle(), { key: "ArrowLeft" });
  expect(handle()).toHaveAttribute("aria-valuenow", "216");
  fireEvent.keyDown(handle(), { key: "ArrowRight" });
  expect(handle()).toHaveAttribute("aria-valuenow", "200");
});

it("jumps with Home and End, clamps, and resets with Enter or double-click", () => {
  render(<Harness />);
  fireEvent.keyDown(handle(), { key: "End" });
  fireEvent.keyDown(handle(), { key: "ArrowRight" });
  expect(handle()).toHaveAttribute("aria-valuenow", "300");
  fireEvent.keyDown(handle(), { key: "Home" });
  expect(handle()).toHaveAttribute("aria-valuenow", "100");
  fireEvent.keyDown(handle(), { key: "Enter" });
  expect(handle()).toHaveAttribute("aria-valuenow", "200");
  fireEvent.keyDown(handle(), { key: "End" });
  fireEvent.doubleClick(handle());
  expect(handle()).toHaveAttribute("aria-valuenow", "200");
});

it("resizes live while dragging and commits once on release", () => {
  const onCommit = vi.fn();
  render(<Harness onCommit={onCommit} />);
  fireEvent.pointerDown(handle(), { button: 0, pointerId: 1, clientX: 500 });
  expect(document.body).toHaveClass("resizing");
  fireEvent.pointerMove(handle(), { pointerId: 1, clientX: 540 });
  expect(handle()).toHaveAttribute("aria-valuenow", "240");
  fireEvent.pointerMove(handle(), { pointerId: 1, clientX: 900 });
  expect(handle()).toHaveAttribute("aria-valuenow", "300");
  expect(onCommit).not.toHaveBeenCalled();
  fireEvent.pointerUp(handle(), { pointerId: 1, clientX: 900 });
  expect(onCommit).toHaveBeenCalledTimes(1);
  expect(onCommit).toHaveBeenCalledWith(300);
  expect(document.body).not.toHaveClass("resizing");
});

it("drags a start-side pane wider when moving left", () => {
  render(<Harness side="start" />);
  fireEvent.pointerDown(handle(), { button: 0, pointerId: 1, clientX: 500 });
  fireEvent.pointerMove(handle(), { pointerId: 1, clientX: 460 });
  expect(handle()).toHaveAttribute("aria-valuenow", "240");
});

it("ignores secondary buttons", () => {
  render(<Harness />);
  fireEvent.pointerDown(handle(), { button: 2, pointerId: 1, clientX: 500 });
  fireEvent.pointerMove(handle(), { pointerId: 1, clientX: 540 });
  expect(handle()).toHaveAttribute("aria-valuenow", "200");
  expect(document.body).not.toHaveClass("resizing");
});

it("commits the last width when the pointer is cancelled", () => {
  const onCommit = vi.fn();
  render(<Harness onCommit={onCommit} />);
  fireEvent.pointerDown(handle(), { button: 0, pointerId: 1, clientX: 500 });
  fireEvent.pointerMove(handle(), { pointerId: 1, clientX: 520 });
  fireEvent.pointerCancel(handle(), { pointerId: 1 });
  expect(onCommit).toHaveBeenCalledWith(220);
});

it("clears the drag cursor when unmounted mid-drag", () => {
  const { unmount } = render(<Harness />);
  fireEvent.pointerDown(handle(), { button: 0, pointerId: 1, clientX: 500 });
  unmount();
  expect(document.body).not.toHaveClass("resizing");
});

const renderAt = (renderedWidth: number, side: "start" | "end" = "end") => {
  const onCommit = vi.fn();
  render(<div data-testid="pane"><Harness side={side} onCommit={onCommit} /></div>);
  vi.spyOn(screen.getByTestId("pane"), "getBoundingClientRect")
    .mockReturnValue({ width: renderedWidth } as DOMRect);
  return onCommit;
};

it("drags from the rendered width when the pane is narrower than stored", () => {
  renderAt(150);
  fireEvent.pointerDown(handle(), { button: 0, pointerId: 1, clientX: 500 });
  fireEvent.pointerMove(handle(), { pointerId: 1, clientX: 510 });
  expect(handle()).toHaveAttribute("aria-valuenow", "160");
});

it("steps from the rendered width when the pane is narrower than stored", () => {
  const onCommit = renderAt(150);
  fireEvent.keyDown(handle(), { key: "ArrowLeft" });
  expect(onCommit).toHaveBeenLastCalledWith(134);
});

it("exposes the caller's Spanish label", () => {
  applyLanguage("es");
  render(<ResizeHandle label="Cambiar tamaño del panel" value={200} min={100} max={300}
    defaultValue={200} side="end" onChange={vi.fn()} onCommit={vi.fn()} />);
  expect(screen.getByRole("separator", { name: "Cambiar tamaño del panel" })).toBeInTheDocument();
});
