import { describe, expect, it } from "vitest";
import type { Jobs } from "../../lib/jobs";
import type { AgentInfo } from "../../proto/AgentInfo";
import type { AuditFinding } from "../../proto/AuditFinding";
import { auditPlace, toFix } from "./audit";

const jobs = { "3": { info: { project: "/src/app" } } } as unknown as Jobs;
const agents = [{ id: "7", repo: "/src/app", worktree: "/rig/worktrees/7" }] as unknown as AgentInfo[];
const place = (active: string | null) => auditPlace(active, jobs, agents, () => "ios");

describe("audit", () => {
  it("checks what the shown tab is about", () => {
    expect(place("build:3")?.path).toBe("/src/app");
    expect(place("7")).toEqual({ root: "/rig/worktrees/7", folder: "ios", path: "/rig/worktrees/7/ios" });
    expect(place(`chat:${encodeURIComponent("/src/app")}:${encodeURIComponent("/src/app-b")}:x`)?.path).toBe("/src/app-b/ios");
    for (const none of [null, "build:9", "8", "chat:%", "chat:"]) expect(place(none)).toBeNull();
  });

  it("sends errors and warnings with their fix, from the repository's root", () => {
    const f = (severity: AuditFinding["severity"], file?: string): AuditFinding => ({
      id: "ios.icon", severity, message: "no icon", fix: "Add one.", file,
    });
    expect(toFix([f("error", "A.swift"), f("info"), f("warning")], "app/ios")).toMatchObject([
      { severity: "error", message: "no icon. Add one.", file: "app/ios/A.swift" },
      { severity: "warning", file: undefined },
    ]);
    expect(toFix([f("error", "A.swift")], "")[0].file).toBe("A.swift");
  });
});
