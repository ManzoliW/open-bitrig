// What the toolbar builds and runs, remembered per project in localStorage,
// and the small pure helpers the toolbar and the palette share.

import type { JobState, Jobs } from "../../lib/jobs";

export type Selection = {
  /** Folder inside the project with the Xcode project or gradlew; "" for the root. */
  folder: string;
  /** Xcode scheme, or the Gradle module for Android; "" for automatic. */
  scheme: string;
  /** Run target, or "" to let rigd pick. */
  target: string;
  configuration: "Debug" | "Release";
};

export const DEFAULT_SELECTION: Selection = {
  folder: "",
  scheme: "",
  target: "",
  configuration: "Debug",
};

const PROJECT_KEY = "rig.toolbar.project";
const SELECTION_KEY = "rig.toolbar.selection:";

/** Storage that may be missing or throw (private mode, quota). */
export type Store = Pick<Storage, "getItem" | "setItem">;

function storage(): Store | null {
  try {
    return globalThis.localStorage ?? null;
  } catch {
    return null;
  }
}

export function loadSelection(project: string, store: Store | null = storage()): Selection {
  try {
    const raw = store?.getItem(SELECTION_KEY + project);
    if (!raw) return DEFAULT_SELECTION;
    const saved = JSON.parse(raw) as Partial<Selection>;
    const text = (v: unknown) => (typeof v === "string" ? v : "");
    return {
      folder: text(saved.folder),
      scheme: text(saved.scheme),
      target: text(saved.target),
      configuration: saved.configuration === "Release" ? "Release" : "Debug",
    };
  } catch {
    return DEFAULT_SELECTION;
  }
}

export function saveSelection(project: string, sel: Selection, store: Store | null = storage()) {
  try {
    store?.setItem(SELECTION_KEY + project, JSON.stringify(sel));
  } catch {
    // Not remembered; harmless.
  }
}

export function loadProject(store: Store | null = storage()): string | null {
  try {
    return store?.getItem(PROJECT_KEY) ?? null;
  } catch {
    return null;
  }
}

export function saveProject(project: string, store: Store | null = storage()) {
  try {
    store?.setItem(PROJECT_KEY, project);
  } catch {
    // Not remembered; harmless.
  }
}

/** The project to show: the wanted one if listed, else the first. */
export function pickProject(paths: string[], wanted: string | null): string | null {
  if (wanted && paths.includes(wanted)) return wanted;
  return paths[0] ?? null;
}

/** Android picks a Gradle module, not a scheme, and has no Mac-only build. */
export function isAndroid(target: string): boolean {
  return target.startsWith("android-");
}

/** Paths compared the way Windows and macOS do: separators and case folded. */
export function samePath(a: string, b: string): boolean {
  const norm = (p: string) => p.replace(/[\\/]+/g, "/").replace(/\/$/, "").toLowerCase();
  return norm(a) === norm(b);
}

/** The project's jobs, newest first. */
export function projectJobs(jobs: Jobs, project: string | null): JobState[] {
  return Object.values(jobs)
    .filter((j) => project !== null && samePath(j.info.project, project))
    .sort((a, b) => b.info.started_ms - a.info.started_ms);
}

/** The job Stop applies to: the project's newest running job. */
export function runningJob(jobs: Jobs, project: string | null): JobState | null {
  return projectJobs(jobs, project).find((j) => j.info.status === "running") ?? null;
}
