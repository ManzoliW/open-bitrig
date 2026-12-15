// Driving the app from the preview: a click taps where it lands, keys type
// into the focused field, and the wheel scrolls. Each becomes `sim.act` on
// the run's simulator (iOS: the app's rig helper does it; see
// docs/decisions/014-sim-input.md).

import { useEffect, useRef } from "react";
import type { ClipboardEvent, KeyboardEvent, MouseEvent, WheelEvent } from "react";
import type { RigClient } from "../../lib/rpc";
import type { UiAction } from "../../proto/UiAction";

/** Where a click landed, as fractions of the screen (0 to 1), or null outside it. */
export function relativePoint(
  rect: { left: number; top: number; width: number; height: number },
  clientX: number,
  clientY: number,
): { x: number; y: number } | null {
  if (rect.width <= 0 || rect.height <= 0) return null;
  const x = (clientX - rect.left) / rect.width;
  const y = (clientY - rect.top) / rect.height;
  if (x < 0 || x > 1 || y < 0 || y > 1) return null;
  return { x, y };
}

type Key = { key: string; ctrlKey: boolean; metaKey: boolean; altKey: boolean };

/**
 * What a key press does in the app: text to type, a key to press, or
 * nothing (shortcuts stay with the page).
 */
export function keyInput(e: Key): { text: string } | { key: string } | null {
  if (e.ctrlKey || e.metaKey) return null;
  switch (e.key) {
    case "Enter":
      return { key: "return" };
    case "Backspace":
      return { key: "delete" };
    case "Tab":
      return { key: "tab" };
    case "Escape":
      return { key: "escape" };
  }
  return e.key.length === 1 ? { text: e.key } : null;
}

/** The wheel's direction, as content moving into view. */
export function wheelDirection(deltaX: number, deltaY: number): string | null {
  if (Math.abs(deltaY) >= Math.abs(deltaX)) {
    if (deltaY > 0) return "down";
    if (deltaY < 0) return "up";
    return null;
  }
  return deltaX > 0 ? "right" : "left";
}

/** Typed characters wait this long for more, then go as one request. */
const TYPE_BATCH_MS = 120;
/** One scroll per this long, however fast the wheel turns. */
const WHEEL_MS = 450;

/**
 * Handlers for the preview's screen, acting on simulator `udid` while
 * `enabled`. `say` shows what happened.
 */
export function useSimInput(client: RigClient, udid: string, enabled: boolean, say: (note: string) => void) {
  const typed = useRef("");
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const lastWheel = useRef(0);
  // Actions go one after another, in the order they were made.
  const queue = useRef<Promise<unknown>>(Promise.resolve());

  const act = (action: UiAction, quiet = false) => {
    queue.current = queue.current.then(async () => {
      try {
        const acted = await client.call("sim.act", { simulator: udid, action });
        if (!quiet) say(acted.done);
      } catch (e) {
        say((e as Error).message);
      }
    });
  };

  const flush = () => {
    if (timer.current) clearTimeout(timer.current);
    timer.current = null;
    const text = typed.current;
    typed.current = "";
    if (text) act({ action: "type", text });
  };

  // Typing still waiting goes out when the preview closes or switches.
  const flushRef = useRef(flush);
  flushRef.current = flush;
  useEffect(() => () => flushRef.current(), [udid]);

  if (!enabled) return null;

  return {
    onClick(e: MouseEvent<HTMLElement>) {
      const point = relativePoint(e.currentTarget.getBoundingClientRect(), e.clientX, e.clientY);
      if (!point) return;
      flush();
      act({ action: "tap", target: { ...point, relative: true } });
    },
    onKeyDown(e: KeyboardEvent<HTMLElement>) {
      const input = keyInput(e);
      if (!input) return;
      e.preventDefault();
      if ("text" in input) {
        typed.current += input.text;
        if (timer.current) clearTimeout(timer.current);
        timer.current = setTimeout(flush, TYPE_BATCH_MS);
      } else {
        flush();
        act({ action: "press", key: input.key });
      }
    },
    onPaste(e: ClipboardEvent<HTMLElement>) {
      const text = e.clipboardData.getData("text/plain");
      if (!text) return;
      e.preventDefault();
      flush();
      act({ action: "type", text });
    },
    onWheel(e: WheelEvent<HTMLElement>) {
      const direction = wheelDirection(e.deltaX, e.deltaY);
      const now = Date.now();
      if (!direction || now - lastWheel.current < WHEEL_MS) return;
      lastWheel.current = now;
      const point = relativePoint(e.currentTarget.getBoundingClientRect(), e.clientX, e.clientY);
      const target = point ? { ...point, relative: true } : undefined;
      act({ action: "scroll", direction, target }, true);
    },
  };
}

export type SimInput = NonNullable<ReturnType<typeof useSimInput>>;
