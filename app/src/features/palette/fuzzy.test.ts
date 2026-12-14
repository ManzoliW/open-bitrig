import { describe, expect, it } from "vitest";
import { fuzzyFilter, fuzzyMatch } from "./fuzzy";

describe("fuzzyMatch", () => {
  it("matches everything with an empty query", () => {
    expect(fuzzyMatch("", "Run")).toEqual({ score: 0, indices: [] });
    expect(fuzzyMatch("  ", "Run")).toEqual({ score: 0, indices: [] });
  });

  it("needs every character in order", () => {
    expect(fuzzyMatch("rn", "Run")).not.toBeNull();
    expect(fuzzyMatch("nr", "Run")).toBeNull();
    expect(fuzzyMatch("x", "Run")).toBeNull();
  });

  it("ignores case and spaces in the query", () => {
    expect(fuzzyMatch("TOG th", "Toggle theme")?.indices).toEqual([0, 1, 2, 7, 8]);
  });

  it("reports substring positions", () => {
    expect(fuzzyMatch("build", "Open build: HelloRig")?.indices).toEqual([5, 6, 7, 8, 9]);
  });

  it("prefers word starts for scattered matches", () => {
    expect(fuzzyMatch("sp", "Switch project")?.indices).toEqual([0, 7]);
  });

  it("ranks substrings and word starts above scattered letters", () => {
    const a = fuzzyMatch("stop", "Stop")!;
    const b = fuzzyMatch("stop", "Switch to project")!;
    expect(a.score).toBeGreaterThan(b.score);
  });
});

describe("fuzzyFilter", () => {
  const items = ["Run", "Build", "Stop", "Toggle theme", "Close tab"];

  it("keeps the order when the query is empty", () => {
    expect(fuzzyFilter(items, "", (x) => x).map((r) => r.item)).toEqual(items);
  });

  it("drops non-matches and puts the best first", () => {
    const got = fuzzyFilter(items, "t", (x) => x).map((r) => r.item);
    expect(got[0]).toBe("Toggle theme");
    expect(got).not.toContain("Run");
    expect(fuzzyFilter(items, "clt", (x) => x).map((r) => r.item)).toEqual(["Close tab"]);
  });
});
