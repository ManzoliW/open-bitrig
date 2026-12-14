import { describe, expect, it } from "vitest";
import type { Jobs, JobState } from "../../lib/jobs";
import type { JobInfo } from "../../proto/JobInfo";
import {
  DEFAULT_SELECTION,
  loadSelection,
  pickProject,
  projectJobs,
  runningJob,
  samePath,
  saveSelection,
  type Store,
} from "./selection";
import { keyLabel, shortcutFor, type KeyLike } from "./shortcuts";

function memory(): Store & { data: Map<string, string> } {
  const data = new Map<string, string>();
  return {
    data,
    getItem: (k) => data.get(k) ?? null,
    setItem: (k, v) => void data.set(k, v),
  };
}

const broken: Store = {
  getItem: () => {
    throw new Error("denied");
  },
  setItem: () => {
    throw new Error("denied");
  },
};

describe("selection storage", () => {
  it("round-trips per project", () => {
    const store = memory();
    const sel = { folder: "ios", scheme: "App", target: "ios-sim", configuration: "Release" } as const;
    saveSelection("/a", sel, store);
    expect(loadSelection("/a", store)).toEqual(sel);
    expect(loadSelection("/b", store)).toEqual(DEFAULT_SELECTION);
  });

  it("survives junk and failing storage", () => {
    const store = memory();
    store.data.set("rig.toolbar.selection:/a", "{not json");
    expect(loadSelection("/a", store)).toEqual(DEFAULT_SELECTION);
    store.data.set("rig.toolbar.selection:/a", JSON.stringify({ scheme: 3, configuration: "X" }));
    expect(loadSelection("/a", store)).toEqual(DEFAULT_SELECTION);
    expect(loadSelection("/a", broken)).toEqual(DEFAULT_SELECTION);
    expect(() => saveSelection("/a", DEFAULT_SELECTION, broken)).not.toThrow();
    expect(loadSelection("/a", null)).toEqual(DEFAULT_SELECTION);
  });
});

describe("projects and jobs", () => {
  it("picks the remembered project when it is listed", () => {
    expect(pickProject(["/a", "/b"], "/b")).toBe("/b");
    expect(pickProject(["/a", "/b"], "/gone")).toBe("/a");
    expect(pickProject([], "/a")).toBeNull();
  });

  it("compares paths across separators and case", () => {
    expect(samePath("C:\\Code\\Demo", "c:/code/demo/")).toBe(true);
    expect(samePath("/a/b", "/a/c")).toBe(false);
  });

  const job = (id: string, project: string, started_ms: number, status: JobInfo["status"]): JobState => ({
    info: { id, kind: "run", project, node: "mac", title: id, status, started_ms, errors: 0, warnings: 0 },
    log: "",
    diagnostics: [],
    complete: true,
  });
  const jobs: Jobs = {
    1: job("1", "C:\\p", 1, "running"),
    2: job("2", "C:\\p", 3, "failed"),
    3: job("3", "C:\\p", 2, "running"),
    4: job("4", "C:\\q", 4, "running"),
  };

  it("lists a project's jobs newest first", () => {
    expect(projectJobs(jobs, "C:/p").map((j) => j.info.id)).toEqual(["2", "3", "1"]);
    expect(projectJobs(jobs, null)).toEqual([]);
  });

  it("stops the newest running job of the project", () => {
    expect(runningJob(jobs, "C:\\p")?.info.id).toBe("3");
    expect(runningJob(jobs, "C:\\none")).toBeNull();
  });
});

describe("shortcuts", () => {
  const key = (k: string, mods: Partial<KeyLike> = {}): KeyLike => ({
    key: k,
    ctrlKey: false,
    metaKey: false,
    altKey: false,
    shiftKey: false,
    ...mods,
  });

  it("uses Ctrl off macOS and Cmd on it", () => {
    expect(shortcutFor(key("r", { ctrlKey: true }), false, false)).toBe("run");
    expect(shortcutFor(key("R", { ctrlKey: true }), false, false)).toBe("run");
    expect(shortcutFor(key("b", { ctrlKey: true }), false, false)).toBe("build");
    expect(shortcutFor(key(".", { ctrlKey: true }), false, false)).toBe("stop");
    expect(shortcutFor(key("k", { ctrlKey: true }), false, false)).toBe("palette");
    expect(shortcutFor(key("r", { metaKey: true }), true, false)).toBe("run");
    expect(shortcutFor(key("r", { ctrlKey: true }), true, false)).toBeNull();
    expect(shortcutFor(key("r", { metaKey: true }), false, false)).toBeNull();
  });

  it("ignores other keys and extra modifiers", () => {
    expect(shortcutFor(key("r"), false, false)).toBeNull();
    expect(shortcutFor(key("x", { ctrlKey: true }), false, false)).toBeNull();
    expect(shortcutFor(key("r", { ctrlKey: true, shiftKey: true }), false, false)).toBeNull();
  });

  it("leaves terminals their keys except the palette's", () => {
    expect(shortcutFor(key("r", { ctrlKey: true }), false, true)).toBeNull();
    expect(shortcutFor(key("b", { ctrlKey: true }), false, true)).toBeNull();
    expect(shortcutFor(key("k", { ctrlKey: true }), false, true)).toBe("palette");
  });

  it("labels keys per platform", () => {
    expect(keyLabel("k", false)).toBe("Ctrl+K");
    expect(keyLabel("k", true)).toBe("⌘K");
  });
});
