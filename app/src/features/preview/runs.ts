// Which run the preview shows, and what to say before its first frame.

import type { JobState } from "../../lib/jobs";
import type { Platform } from "./geometry";

/** Runs that have a simulator, newest first (`jobs` is already newest first). */
export function previewRuns(jobs: JobState[]): JobState[] {
  return jobs.filter((j) => j.info.kind === "run" && j.info.simulator);
}

/** The newest running run, else the newest run. */
export function defaultRun(runs: JobState[]): JobState | undefined {
  return runs.find((j) => j.info.status === "running") ?? runs[0];
}

/**
 * A run the user picked, remembered with the newest run at that moment: a
 * newer run replaces the pick, as pressing Run again should show the new app.
 */
export type Pick = { id: string; newest: string };

export function chosenRun(runs: JobState[], pick: Pick | null): JobState | undefined {
  if (pick && runs[0]?.info.id === pick.newest) {
    const picked = runs.find((j) => j.info.id === pick.id);
    if (picked) return picked;
  }
  return defaultRun(runs);
}

export function platformOf(job: JobState): Platform {
  return job.info.simulator?.platform === "android" ? "android" : "ios";
}

/** What a run is doing before it shows a screen. */
export function runPhase(job: JobState): string {
  switch (job.info.status) {
    case "running":
      if (job.info.queued) return `Waiting for ${job.info.queued === 1 ? "a build" : `${job.info.queued} builds`} on ${job.info.node}…`;
      return /^rig: (launching|installing) /m.test(job.log) ? "Launching…" : "Building…";
    case "succeeded":
      return "Stopped";
    case "failed":
      return "Run failed";
    case "cancelled":
      return "Stopped";
  }
}

/**
 * Whether a running run is surely still building (its app is not on screen
 * yet). Only a log watched from the start can tell.
 */
export function isBuilding(job: JobState): boolean {
  return job.complete && job.info.status === "running" && runPhase(job) === "Building…";
}

/** One line in the run picker: `HelloRig (Debug) · iPhone 17 · running`. */
export function runLabel(job: JobState): string {
  const sim = job.info.simulator;
  return [job.info.title, sim?.name, job.info.status].filter(Boolean).join(" · ");
}
