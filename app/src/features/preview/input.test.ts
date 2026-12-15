import { describe, expect, it } from "vitest";
import { keyInput, relativePoint, wheelDirection } from "./input";

const key = (k: string, mods: Partial<{ ctrlKey: boolean; metaKey: boolean; altKey: boolean }> = {}) => ({
  key: k,
  ctrlKey: false,
  metaKey: false,
  altKey: false,
  ...mods,
});

describe("driving the app from the preview", () => {
  it("turns a click into a point on the screen, as fractions", () => {
    const rect = { left: 100, top: 50, width: 200, height: 400 };
    expect(relativePoint(rect, 200, 250)).toEqual({ x: 0.5, y: 0.5 });
    expect(relativePoint(rect, 100, 50)).toEqual({ x: 0, y: 0 });
    expect(relativePoint(rect, 99, 250)).toBeNull();
    expect(relativePoint({ ...rect, width: 0 }, 100, 50)).toBeNull();
  });

  it("types characters, presses editing keys and leaves shortcuts alone", () => {
    expect(keyInput(key("a"))).toEqual({ text: "a" });
    expect(keyInput(key("É", { altKey: true }))).toEqual({ text: "É" });
    expect(keyInput(key(" "))).toEqual({ text: " " });
    expect(keyInput(key("Enter"))).toEqual({ key: "return" });
    expect(keyInput(key("Backspace"))).toEqual({ key: "delete" });
    expect(keyInput(key("Escape"))).toEqual({ key: "escape" });
    expect(keyInput(key("c", { ctrlKey: true }))).toBeNull();
    expect(keyInput(key("r", { metaKey: true }))).toBeNull();
    expect(keyInput(key("ArrowDown"))).toBeNull();
    expect(keyInput(key("Shift"))).toBeNull();
  });

  it("scrolls the way the wheel turns", () => {
    expect(wheelDirection(0, 120)).toBe("down");
    expect(wheelDirection(0, -3)).toBe("up");
    expect(wheelDirection(40, 2)).toBe("right");
    expect(wheelDirection(-40, 2)).toBe("left");
    expect(wheelDirection(0, 0)).toBeNull();
  });
});
