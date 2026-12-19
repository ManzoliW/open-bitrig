// A drag handle that resizes the pane beside it, in pixels. Tiny on purpose:
// a resizable-panels library is far bigger than the two or three dividers
// rig needs. The size is remembered per `id` in localStorage.

import { useCallback, useEffect, useRef, useState } from "react";
import type { KeyboardEvent, PointerEvent } from "react";

type Options = {
  /** localStorage key suffix. */
  id: string;
  initial: number;
  min: number;
  max: number;
};

/** A pane size that a `Splitter` changes and that survives reloads. */
export function usePaneSize({ id, initial, min, max }: Options) {
  const key = `rig.pane.${id}`;
  const [size, setSize] = useState(() => {
    try {
      const saved = Number(localStorage.getItem(key));
      return saved >= min && saved <= max ? saved : initial;
    } catch {
      return initial;
    }
  });
  const set = useCallback(
    (next: number) => setSize(Math.round(Math.min(max, Math.max(min, next)))),
    [min, max],
  );
  useEffect(() => {
    try {
      localStorage.setItem(key, String(size));
    } catch {
      // Private mode: the size just isn't remembered.
    }
  }, [key, size]);
  return [size, set] as const;
}

type Props = {
  /** "x": a vertical bar that resizes widths; "y": a horizontal bar for heights. */
  axis: "x" | "y";
  size: number;
  onSize: (size: number) => void;
  /** -1 when the pane is before the bar (left or top), 1 when after it. */
  side: -1 | 1;
  label: string;
};

export function Splitter({ axis, size, onSize, side, label }: Props) {
  const start = useRef<{ pos: number; size: number } | null>(null);
  const pos = (e: PointerEvent) => (axis === "x" ? e.clientX : e.clientY);
  const trackPointer = (e: PointerEvent<HTMLDivElement>) => {
    if (axis !== "x") return;
    const bounds = e.currentTarget.getBoundingClientRect();
    const y = Math.max(0, Math.min(bounds.height, e.clientY - bounds.top));
    e.currentTarget.style.setProperty("--resize-y", `${y}px`);
    const body = e.currentTarget.parentElement;
    if (!body?.classList.contains("workspace-body")) return;
    const workspace = body.parentElement;
    if (!workspace) return;
    const inset = Number.parseFloat(getComputedStyle(workspace).getPropertyValue("--workspace-inset")) || 0;
    workspace.style.setProperty("--resize-y", `${e.clientY - workspace.getBoundingClientRect().top - inset}px`);
    workspace.style.setProperty("--resize-x", side === -1 ? "0%" : "100%");
    workspace.dataset.resizeActive = "true";
  };
  const leave = (e: PointerEvent<HTMLDivElement>) => {
    if (!start.current) e.currentTarget.parentElement?.parentElement?.removeAttribute("data-resize-active");
  };

  const down = (e: PointerEvent<HTMLDivElement>) => {
    trackPointer(e);
    e.currentTarget.setAttribute("data-dragging", "true");
    e.currentTarget.setPointerCapture(e.pointerId);
    start.current = { pos: pos(e), size };
  };
  const move = (e: PointerEvent<HTMLDivElement>) => {
    trackPointer(e);
    if (!start.current) return;
    // A pane before the bar grows as the bar moves forward; one after shrinks.
    onSize(start.current.size - side * (pos(e) - start.current.pos));
  };
  const up = (e: PointerEvent<HTMLDivElement>) => {
    e.currentTarget.removeAttribute("data-dragging");
    start.current = null;
    if (!e.currentTarget.matches(":hover")) e.currentTarget.parentElement?.parentElement?.removeAttribute("data-resize-active");
  };
  const key = (e: KeyboardEvent) => {
    const step = e.shiftKey ? 48 : 12;
    const fwd = axis === "x" ? "ArrowRight" : "ArrowDown";
    const back = axis === "x" ? "ArrowLeft" : "ArrowUp";
    if (e.key === fwd) onSize(size - side * step);
    else if (e.key === back) onSize(size + side * step);
    else return;
    e.preventDefault();
  };

  return (
    <div
      className={`splitter splitter-${axis}`}
      data-side={side}
      role="separator"
      aria-orientation={axis === "x" ? "vertical" : "horizontal"}
      aria-label={label}
      aria-valuenow={size}
      tabIndex={0}
      onPointerDown={down}
      onPointerEnter={trackPointer}
      onPointerLeave={leave}
      onPointerMove={move}
      onPointerUp={up}
      onPointerCancel={up}
      onLostPointerCapture={up}
      onKeyDown={key}
    />
  );
}
