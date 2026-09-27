import { useEffect, useRef, type KeyboardEvent, type PointerEvent } from "react";

import { clamp } from "../usePersistentState";

const STEP = 16;

export type ResizeHandleProps = {
  label: string;
  value: number;
  min: number;
  max: number;
  defaultValue: number;
  /** The pane edge the handle sits on: an "end" pane grows rightward, a "start" pane leftward. */
  side: "start" | "end";
  /** A live width during a drag; not stored. */
  onChange: (width: number) => void;
  /** A settled width to store. */
  onCommit: (width: number) => void;
};

/** A vertical splitter that resizes its pane by pointer or keyboard. */
export function ResizeHandle({ label, value, min, max, defaultValue, side, onChange, onCommit }: ResizeHandleProps) {
  const drag = useRef<{ x: number; width: number; last: number } | null>(null);
  const direction = side === "end" ? 1 : -1;

  // Layout can render a pane narrower than its stored width; resize from what is shown.
  const shown = (handle: HTMLElement) => {
    const rendered = handle.parentElement?.getBoundingClientRect().width ?? 0;
    return rendered > 0 ? Math.min(value, Math.round(rendered)) : value;
  };

  // A pane can unmount mid-drag; never leave the page stuck in resize mode.
  useEffect(() => () => document.body.classList.remove("resizing"), []);

  const onPointerDown = (event: PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return;
    event.preventDefault();
    const width = shown(event.currentTarget);
    drag.current = { x: event.clientX, width, last: width };
    event.currentTarget.setPointerCapture?.(event.pointerId);
    document.body.classList.add("resizing");
  };
  const onPointerMove = (event: PointerEvent<HTMLDivElement>) => {
    const current = drag.current;
    if (current === null) return;
    current.last = clamp(current.width + (event.clientX - current.x) * direction, min, max);
    onChange(current.last);
  };
  const onPointerEnd = () => {
    const current = drag.current;
    if (current === null) return;
    drag.current = null;
    document.body.classList.remove("resizing");
    onCommit(current.last);
  };
  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    const width = event.key === "ArrowRight" || event.key === "ArrowLeft" ? shown(event.currentTarget) : value;
    const next = event.key === "ArrowRight" ? width + STEP * direction
      : event.key === "ArrowLeft" ? width - STEP * direction
      : event.key === "Home" ? min
      : event.key === "End" ? max
      : event.key === "Enter" ? defaultValue
      : null;
    if (next === null) return;
    event.preventDefault();
    onCommit(clamp(next, min, max));
  };

  return <div className={`resize-handle ${side}`} role="separator" aria-orientation="vertical"
    aria-label={label} aria-valuenow={value} aria-valuemin={min} aria-valuemax={max} tabIndex={0}
    onPointerDown={onPointerDown} onPointerMove={onPointerMove} onPointerUp={onPointerEnd}
    onPointerCancel={onPointerEnd} onKeyDown={onKeyDown} onDoubleClick={() => onCommit(defaultValue)} />;
}
