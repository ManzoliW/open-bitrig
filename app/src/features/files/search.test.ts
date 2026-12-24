import { describe, expect, it } from "vitest";
import { findFiles, lineNumbers, parts, ranges } from "./search";

const paths = ["README.md", "app/src/main.ts", "docs/main/notes.md", "ios/Main.swift", "ios/MainTests/LoginTests.swift"];
const found = (query: string) => findFiles(paths, query, 10).map(hit => hit.path);

describe("findFiles", () => {
  it("puts matches in the name before those in a folder", () => {
    expect(found("main").slice(0, 2).sort()).toEqual(["app/src/main.ts", "ios/Main.swift"]);
    expect(found("main").slice(2).sort()).toEqual(["docs/main/notes.md", "ios/MainTests/LoginTests.swift"]);
  });
  it("matches a path with either slash", () => {
    expect(found("src/main")).toEqual(["app/src/main.ts"]);
    expect(found("src\\main")).toEqual(["app/src/main.ts"]);
  });
  it("marks the matched letters in the whole path", () => {
    const [hit] = findFiles(paths, "login", 1);
    expect(hit.path.slice(hit.indices[0], hit.indices.at(-1)! + 1)).toBe("Login");
  });
  it("finds nothing for an empty or unknown name, and keeps to the limit", () => {
    expect(found("  ")).toEqual([]);
    expect(found("zzz")).toEqual([]);
    expect(findFiles(paths, "main", 1)).toHaveLength(1);
  });
});

describe("marking", () => {
  it("cuts text at the ranges", () => {
    expect(parts("a needle b", [[2, 8]])).toEqual([
      { text: "a ", marked: false }, { text: "needle", marked: true }, { text: " b", marked: false },
    ]);
    expect(parts("xx", [[0, 1], [1, 2]]).map(p => p.marked)).toEqual([true, true]);
    expect(parts("", [])).toEqual([]);
  });
  it("joins neighbouring indices", () => {
    expect(ranges([1, 2, 5])).toEqual([[1, 3], [5, 6]]);
    expect(ranges([])).toEqual([]);
  });
});

it("numbers the lines as an editor does", () => {
  expect(lineNumbers("a\nb\n")).toBe("1\n2");
  expect(lineNumbers("a\n\nb")).toBe("1\n2\n3");
  expect(lineNumbers("")).toBe("1");
  expect(lineNumbers("\n")).toBe("1");
});
