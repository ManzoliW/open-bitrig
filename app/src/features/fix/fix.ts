// The fix loop's logic: what a failed build or run says to an agent, and
// which agent hears it. Pure, so it is tested without a terminal.

import type { AgentInfo } from "../../proto/AgentInfo";
import type { Diagnostic } from "../../proto/Diagnostic";
import type { JobInfo } from "../../proto/JobInfo";
import { samePath } from "../toolbar/selection";

/** Issues sent at most; the rest are counted, not listed. */
export const MAX_ISSUES = 30;
/** Log lines sent when a job failed without any diagnostic. */
export const LOG_LINES = 60;
/** Longest log line sent; a minified blob should not flood the prompt. */
const MAX_LINE = 400;

type Job = { info: Pick<JobInfo, "kind" | "title">; log: string; diagnostics: Diagnostic[] };

/** Text on one line: a multi-line message would read as several issues. */
function oneLine(text: string): string {
  return text.replace(/\s+/g, " ").trim();
}

/**
 * `file:line:col: severity: message`, like a compiler prints it. `file` is
 * relative to the repository, so it holds in the agent's own worktree (the
 * absolute `path` is the built checkout's, maybe not the agent's).
 */
export function issueLine(d: Diagnostic): string {
  const where = d.file ? [d.file, d.line, d.column].filter((x) => x !== undefined).join(":") : "";
  const what = `${d.severity}: ${oneLine(d.message)}`;
  return where ? `${where}: ${what}` : what;
}

/** Errors first, then warnings, keeping rigd's order within each. */
function errorsFirst(diagnostics: Diagnostic[]): Diagnostic[] {
  return [
    ...diagnostics.filter((d) => d.severity === "error"),
    ...diagnostics.filter((d) => d.severity !== "error"),
  ];
}

/** The last `count` non-empty lines of a log, each cut to a sane length. */
export function logTail(log: string, count = LOG_LINES): string[] {
  const lines = log.replace(/\x1b\[[0-9;]*[A-Za-z]/g, "").split(/\r?\n/);
  while (lines.length > 0 && lines[lines.length - 1].trim() === "") lines.pop();
  return lines
    .slice(-count)
    .map((l) => (l.length > MAX_LINE ? l.slice(0, MAX_LINE) + "…" : l));
}

/**
 * What the agent is told about `job`: a short instruction, then the issues
 * (`only` narrows them to the ones picked), or the end of the log when
 * there are none.
 */
export function fixMessage(job: Job, only?: Diagnostic[]): string {
  const what = `${job.info.kind} "${job.info.title}"`;
  const issues = errorsFirst(only ?? job.diagnostics);
  if (issues.length === 0) {
    const tail = logTail(job.log);
    const head = `The ${what} failed without a parsed error. Find the cause in the end of its log below, fix it in this worktree, and say when it should build again.`;
    return tail.length ? [head, "", ...tail].join("\n") : head;
  }
  const shown = issues.slice(0, MAX_ISSUES);
  const left = issues.length - shown.length;
  const noun = issues.length === 1 ? "this issue" : `these ${issues.length} issues`;
  const lines = [
    `The ${what} reported ${noun}. Fix ${issues.length === 1 ? "it" : "them"} in this worktree (paths are relative to the repository root), and say when it should build again.`,
    "",
    ...shown.map(issueLine),
  ];
  if (left > 0) lines.push(`… and ${left} more not listed.`);
  return lines.join("\n");
}

/**
 * `text` as one bracketed paste and then Enter, so a TUI (Claude Code,
 * Codex) takes the lines as one message instead of submitting at the first
 * newline. Newlines become `\r`, as a terminal's own paste sends them.
 */
export function pasteAndSubmit(text: string): string {
  const body = text.replace(/\x1b\[20[01]~/g, "").replace(/\r?\n/g, "\r");
  return `\x1b[200~${body}\x1b[201~\r`;
}

/** The agent whose worktree a job built (rigd names the worktree as the job's project). */
export function builtBy(agents: AgentInfo[], project: string): AgentInfo | null {
  return agents.find((a) => samePath(a.worktree, project)) ?? null;
}

/** The repository a job belongs to: its own folder, or the repository of the agent worktree it built. */
export function jobRepo(agents: AgentInfo[], project: string): string {
  return builtBy(agents, project)?.repo ?? project;
}

/** Newest first: by start time, then by id (a number while rigd runs). */
function newestFirst(a: AgentInfo, b: AgentInfo): number {
  return (b.started_ms ?? 0) - (a.started_ms ?? 0) || Number(b.id) - Number(a.id);
}

export type FixTarget = {
  /** The project's running agents, the default first. */
  agents: AgentInfo[];
  /** The repository to start a new agent in when there is none. */
  repo: string;
};

/**
 * Who can take the job's issues: the running agents of its repository, the
 * one whose worktree was built first, else the newest.
 */
export function fixTarget(agents: AgentInfo[], project: string): FixTarget {
  const repo = jobRepo(agents, project);
  const built = builtBy(agents, project);
  const running = agents
    .filter((a) => a.status.state === "running" && samePath(a.repo, repo))
    .sort((a, b) => (a === built ? -1 : b === built ? 1 : newestFirst(a, b)));
  return { agents: running, repo };
}
