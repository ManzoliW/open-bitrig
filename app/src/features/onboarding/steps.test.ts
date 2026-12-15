import { describe, expect, it } from "vitest";
import type { NodeInfo } from "../../proto/NodeInfo";
import type { NodeListResult } from "../../proto/NodeListResult";
import { parseCollapsed } from "../sidebar/folders";
import { linkText } from "../statusbar/nodes";
import { onboardingSteps } from "./steps";

const pc: NodeInfo = {
  name: "pc",
  version: "0.1.0",
  protocol_version: 1,
  os: "windows",
  arch: "x86_64",
  uptime_ms: 1000,
  targets: [],
};
const none: NodeListResult = { paired: [], discovered: [] };
const withMac: NodeListResult = {
  paired: [
    { name: "mac", host: "mac.local", port: 7421, fingerprint: "ab", link: { state: "connecting" } },
  ],
  discovered: [],
};

describe("onboarding steps", () => {
  it("starts with everything to do but rigd", () => {
    expect(onboardingSteps(pc, none, [], false)).toEqual({
      rigd: "done",
      mac: "todo",
      macNote: null,
      project: "todo",
    });
    expect(onboardingSteps(null, null, [], false).rigd).toBe("todo");
  });

  it("counts a paired node, a Mac itself, or a skip", () => {
    const paired = onboardingSteps(pc, withMac, [], false);
    expect(paired.mac).toBe("done");
    expect(paired.macNote).toBe("Paired with mac");
    expect(onboardingSteps({ ...pc, os: "macos" }, none, [], false).mac).toBe("done");
    expect(onboardingSteps(pc, none, [], true).mac).toBe("skipped");
    // Pairing later beats the skip.
    expect(onboardingSteps(pc, withMac, [], true).mac).toBe("done");
  });

  it("sees a project", () => {
    const project = { path: "C:\\src\\demo", name: "demo" } as never;
    expect(onboardingSteps(pc, none, [project], false).project).toBe("done");
  });
});

describe("sidebar and status bar helpers", () => {
  it("reads folded projects defensively", () => {
    expect(parseCollapsed(null)).toEqual([]);
    expect(parseCollapsed("not json")).toEqual([]);
    expect(parseCollapsed('{"a":1}')).toEqual([]);
    expect(parseCollapsed('["C:\\\\a", 3, "/b"]')).toEqual(["C:\\a", "/b"]);
  });

  it("describes a node's link", () => {
    expect(linkText({ state: "connected", info: pc })).toBe("connected");
    expect(linkText({ state: "connecting" })).toBe("connecting…");
    expect(linkText({ state: "offline", error: "refused" })).toBe("offline: refused");
  });
});
