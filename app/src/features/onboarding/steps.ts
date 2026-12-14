// First-run steps and their live state, from what rigd reports.

import type { NodeInfo } from "../../proto/NodeInfo";
import type { NodeListResult } from "../../proto/NodeListResult";
import type { Project } from "../../proto/Project";

export type StepState = "done" | "skipped" | "todo";

export type Steps = {
  rigd: StepState;
  mac: StepState;
  /** Why the Mac step is done, for its line: a paired node's name, or this Mac. */
  macNote: string | null;
  project: StepState;
};

export function onboardingSteps(
  node: NodeInfo | null,
  nodes: NodeListResult | null,
  projects: Project[],
  macSkipped: boolean,
): Steps {
  const paired = nodes?.paired ?? [];
  let mac: StepState = "todo";
  let macNote: string | null = null;
  if (node?.os === "macos") {
    mac = "done";
    macNote = "This machine is a Mac";
  } else if (paired.length > 0) {
    mac = "done";
    macNote = `Paired with ${paired.map((p) => p.name).join(", ")}`;
  } else if (macSkipped) {
    mac = "skipped";
  }
  return {
    rigd: node ? "done" : "todo",
    mac,
    macNote,
    project: projects.length > 0 ? "done" : "todo",
  };
}

/** Small localStorage helpers that never throw (private windows, blocked storage). */
export function readFlag(key: string): boolean {
  try {
    return localStorage.getItem(key) === "1";
  } catch {
    return false;
  }
}

export function writeFlag(key: string, on: boolean) {
  try {
    if (on) localStorage.setItem(key, "1");
    else localStorage.removeItem(key);
  } catch {
    // Not remembered; it shows again next time.
  }
}

export const WELCOME_DISMISSED = "rig.welcome.dismissed";
export const MAC_SKIPPED = "rig.welcome.macSkipped";
