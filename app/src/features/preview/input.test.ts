import { describe, expect, it } from "vitest";
import { containedRect, keyInput, relativePoint, wheelDirection } from "./input";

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

  it("finds a letterboxed screen inside its box", () => {
    // A tall phone screen in a wide box: bars left and right.
    const box = { left: 0, top: 0, width: 400, height: 200 };
    expect(containedRect(box, 100, 200)).toEqual({ left: 150, top: 0, width: 100, height: 200 });
    // A wide one in a tall box: bars above and below.
    expect(containedRect({ left: 10, top: 20, width: 100, height: 300 }, 200, 100)).toEqual({
      left: 10,
      top: 145,
      width: 100,
      height: 50,
    });
    // No image size yet: the whole box.
    expect(containedRect(box, 0, 0)).toEqual(box);
    // A click on the bar is off the screen.
    const screen = containedRect(box, 100, 200);
    expect(relativePoint(screen, 100, 100)).toBeNull();
    expect(relativePoint(screen, 200, 50)).toEqual({ x: 0.5, y: 0.25 });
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
