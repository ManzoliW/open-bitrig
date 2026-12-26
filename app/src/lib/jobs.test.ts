import { describe, expect, it } from "vitest";
import type { JobInfo } from "../proto/JobInfo";
import type { Diagnostic } from "../proto/Diagnostic";
import { applyJobEvent, diagnosticLocation, sortedJobs, UI_LOG_CAP, type Jobs } from "./jobs";

const info = (id: string, started_ms = 1): JobInfo => ({
  id,
  kind: "build",
  project: "/src/app",
  node: "mac",
  title: "App (Debug)",
  status: "running",
  started_ms,
  errors: 0,
  warnings: 0,
});

const error: Diagnostic = {
  severity: "error",
  message: "Cannot find 'titel' in scope",
  file: "Sources/App/View.swift",
  path: "C:\\src\\app\\Sources\\App\\View.swift",
  line: 12,
  column: 5,
};

describe("jobs", () => {
  it("follows a build from start to done", () => {
    let jobs: Jobs = {};
    jobs = applyJobEvent(jobs, { kind: "started", info: info("1") });
    jobs = applyJobEvent(jobs, { kind: "log", params: { job_id: "1", text: "a\n" } });
    jobs = applyJobEvent(jobs, { kind: "log", params: { job_id: "1", text: "b\n" } });
    jobs = applyJobEvent(jobs, { kind: "diagnostic", params: { job_id: "1", diagnostic: error } });
    jobs = applyJobEvent(jobs, {
      kind: "done",
      params: { job_id: "1", status: "failed", duration_ms: 900, errors: 1, warnings: 0 },
    });
    const job = jobs["1"];
    expect(job.log).toBe("a\nb\n");
    expect(job.complete).toBe(true);
    expect(job.info.status).toBe("failed");
    expect(job.info.errors).toBe(1);
    expect(job.diagnostics).toEqual([error]);
  });

  it("shows a job waiting for its turn until it comes", () => {
    let jobs: Jobs = applyJobEvent({}, { kind: "started", info: info("1") });
    jobs = applyJobEvent(jobs, { kind: "queued", params: { job_id: "1", ahead: 2 } });
    expect(jobs["1"].info.queued).toBe(2);
    expect(jobs["1"].info.status).toBe("running");
    jobs = applyJobEvent(jobs, { kind: "queued", params: { job_id: "1", ahead: 0 } });
    expect(jobs["1"].info.queued).toBeUndefined();
    // Cancelled while it waits.
    jobs = applyJobEvent(jobs, { kind: "queued", params: { job_id: "1", ahead: 1 } });
    jobs = applyJobEvent(jobs, {
      kind: "done",
      params: { job_id: "1", status: "cancelled", duration_ms: 9, errors: 0, warnings: 0 },
    });
    expect(jobs["1"].info.queued).toBeUndefined();
  });

  it("ignores notes for unknown jobs and keeps listed ones", () => {
    let jobs: Jobs = applyJobEvent({}, { kind: "log", params: { job_id: "9", text: "x\n" } });
    expect(jobs).toEqual({});
    jobs = applyJobEvent(jobs, { kind: "started", info: info("3", 3) });
    jobs = applyJobEvent(jobs, { kind: "list", jobs: [info("2", 2), info("1", 1)] });
    expect(sortedJobs(jobs).map((j) => j.info.id)).toEqual(["3", "2", "1"]);
    expect(jobs["2"].complete).toBe(false);
  });

  it("caps long logs", () => {
    let jobs: Jobs = applyJobEvent({}, { kind: "started", info: info("1") });
    const line = "x".repeat(99) + "\n";
    jobs = applyJobEvent(jobs, {
      kind: "log",
      params: { job_id: "1", text: line.repeat(UI_LOG_CAP / 100 + 10) },
    });
    jobs = applyJobEvent(jobs, { kind: "log", params: { job_id: "1", text: "last\n" } });
    expect(jobs["1"].log.length).toBeLessThanOrEqual(UI_LOG_CAP);
    expect(jobs["1"].log.endsWith("last\n")).toBe(true);
  });

  it("locates diagnostics on this machine", () => {
    expect(diagnosticLocation(error)).toBe("C:\\src\\app\\Sources\\App\\View.swift:12:5");
    expect(diagnosticLocation({ ...error, path: undefined, column: undefined })).toBe(
      "Sources/App/View.swift:12",
    );
    expect(diagnosticLocation({ severity: "error", message: "x" })).toBeNull();
  });
});
