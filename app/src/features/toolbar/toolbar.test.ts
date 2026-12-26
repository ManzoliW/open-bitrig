import { describe, expect, it } from "vitest";
import type { Jobs, JobState } from "../../lib/jobs";
import type { JobInfo } from "../../proto/JobInfo";
import type { AgentInfo } from "../../proto/AgentInfo";
import {
  DEFAULT_SELECTION,
  chooseSource,
  isProjectRelativeFolder,
  loadSelection,
  pickProject,
  projectAgents,
  projectJobs,
  runningJob,
  samePath,
  saveSelection,
  sourceRoot,
  type SourcePick,
  type Store,
} from "./selection";
import { foldKeyLabel, keyLabel, shortcutFor, shortcutLabel, type KeyLike } from "./shortcuts";
import { DUO_TARGET, machinesFor, runTarget, targetAvailable, targetName } from "../../lib/targets";
import type { NodeInfo } from "../../proto/NodeInfo";
import type { NodeListResult } from "../../proto/NodeListResult";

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

describe("machines", () => {
  const info = (name: string, targets: string[]): NodeInfo => ({
    name, targets, version: "0.1.0", protocol_version: 1, os: "linux", arch: "x86_64", uptime_ms: 0,
  });
  const paired = (name: string, link: NodeListResult["paired"][number]["link"]) => ({
    name, host: name, port: 7421, fingerprint: "", link,
  });
  const nodes: NodeListResult = {
    paired: [
      paired("mac", { state: "connected", info: info("mac.local", ["ios-sim", "android-emu"]) }),
      paired("old", { state: "offline", error: "gone" }),
    ],
    discovered: [],
  };

  it("offers the connected ones that can run the target", () => {
    const names = (target: string) => machinesFor(target, info("pc", ["android-emu"]), nodes).map((m) => m.name);
    expect(names("android-emu")).toEqual(["pc", "mac"]);
    expect(names("ios-sim")).toEqual(["mac"]);
    expect(names(DUO_TARGET)).toEqual(["mac"]);
    expect(names("")).toEqual(["pc", "mac"]);
    expect(names("android-device")).toEqual([]);
    expect(machinesFor("", info("pc", []), null)).toEqual([]);
    expect(machinesFor("android-emu", info("pc", ["android-emu"]), null)[0].label).toBe("pc (this machine)");
  });
});

describe("selection storage", () => {
  it("accepts only a project-relative build folder", () => {
    for (const path of ["", "app/ios", "app\\ios", "my.app/src"]) expect(isProjectRelativeFolder(path)).toBe(true);
    for (const path of ["/tmp/app", "\\\\server\\share", "C:\\repo", "C:repo", ".", "./app", "../app", "app/../outside", "app\\..\\outside", "app/./ios", "app\0ios"]) expect(isProjectRelativeFolder(path), path).toBe(false);
  });
  it("round-trips per project", () => {
    const store = memory();
    const sel = { folder: "ios", scheme: "App", target: "ios-sim", node: "mac", configuration: "Release" } as const;
    expect(saveSelection("/a", sel, store)).toBe(true);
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
    expect(saveSelection("/a", DEFAULT_SELECTION, broken)).toBe(false);
    expect(saveSelection("/a", DEFAULT_SELECTION, null)).toBe(false);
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

  // --- Source (fix loop) ---
  const agent = (id: string, repo: string): AgentInfo => ({
    id,
    cmd: "cmd",
    attention: "none",
    args: [],
    branch: `rig/cmd-${id}`,
    worktree: `C:\\rig\\wt\\cmd-${id}`,
    repo,
    status: { state: "running" },
  });
  const agents = [agent("1", "C:\\p"), agent("2", "C:\\p"), agent("9", "C:\\q")];

  it("counts jobs of the project's agent worktrees as the project's", () => {
    const withTree: Jobs = { ...jobs, 5: job("5", "C:/rig/wt/cmd-2", 9, "running"), 6: job("6", "C:\\rig\\wt\\cmd-9", 10, "running") };
    expect(projectJobs(withTree, "C:\\p", agents).map((j) => j.info.id)).toEqual(["5", "2", "3", "1"]);
    expect(runningJob(withTree, "C:\\p", agents)?.info.id).toBe("5");
    expect(projectJobs(withTree, "C:\\p").map((j) => j.info.id)).toEqual(["2", "3", "1"]);
  });

  it("builds the worktree of the agent shown last, unless another source was picked", () => {
    expect(projectAgents(agents, "c:/p").map((a) => a.id)).toEqual(["1", "2"]);
    expect(chooseSource(agents, "C:\\p", null, null)).toBe("");
    expect(chooseSource(agents, "C:\\p", "2", null)).toBe("2");
    // Another project's agent does not count.
    expect(chooseSource(agents, "C:\\p", "9", null)).toBe("");
    // A pick holds while the same agent tab was the last one shown...
    const pick: SourcePick = { project: "C:\\p", agent: "", context: "2" };
    expect(chooseSource(agents, "C:\\p", "2", pick)).toBe("");
    expect(chooseSource(agents, "C:\\p", "2", { ...pick, agent: "1" })).toBe("1");
    // ...and gives way when another agent's tab is shown.
    expect(chooseSource(agents, "C:\\p", "1", pick)).toBe("1");
    // A picked agent that is gone falls back to the main checkout.
    expect(chooseSource(agents, "C:\\p", "2", { ...pick, agent: "7" })).toBe("");
    expect(sourceRoot(agents, "C:\\p", "2")).toBe("C:\\rig\\wt\\cmd-2");
    expect(sourceRoot(agents, "C:\\p", "")).toBe("C:\\p");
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
    expect(shortcutFor(key("b", { ctrlKey: true }), false, false)).toBe("sidebar");
    expect(shortcutFor(key("B", { ctrlKey: true, shiftKey: true }), false, false)).toBe("build");
    expect(shortcutFor(key("n", { ctrlKey: true }), false, false)).toBe("newChat");
    expect(shortcutFor(key("b", { metaKey: true }), true, false)).toBe("sidebar");
    expect(shortcutFor(key("n", { metaKey: true }), true, false)).toBe("newChat");
    expect(shortcutFor(key(".", { ctrlKey: true }), false, false)).toBe("stop");
    expect(shortcutFor(key("p", { ctrlKey: true }), false, false)).toBe("search");
    expect(shortcutFor(key("p", { ctrlKey: true }), false, true)).toBeNull();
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
    expect(shortcutFor(key("b", { ctrlKey: true }), true, true)).toBeNull();
    expect(shortcutFor(key("b", { metaKey: true }), true, true)).toBe("sidebar");
    expect(shortcutFor(key("k", { ctrlKey: true }), false, true)).toBe("palette");
  });

  it("labels keys per platform", () => {
    expect(keyLabel("k", false)).toBe("Ctrl+K");
    expect(keyLabel("k", true)).toBe("⌘K");
    expect(shortcutLabel("build", false)).toBe("Ctrl+Shift+B");
    expect(shortcutLabel("build", true)).toBe("⇧⌘B");
    expect(foldKeyLabel(false)).toBe("Ctrl+Shift+F");
    expect(foldKeyLabel(true)).toBe("⇧⌘F");
  });

  it("folds the iPhone Duo with Ctrl+Shift+F, not the log search's Ctrl+F", () => {
    expect(shortcutFor(key("F", { ctrlKey: true, shiftKey: true }), false, false)).toBe("fold");
    expect(shortcutFor(key("f", { metaKey: true, shiftKey: true }), true, false)).toBe("fold");
    expect(shortcutFor(key("f", { ctrlKey: true }), false, false)).toBeNull();
    expect(shortcutFor(key("f", { ctrlKey: true, shiftKey: true, altKey: true }), false, false)).toBeNull();
    expect(shortcutFor(key("f", { ctrlKey: true, shiftKey: true }), false, true)).toBeNull();
  });
});

describe("iPhone Duo target", () => {
  it("is an iOS run with a device, offered with an iOS simulator target", () => {
    expect(runTarget(DUO_TARGET)).toEqual({ target: "ios-sim", device: "iphone-duo" });
    expect(runTarget("android-emu")).toEqual({ target: "android-emu", device: "" });
    expect(targetAvailable(DUO_TARGET, ["ios-sim"])).toBe(true);
    expect(targetAvailable(DUO_TARGET, ["android-emu"])).toBe(false);
    expect(targetName(DUO_TARGET)).toBe("iPhone Duo (emulated)");
  });
});
