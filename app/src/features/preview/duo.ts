// The emulated iPhone Duo's posture, as plain functions so it can be
// tested (docs/decisions/012-duo-emulation.md). rig runs the app on two
// simulators at once, a small iPhone for the cover display and an iPad mini
// for the inner one; the posture only decides which of the two screens the
// frame shows, and how the hinge is drawn. Nothing is sent to the app: on
// a real Duo, folding is a size-class change, which is what switching
// between the two simulators shows.
//
// The hinge angle follows the usual foldable model: 0° closed, 180° flat,
// and anything at 5° or less counts as closed.

import { DEVICE_PRESETS } from "../../proto/devicePresets";
import type { DevicePreset } from "../../proto/DevicePreset";
import type { DisplaySpec } from "../../proto/DisplaySpec";

export const DUO: DevicePreset = DEVICE_PRESETS.find((p) => p.id === "iphone-duo")!;

export type DisplayId = "cover" | "inner";
export type PostureId = "open-tall" | "partially-folded" | "closed" | "tent";

/** Postures in the order the picker lists them (the preset's, default first). */
export const POSTURES = DUO.postures.map((p) => ({
  id: p.id as PostureId,
  name: p.name,
  display: p.display as DisplayId,
  hinge: p.hinge_deg,
}));

export function displaySpec(id: DisplayId): DisplaySpec {
  return DUO.displays.find((d) => d.id === id)!;
}

/** At or below this angle the device counts as closed. */
export const CLOSED_DEG = 5;
/** How long a fold or an unfold takes on screen. */
export const FOLD_MS = 600;

export type DuoState = {
  posture: PostureId;
  /** The open posture to go back to when unfolded. */
  lastOpen: PostureId;
};

export const INITIAL: DuoState = { posture: "open-tall", lastOpen: "open-tall" };

export type DuoEvent =
  /** The Fold / Unfold button, its palette command or its shortcut. */
  | { type: "toggle" }
  /** A posture picked from the list. */
  | { type: "set"; posture: PostureId };

function posture(id: PostureId) {
  return POSTURES.find((p) => p.id === id) ?? POSTURES[0];
}

/** The display the app is on: the cover when closed or in a tent. */
export function visibleDisplay(id: PostureId): DisplayId {
  return posture(id).display;
}

/** The hinge's resting angle in a posture. */
export function hingeDeg(id: PostureId): number {
  return posture(id).hinge;
}

export function isClosed(deg: number): boolean {
  return deg <= CLOSED_DEG;
}

export function reduce(state: DuoState, event: DuoEvent): DuoState {
  switch (event.type) {
    case "toggle":
      return visibleDisplay(state.posture) === "cover"
        ? { ...state, posture: state.lastOpen }
        : { posture: "closed", lastOpen: state.posture };
    case "set": {
      if (!POSTURES.some((p) => p.id === event.posture)) return state;
      const open = visibleDisplay(event.posture) === "inner";
      return { posture: event.posture, lastOpen: open ? event.posture : state.lastOpen };
    }
  }
}

/** The posture an angle shows, when only the angle is known (dragging, animating). */
export function postureAt(deg: number): PostureId {
  if (isClosed(deg)) return "closed";
  return deg < 170 ? "partially-folded" : "open-tall";
}

/** Ease in and out, 0..1 to 0..1. */
function ease(t: number): number {
  return t < 0.5 ? 4 * t * t * t : 1 - (-2 * t + 2) ** 3 / 2;
}

/**
 * The hinge's angle `elapsed` ms into a move from `from` to `to` that takes
 * `duration` ms. With reduced motion (or no duration) it is there at once.
 */
export function hingeAt(from: number, to: number, elapsed: number, duration = FOLD_MS, reduced = false): number {
  if (reduced || duration <= 0 || elapsed >= duration) return to;
  if (elapsed <= 0) return from;
  return from + (to - from) * ease(elapsed / duration);
}

/** Each half of the inner display turns this far from flat (react-mockframe: 30° half-open). */
export function halfTilt(deg: number): number {
  return Math.max(0, Math.min(90, (180 - deg) / 2));
}

/** What the frame draws at an angle: the cover once (nearly) closed, or in a tent. */
export function frameAt(deg: number, target: PostureId): DisplayId {
  if (target === "tent") return "cover";
  return isClosed(deg) ? "cover" : "inner";
}

/**
 * Where an image of `image` size goes inside a `box` keeping its shape
 * (letterboxed): the simulators' screens have other proportions than the
 * Duo's, so they are fitted, not stretched.
 */
export function letterbox(
  box: { width: number; height: number },
  image: { width: number; height: number },
): { x: number; y: number; width: number; height: number } {
  if (image.width <= 0 || image.height <= 0 || box.width <= 0 || box.height <= 0) {
    return { x: 0, y: 0, width: box.width, height: box.height };
  }
  const scale = Math.min(box.width / image.width, box.height / image.height);
  const width = image.width * scale;
  const height = image.height * scale;
  return { x: (box.width - width) / 2, y: (box.height - height) / 2, width, height };
}

/** "iPhone SE (3rd generation)" → "iPhone SE 3", "iPad mini (A17 Pro)" → "iPad mini". */
export function shortName(name: string): string {
  return name
    .replace(/\s*\((\d+)(?:st|nd|rd|th) generation\)/i, " $1")
    .replace(/\s*\([^)]*\)\s*$/, "")
    .trim();
}

/** "Emulated: iPhone SE 3 → cover · iPad mini → inner · layout only". */
export function emulatedNote(cover: string, inner: string): string {
  return `Emulated: ${shortName(cover)} → cover · ${shortName(inner)} → inner · layout only`;
}
