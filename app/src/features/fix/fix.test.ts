import { describe, expect, it } from "vitest";
import type { AgentInfo } from "../../proto/AgentInfo";
import type { Diagnostic } from "../../proto/Diagnostic";
import {
  MAX_ISSUES,
  builtBy,
  fixMessage,
  fixTarget,
  issueLine,
  logTail,
  pasteAndSubmit,
} from "./fix";

const err = (file: string | undefined, line: number, message: string, column?: number): Diagnostic => ({
  severity: "error",
  message,
  file,
  path: file ? `C:\\src\\app\\${file.replace(/\//g, "\\")}` : undefined,
  line,
  column,
});
const warn = (file: string, line: number, message: string): Diagnostic => ({
  severity: "warning",
  message,
  file,
  line,
});

const job = (diagnostics: Diagnostic[], log = "") => ({
  info: { kind: "build", title: "HelloRig (Debug)" },
  log,
  diagnostics,
});

describe("issueLine", () => {
  it("prints the project-relative file, not this machine's path", () => {
    expect(issueLine(err("ios/App/View.swift", 12, "Cannot find 'titel' in scope", 5))).toBe(
      "ios/App/View.swift:12:5: error: Cannot find 'titel' in scope",
    );
  });
  it("leaves out what is missing and keeps the message on one line", () => {
    expect(issueLine(err("a.swift", 3, "first\n  second"))).toBe("a.swift:3: error: first second");
    expect(issueLine({ severity: "error", message: "Command SwiftCompile failed" })).toBe(
      "error: Command SwiftCompile failed",
    );
  });
});

describe("fixMessage", () => {
  it("is an instruction, then the issues, errors first", () => {
    const text = fixMessage(job([warn("b.swift", 1, "unused"), err("a.swift", 2, "bad", 4)]));
    const lines = text.split("\n");
    expect(lines[0]).toMatch(/^The build "HelloRig \(Debug\)" reported these 2 issues\. Fix them/);
    expect(lines[1]).toBe("");
    expect(lines.slice(2)).toEqual(["a.swift:2:4: error: bad", "b.swift:1: warning: unused"]);
  });

  it("caps the issues and says how many were left out", () => {
    const many = Array.from({ length: MAX_ISSUES + 7 }, (_, i) => err("a.swift", i + 1, `e${i}`));
    const lines = fixMessage(job(many)).split("\n");
    expect(lines.filter((l) => l.startsWith("a.swift:"))).toHaveLength(MAX_ISSUES);
    expect(lines.at(-1)).toBe("… and 7 more not listed.");
  });

  it("sends only the picked issues", () => {
    const one = err("a.swift", 2, "bad");
    const text = fixMessage(job([one, err("c.swift", 9, "other")]), [one]);
    expect(text).toContain("reported this issue. Fix it in");
    expect(text).not.toContain("c.swift");
  });

  it("sends the end of the log when nothing was parsed", () => {
    const log = Array.from({ length: 100 }, (_, i) => `line ${i}`).join("\n") + "\n\n";
    const lines = fixMessage(job([], log)).split("\n");
    expect(lines[0]).toMatch(/failed without a parsed error/);
    expect(lines.slice(2)).toHaveLength(60);
    expect(lines.at(-1)).toBe("line 99");
    expect(lines[2]).toBe("line 40");
  });
});

describe("logTail", () => {
  it("drops colours and cuts very long lines", () => {
    const [line] = logTail("\x1b[31mred\x1b[0m " + "x".repeat(1000));
    expect(line.startsWith("red x")).toBe(true);
    expect(line.length).toBeLessThan(410);
  });
});

describe("pasteAndSubmit", () => {
  it("wraps the text in one bracketed paste, then Enter", () => {
    expect(pasteAndSubmit("fix:\na.swift:1: error: x\r\nb")).toBe(
      "\x1b[200~fix:\ra.swift:1: error: x\rb\x1b[201~\r",
    );
  });
  it("cannot be ended early by the text itself", () => {
    expect(pasteAndSubmit("a\x1b[201~b")).toBe("\x1b[200~ab\x1b[201~\r");
  });
});

const agent = (id: string, extra: Partial<AgentInfo> = {}): AgentInfo => ({
  id,
  cmd: "claude",
  attention: "none",
  args: [],
  branch: `rig/claude-${id}`,
  worktree: `C:\\rig\\worktrees\\app-1\\rig\\claude-${id}`,
  repo: "C:\\src\\app",
  status: { state: "running" },
  started_ms: Number(id) * 1000,
  ...extra,
});

describe("fixTarget", () => {
  const project = "C:\\src\\app";

  it("is empty with no running agent of the project, and names the repository", () => {
    const agents = [
      agent("1", { status: { state: "exited", code: 0 } }),
      agent("2", { repo: "C:\\src\\other" }),
    ];
    expect(fixTarget(agents, project)).toEqual({ agents: [], repo: project });
  });

  it("puts the newest agent first", () => {
    const agents = [agent("1"), agent("3"), agent("2")];
    expect(fixTarget(agents, "c:/src/app/").agents.map((a) => a.id)).toEqual(["3", "2", "1"]);
  });

  it("puts the agent whose worktree was built first, and finds the repository through it", () => {
    const agents = [agent("1"), agent("2"), agent("3")];
    const built = "C:/rig/worktrees/app-1/rig/claude-1";
    expect(builtBy(agents, built)?.id).toBe("1");
    const target = fixTarget(agents, built);
    expect(target.repo).toBe(project);
    expect(target.agents.map((a) => a.id)).toEqual(["1", "3", "2"]);
  });
});
