// What the toolbar builds and runs, remembered per project in localStorage,
// and the small pure helpers the toolbar and the palette share.

import type { JobState, Jobs } from "../../lib/jobs";
import type { AgentInfo } from "../../proto/AgentInfo";

export type Selection = {
  /** Folder inside the project with the Xcode project or gradlew; "" for the root. */
  folder: string;
  /** Xcode scheme, or the Gradle module for Android; "" for automatic. */
  scheme: string;
  /** Run target, or "" to let rigd pick. */
  target: string;
  /** The machine to use, or "" to let rigd pick the only one that can. */
  node: string;
  configuration: "Debug" | "Release";
};

export const DEFAULT_SELECTION: Selection = {
  folder: "",
  scheme: "",
  target: "",
  node: "",
  configuration: "Debug",
};

/** A build folder must remain a relative path inside its project. */
export function isProjectRelativeFolder(folder: string): boolean {
  const path = folder.trim();
  if (!path) return true;
  if (/^[\\/]/.test(path) || /^[a-zA-Z]:/.test(path) || path.includes("\0")) return false;
  return path.split(/[\\/]/).every(part => part !== "." && part !== "..");
}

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
      node: text(saved.node),
      configuration: saved.configuration === "Release" ? "Release" : "Debug",
    };
  } catch {
    return DEFAULT_SELECTION;
  }
}

export function saveSelection(project: string, sel: Selection, store: Store | null = storage()) {
  try {
    if (!store) return false;
    store.setItem(SELECTION_KEY + project, JSON.stringify(sel));
    return true;
  } catch {
    return false;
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

/**
 * The project's jobs, newest first: those of its main checkout and of its
 * agents' worktrees (rigd names the worktree as such a job's project).
 */
export function projectJobs(
  jobs: Jobs,
  project: string | null,
  agents: AgentInfo[] = [],
): JobState[] {
  if (project === null) return [];
  const roots = [project, ...projectAgents(agents, project).map((a) => a.worktree)];
  return Object.values(jobs)
    .filter((j) => roots.some((r) => samePath(j.info.project, r)))
    .sort((a, b) => b.info.started_ms - a.info.started_ms);
}

/** The job Stop applies to: the project's newest running job. */
export function runningJob(
  jobs: Jobs,
  project: string | null,
  agents: AgentInfo[] = [],
): JobState | null {
  return projectJobs(jobs, project, agents).find((j) => j.info.status === "running") ?? null;
}

// --- Source: the main checkout or an agent's worktree (fix loop) ---

/** The project's agents, running or not (an exited agent's worktree stays). */
export function projectAgents(agents: AgentInfo[], project: string | null): AgentInfo[] {
  return project === null ? [] : agents.filter((a) => samePath(a.repo, project));
}

/** A source the user picked, and the agent tab that was last shown then. */
export type SourcePick = { project: string; agent: string; context: string | null };

/**
 * The agent whose worktree Run and Build use, or "" for the main checkout.
 * By default the agent whose tab was shown last; a pick holds until another
 * agent's tab is shown.
 */
export function chooseSource(
  agents: AgentInfo[],
  project: string | null,
  lastAgent: string | null,
  pick: SourcePick | null,
): string {
  const mine = projectAgents(agents, project);
  const known = (id: string | null) => id !== null && mine.some((a) => a.id === id);
  if (pick && pick.project === project && pick.context === lastAgent) {
    return pick.agent === "" || known(pick.agent) ? pick.agent : "";
  }
  return known(lastAgent) ? (lastAgent as string) : "";
}

/** The folder a source stands for: the project, or the agent's worktree. */
export function sourceRoot(agents: AgentInfo[], project: string, source: string): string {
  return (source && agents.find((a) => a.id === source)?.worktree) || project;
}
