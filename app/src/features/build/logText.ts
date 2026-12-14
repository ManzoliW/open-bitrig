// Log text helpers: a run's log split into the build part and the app's own
// output, chunks for fast rendering, line tints and search.

import type { JobState } from "../../lib/jobs";

/**
 * rigd writes this line just before it launches the app; the app's own
 * output follows. Mirrors `rig_proto::methods::LAUNCH_MARK` (a constant,
 * so ts-rs does not export it).
 */
export const LAUNCH_MARK = "rig: launching ";

/** What `lib/jobs.ts` puts first when it drops the start of a long log. */
const DROPPED = "[earlier lines dropped]\n";

export type SplitLog = {
  build: string;
  /** The app's output, or `null` when it cannot be told apart. */
  app: string | null;
  launched: boolean;
};

/**
 * A run's log in two parts at the launch mark (the mark stays in the build
 * part). A build's log, or a run's whose mark was dropped by the UI's cap,
 * is one part.
 */
export function splitLog(job: Pick<JobState, "log"> & { info: { kind: string } }): SplitLog {
  const { log } = job;
  if (job.info.kind !== "run") return { build: log, app: null, launched: false };
  const at = log.startsWith(LAUNCH_MARK) ? 0 : log.indexOf("\n" + LAUNCH_MARK);
  if (at < 0) {
    // Long app output can push the mark out of the capped log.
    if (log.startsWith(DROPPED)) return { build: log, app: null, launched: false };
    return { build: log, app: "", launched: false };
  }
  const end = log.indexOf("\n", at === 0 ? 0 : at + 1);
  if (end < 0) return { build: log, app: "", launched: true };
  return { build: log.slice(0, end + 1), app: log.slice(end + 1), launched: true };
}

export type Chunk = { start: number; text: string };

/**
 * The log in chunks of `size` lines (the last may be shorter); `start` is
 * the first line's 0-based number. Unchanged chunks keep equal `text`, so a
 * memoised chunk only re-renders when its own lines change. A final newline
 * does not make an empty last line.
 */
export function chunkLog(text: string, size = 200): Chunk[] {
  const chunks: Chunk[] = [];
  if (!text) return chunks;
  const lines = (text.endsWith("\n") ? text.slice(0, -1) : text).split("\n");
  for (let i = 0; i < lines.length; i += size) {
    chunks.push({ start: i, text: lines.slice(i, i + size).join("\n") });
  }
  return chunks;
}

export type LineKind = "error" | "warning" | "success" | "rig" | "";

const ERROR =
  /(^|[\s:])(fatal )?error:|\*\* [A-Z ]*FAILED \*\*|^FAILURE:|^BUILD FAILED|^e: |^E\/|FATAL EXCEPTION/;
const WARNING = /(^|[\s:])warning:|^w: |^W\//;
const SUCCESS = /\*\* [A-Z ]*SUCCEEDED \*\*|^BUILD SUCCESSFUL/;

/** How a log line is tinted. */
export function lineKind(line: string): LineKind {
  if (line.startsWith("rig: ")) return "rig";
  if (ERROR.test(line)) return "error";
  if (WARNING.test(line)) return "warning";
  if (SUCCESS.test(line)) return "success";
  return "";
}

export type Match = { line: number; col: number };

/** Every case-insensitive occurrence of `query`, by line; at most `limit`. */
export function findMatches(text: string, query: string, limit = 10_000): Match[] {
  const matches: Match[] = [];
  if (!query) return matches;
  const hay = text.toLowerCase();
  const needle = query.toLowerCase();
  let line = 0;
  let lineStart = 0;
  let at = hay.indexOf(needle);
  while (at >= 0 && matches.length < limit) {
    // Advance the line counter to `at`.
    let nl = hay.indexOf("\n", lineStart);
    while (nl >= 0 && nl < at) {
      line++;
      lineStart = nl + 1;
      nl = hay.indexOf("\n", lineStart);
    }
    matches.push({ line, col: at - lineStart });
    at = hay.indexOf(needle, at + needle.length);
  }
  return matches;
}

/** A line cut into plain and matched parts, for highlighting. */
export function highlightParts(line: string, query: string): { text: string; hit: boolean; col: number }[] {
  if (!query) return [{ text: line, hit: false, col: 0 }];
  const parts: { text: string; hit: boolean; col: number }[] = [];
  const hay = line.toLowerCase();
  const needle = query.toLowerCase();
  let from = 0;
  let at = hay.indexOf(needle);
  while (at >= 0) {
    if (at > from) parts.push({ text: line.slice(from, at), hit: false, col: from });
    parts.push({ text: line.slice(at, at + needle.length), hit: true, col: at });
    from = at + needle.length;
    at = hay.indexOf(needle, from);
  }
  if (from < line.length || parts.length === 0) parts.push({ text: line.slice(from), hit: false, col: from });
  return parts;
}
