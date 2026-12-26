// Jobs (builds) as the UI sees them: the list from `job.list`, kept up to
// date by the `job.*` notifications every local client receives, with logs
// and diagnostics for the jobs that were watched or opened.

import { useCallback, useEffect, useState } from "react";
import type { Diagnostic } from "../proto/Diagnostic";
import type { JobDetail } from "../proto/JobDetail";
import type { JobInfo } from "../proto/JobInfo";
import type { Notifications } from "../proto/methods";
import type { RigClient } from "./rpc";

/** Log kept per job in the UI; older lines are dropped. */
export const UI_LOG_CAP = 512 * 1024;

export type JobState = {
  info: JobInfo;
  log: string;
  diagnostics: Diagnostic[];
  /** Whether `log` and `diagnostics` hold everything (watched from the start or fetched). */
  complete: boolean;
};

export type Jobs = Record<string, JobState>;

export type JobEvent =
  | { kind: "list"; jobs: JobInfo[] }
  | { kind: "detail"; detail: JobDetail }
  | { kind: "started"; info: JobInfo }
  | { kind: "queued"; params: Notifications["job.queued"] }
  | { kind: "log"; params: Notifications["job.log"] }
  | { kind: "diagnostic"; params: Notifications["job.diagnostic"] }
  | { kind: "done"; params: Notifications["job.done"] };

function capped(log: string): string {
  if (log.length <= UI_LOG_CAP) return log;
  const cut = log.indexOf("\n", log.length - UI_LOG_CAP / 2);
  return "[earlier lines dropped]\n" + log.slice(cut < 0 ? log.length - UI_LOG_CAP / 2 : cut + 1);
}

export function applyJobEvent(jobs: Jobs, event: JobEvent): Jobs {
  switch (event.kind) {
    case "list": {
      const next: Jobs = {};
      for (const info of event.jobs) {
        const known = jobs[info.id];
        next[info.id] = known
          ? { ...known, info }
          : { info, log: "", diagnostics: [], complete: false };
      }
      // Keep jobs heard about since the list was asked for.
      for (const [id, job] of Object.entries(jobs)) next[id] ??= job;
      return next;
    }
    case "detail": {
      const { info, log, diagnostics } = event.detail;
      return { ...jobs, [info.id]: { info, log: capped(log), diagnostics, complete: true } };
    }
    case "started":
      return {
        ...jobs,
        [event.info.id]: { info: event.info, log: "", diagnostics: [], complete: true },
      };
    case "queued": {
      const job = jobs[event.params.job_id];
      if (!job) return jobs;
      const queued = event.params.ahead || undefined;
      return { ...jobs, [job.info.id]: { ...job, info: { ...job.info, queued } } };
    }
    case "log": {
      const job = jobs[event.params.job_id];
      if (!job) return jobs;
      return { ...jobs, [job.info.id]: { ...job, log: capped(job.log + event.params.text) } };
    }
    case "diagnostic": {
      const job = jobs[event.params.job_id];
      if (!job) return jobs;
      const d = event.params.diagnostic;
      const info = {
        ...job.info,
        errors: job.info.errors + (d.severity === "error" ? 1 : 0),
        warnings: job.info.warnings + (d.severity === "warning" ? 1 : 0),
      };
      return { ...jobs, [info.id]: { ...job, info, diagnostics: [...job.diagnostics, d] } };
    }
    case "done": {
      const job = jobs[event.params.job_id];
      if (!job) return jobs;
      const p = event.params;
      const info: JobInfo = {
        ...job.info,
        status: p.status,
        queued: undefined,
        duration_ms: p.duration_ms,
        errors: p.errors,
        warnings: p.warnings,
      };
      const log = p.error ? capped(`${job.log}rig: ${p.error}\n`) : job.log;
      return { ...jobs, [info.id]: { ...job, info, log } };
    }
  }
}

/** Newest first. */
export function sortedJobs(jobs: Jobs): JobState[] {
  return Object.values(jobs).sort((a, b) => b.info.started_ms - a.info.started_ms);
}

/** `path:line:col` for a diagnostic, or `null` without a file. */
export function diagnosticLocation(d: Omit<Diagnostic, "severity"> & { severity?: string }): string | null {
  const file = d.path ?? d.file;
  if (!file) return null;
  return [file, d.line, d.column].filter((x) => x !== undefined && x !== null).join(":");
}

export function useJobs(client: RigClient) {
  const [jobs, setJobs] = useState<Jobs>({});
  const apply = useCallback((event: JobEvent) => setJobs((j) => applyJobEvent(j, event)), []);

  useEffect(() => {
    const off = [
      client.on("job.started", (info) => apply({ kind: "started", info })),
      client.on("job.queued", (params) => apply({ kind: "queued", params })),
      client.on("job.log", (params) => apply({ kind: "log", params })),
      client.on("job.diagnostic", (params) => apply({ kind: "diagnostic", params })),
      client.on("job.done", (params) => apply({ kind: "done", params })),
    ];
    client.call("job.list", null).then(
      (list) => apply({ kind: "list", jobs: list }),
      () => {},
    );
    return () => off.forEach((f) => f());
  }, [client, apply]);

  /** Fetches the log and diagnostics of a job the UI did not watch. */
  const load = useCallback(
    async (id: string) => {
      const detail = await client.call("job.get", { job_id: id });
      apply({ kind: "detail", detail });
    },
    [client, apply],
  );

  return { jobs, load };
}
