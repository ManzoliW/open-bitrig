import { describe, expect, it } from "vitest";
import { chunkLog, findMatches, highlightParts, lineKind, splitLog, LAUNCH_MARK } from "./logText";

const run = (log: string) => ({ log, info: { kind: "run" } });

describe("log text", () => {
  it("splits a run's log at the launch mark", () => {
    const log = `rig: building\nCompiling\n${LAUNCH_MARK}dev.rig.App\nhello\ntapped\n`;
    expect(splitLog(run(log))).toEqual({
      build: `rig: building\nCompiling\n${LAUNCH_MARK}dev.rig.App\n`,
      app: "hello\ntapped\n",
      launched: true,
    });
    expect(splitLog(run("Compiling\n"))).toEqual({ build: "Compiling\n", app: "", launched: false });
    // The mark was cut off by the UI's cap: the parts cannot be told apart.
    expect(splitLog(run("[earlier lines dropped]\nlots\n")).app).toBeNull();
    expect(splitLog({ log: `${LAUNCH_MARK}x\n`, info: { kind: "build" } }).app).toBeNull();
    expect(splitLog(run(`${LAUNCH_MARK}x\nout\n`)).app).toBe("out\n");
  });

  it("chunks lines and keeps unchanged chunks equal", () => {
    const lines = Array.from({ length: 5 }, (_, i) => `l${i}`);
    const a = chunkLog(lines.join("\n") + "\n", 2);
    expect(a).toEqual([
      { start: 0, text: "l0\nl1" },
      { start: 2, text: "l2\nl3" },
      { start: 4, text: "l4" },
    ]);
    const b = chunkLog(lines.join("\n") + "\nl5\n", 2);
    expect(b[0].text).toBe(a[0].text);
    expect(b[2].text).toBe("l4\nl5");
    expect(chunkLog("")).toEqual([]);
    expect(chunkLog("a\n\nb", 10)).toEqual([{ start: 0, text: "a\n\nb" }]);
  });

  it("tints errors, warnings and rig's own lines", () => {
    expect(lineKind("/src/View.swift:12:5: error: cannot find 'titel' in scope")).toBe("error");
    expect(lineKind("** BUILD FAILED **")).toBe("error");
    expect(lineKind("e: file:///app/Main.kt:3:1 Unresolved reference")).toBe("error");
    expect(lineKind("/src/View.swift:4:1: warning: unused variable")).toBe("warning");
    expect(lineKind("** BUILD SUCCEEDED **")).toBe("success");
    expect(lineKind("rig: syncing")).toBe("rig");
    expect(lineKind("CompileSwift normal arm64 ErrorView.swift")).toBe("");
  });

  it("finds every match by line and column, case-insensitively", () => {
    const text = "Error one\nfine\nerror and ERROR\n";
    expect(findMatches(text, "error")).toEqual([
      { line: 0, col: 0 },
      { line: 2, col: 0 },
      { line: 2, col: 10 },
    ]);
    expect(findMatches(text, "")).toEqual([]);
    expect(findMatches(text, "error", 2)).toHaveLength(2);
  });

  it("cuts a line into highlighted parts", () => {
    expect(highlightParts("an Error here", "error")).toEqual([
      { text: "an ", hit: false, col: 0 },
      { text: "Error", hit: true, col: 3 },
      { text: " here", hit: false, col: 8 },
    ]);
    expect(highlightParts("abc", "")).toEqual([{ text: "abc", hit: false, col: 0 }]);
  });
});
