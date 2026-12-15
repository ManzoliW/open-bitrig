import { describe, expect, it } from "vitest";
import {
  CLOSED_DEG,
  FOLD_MS,
  INITIAL,
  POSTURES,
  displaySpec,
  emulatedNote,
  frameAt,
  halfTilt,
  hingeAt,
  hingeDeg,
  isClosed,
  letterbox,
  postureAt,
  reduce,
  shortName,
  visibleDisplay,
  type DuoEvent,
  type DuoState,
} from "./duo";

const run = (events: DuoEvent[], from: DuoState = INITIAL) => events.reduce(reduce, from);

describe("posture state machine", () => {
  it("starts open tall, on the inner display", () => {
    expect(INITIAL.posture).toBe("open-tall");
    expect(POSTURES[0].id).toBe("open-tall");
    expect(visibleDisplay(INITIAL.posture)).toBe("inner");
  });

  it("toggles between closed and the last open posture", () => {
    const closed = run([{ type: "toggle" }]);
    expect(closed.posture).toBe("closed");
    expect(visibleDisplay(closed.posture)).toBe("cover");
    expect(run([{ type: "toggle" }], closed).posture).toBe("open-tall");

    const book = run([{ type: "set", posture: "partially-folded" }, { type: "toggle" }, { type: "toggle" }]);
    expect(book.posture).toBe("partially-folded");
  });

  it("a tent shows the cover, and unfolds to the last open posture", () => {
    const tent = run([{ type: "set", posture: "partially-folded" }, { type: "set", posture: "tent" }]);
    expect(visibleDisplay(tent.posture)).toBe("cover");
    expect(run([{ type: "toggle" }], tent).posture).toBe("partially-folded");
  });

  it("ignores postures it does not know", () => {
    expect(run([{ type: "set", posture: "laptop" as never }])).toEqual(INITIAL);
  });
});

describe("hinge", () => {
  it("follows the 0 closed … 180 flat model", () => {
    expect(hingeDeg("closed")).toBe(0);
    expect(hingeDeg("open-tall")).toBe(180);
    expect(hingeDeg("partially-folded")).toBeGreaterThan(CLOSED_DEG);
    expect(isClosed(5)).toBe(true);
    expect(isClosed(6)).toBe(false);
    expect(postureAt(3)).toBe("closed");
    expect(postureAt(120)).toBe("partially-folded");
    expect(postureAt(178)).toBe("open-tall");
  });

  it("animates with easing, and jumps with reduced motion", () => {
    expect(hingeAt(180, 0, 0)).toBe(180);
    expect(hingeAt(180, 0, FOLD_MS / 2)).toBeCloseTo(90, 5);
    expect(hingeAt(180, 0, FOLD_MS / 4)).toBeGreaterThan(90);
    expect(hingeAt(180, 0, FOLD_MS)).toBe(0);
    expect(hingeAt(180, 0, 10, FOLD_MS, true)).toBe(0);
  });

  it("tilts each half by half the fold, 30° when partially folded", () => {
    expect(halfTilt(180)).toBe(0);
    expect(halfTilt(hingeDeg("partially-folded"))).toBe(30);
    expect(halfTilt(0)).toBe(90);
  });

  it("draws the cover once closed, and in a tent", () => {
    expect(frameAt(180, "open-tall")).toBe("inner");
    expect(frameAt(40, "closed")).toBe("inner");
    expect(frameAt(4, "closed")).toBe("cover");
    expect(frameAt(0, "tent")).toBe("cover");
  });
});

describe("frame geometry", () => {
  it("uses the Duo's point sizes", () => {
    expect([displaySpec("cover").width_pt, displaySpec("cover").height_pt]).toEqual([466, 678]);
    expect([displaySpec("inner").width_pt, displaySpec("inner").height_pt]).toEqual([669, 951]);
  });

  it("letterboxes a stand-in's screen into the Duo's display", () => {
    // iPhone SE (750 × 1334 px) into the cover's 466 × 678 pt.
    const fit = letterbox({ width: 466, height: 678 }, { width: 750, height: 1334 });
    expect(fit.height).toBeCloseTo(678);
    expect(fit.width).toBeCloseTo((750 * 678) / 1334);
    expect(fit.x).toBeCloseTo((466 - fit.width) / 2);
    expect(fit.y).toBe(0);
    expect(letterbox({ width: 10, height: 10 }, { width: 0, height: 0 })).toEqual({ x: 0, y: 0, width: 10, height: 10 });
  });

  it("names the stand-ins briefly", () => {
    expect(shortName("iPhone SE (3rd generation)")).toBe("iPhone SE 3");
    expect(shortName("iPad mini (A17 Pro)")).toBe("iPad mini");
    expect(shortName("iPhone 16e")).toBe("iPhone 16e");
    expect(emulatedNote("iPhone SE (3rd generation)", "iPad mini (A17 Pro)")).toBe(
      "Emulated: iPhone SE 3 → cover · iPad mini → inner · layout only",
    );
  });
});
