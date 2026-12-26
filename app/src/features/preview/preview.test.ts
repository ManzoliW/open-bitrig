import { describe, expect, it } from "vitest";
import type { JobInfo } from "../../proto/JobInfo";
import type { JobState } from "../../lib/jobs";
import { deviceGeometry, formatFps, framesPerSecond, zoomScale } from "./geometry";
import { chosenRun, defaultRun, isBuilding, previewRuns, runPhase } from "./runs";

describe("device geometry", () => {
  it("adds a bezel from the short side, so portrait and landscape match", () => {
    const portrait = deviceGeometry(1000, 2000, "ios", true);
    const landscape = deviceGeometry(2000, 1000, "ios", true);
    expect(portrait.bezel).toBeCloseTo(45);
    expect(portrait.width).toBeCloseTo(1090);
    expect(portrait.height).toBeCloseTo(2090);
    expect(landscape.width).toBeCloseTo(portrait.height);
    expect(landscape.bezel).toBe(portrait.bezel);
  });

  it("gives Android a thinner bezel and squarer corners", () => {
    const ios = deviceGeometry(1080, 2400, "ios", true);
    const android = deviceGeometry(1080, 2400, "android", true);
    expect(android.bezel).toBeLessThan(ios.bezel);
    expect(android.screenRadius).toBeLessThan(ios.screenRadius);
  });

  it("is just the screen without a frame", () => {
    const bare = deviceGeometry(1206, 2622, "ios", false);
    expect(bare).toMatchObject({ bezel: 0, width: 1206, height: 2622 });
  });
});

describe("zoom", () => {
  const device = { width: 1000, height: 2000 };

  it("fits the limiting side", () => {
    expect(zoomScale("fit", device, { width: 300, height: 1000 }, 1)).toBeCloseTo(0.3);
    expect(zoomScale("fit", device, { width: 800, height: 600 }, 1)).toBeCloseTo(0.3);
  });

  it("shows one image pixel per screen pixel at actual size", () => {
    expect(zoomScale("actual", device, { width: 10, height: 10 }, 2)).toBe(0.5);
    expect(zoomScale("actual", device, { width: 10, height: 10 }, 1)).toBe(1);
  });

  it("never blows a small frame up past twice its actual size", () => {
    expect(zoomScale("fit", { width: 10, height: 20 }, { width: 800, height: 800 }, 1)).toBe(2);
  });

  it("copes with an unmeasured pane and a zero-sized image", () => {
    expect(zoomScale("fit", device, { width: 0, height: 0 }, 1)).toBe(0);
    expect(zoomScale("fit", { width: 0, height: 0 }, { width: 100, height: 100 }, 1)).toBe(1);
  });
});

describe("frame rate", () => {
  it("counts the frames of the last seconds", () => {
    const arrivals = Array.from({ length: 15 }, (_, i) => 10_000 + i * 200);
    expect(framesPerSecond(arrivals, 13_000)).toBeCloseTo(5, 0);
  });

  it("decays to zero once frames stop", () => {
    expect(framesPerSecond([1000, 1200], 9000)).toBe(0);
  });

  it("formats small rates with a decimal", () => {
    expect(formatFps(0)).toBe("0 fps");
    expect(formatFps(0.5)).toBe("0.5 fps");
    expect(formatFps(4.96)).toBe("5 fps");
    expect(formatFps(24.4)).toBe("24 fps");
  });
});

function job(id: string, started: number, extra: Partial<JobInfo> = {}, log = ""): JobState {
  return {
    info: {
      id,
      kind: "run",
      project: "/p",
      node: "mac",
      title: `Run ${id}`,
      status: "succeeded",
      started_ms: started,
      errors: 0,
      warnings: 0,
      simulator: { udid: `u${id}`, name: "iPhone 17", runtime: "iOS 26.2", state: "Booted", platform: "ios" },
      ...extra,
    },
    log,
    diagnostics: [],
    complete: true,
  };
}

describe("run selection", () => {
  // Newest first, as sortedJobs returns them.
  const runs = [job("3", 3), job("2", 2, { status: "running" }), job("1", 1)];

  it("keeps runs with a simulator only", () => {
    const build = job("4", 4, { kind: "build", simulator: undefined });
    const noSim = job("5", 5, { simulator: undefined });
    expect(previewRuns([noSim, build, ...runs]).map((j) => j.info.id)).toEqual(["3", "2", "1"]);
  });

  it("prefers the newest running run, else the newest", () => {
    expect(defaultRun(runs)?.info.id).toBe("2");
    expect(defaultRun([job("3", 3), job("1", 1)])?.info.id).toBe("3");
    expect(defaultRun([])).toBeUndefined();
  });

  it("keeps a pick until a newer run starts", () => {
    const pick = { id: "1", newest: "3" };
    expect(chosenRun(runs, pick)?.info.id).toBe("1");
    const newer = [job("6", 6, { status: "running" }), ...runs];
    expect(chosenRun(newer, pick)?.info.id).toBe("6");
  });

  it("falls back when the picked run is gone", () => {
    expect(chosenRun(runs, { id: "9", newest: "3" })?.info.id).toBe("2");
    expect(chosenRun(runs, null)?.info.id).toBe("2");
  });
});

describe("run phase", () => {
  it("builds until rigd logs the install or launch", () => {
    const building = job("1", 1, { status: "running" }, "rig: syncing /p to mac\nCompileSwift\n");
    expect(runPhase(building)).toBe("Building…");
    expect(isBuilding(building)).toBe(true);
    const launching = job("1", 1, { status: "running" }, "Build succeeded\nrig: launching com.x\n");
    expect(runPhase(launching)).toBe("Launching…");
    expect(isBuilding(launching)).toBe(false);
  });

  it("says what a queued run waits for", () => {
    const queued = (n: number) => job("1", 1, { status: "running", queued: n }, "rig: waiting\n");
    expect(runPhase(queued(1))).toBe("Waiting for a build on mac…");
    expect(runPhase(queued(3))).toBe("Waiting for 3 builds on mac…");
    expect(isBuilding(queued(1))).toBe(false);
  });

  it("does not claim a build from a log it never saw", () => {
    const unseen = { ...job("1", 1, { status: "running" }), complete: false };
    expect(isBuilding(unseen)).toBe(false);
  });

  it("names how a finished run ended", () => {
    expect(runPhase(job("1", 1, { status: "failed" }))).toBe("Run failed");
    expect(runPhase(job("1", 1, { status: "cancelled" }))).toBe("Stopped");
  });
});
