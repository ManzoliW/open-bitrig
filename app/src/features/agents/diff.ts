// Pure helpers for the agents feature: splitting a unified diff per file,
// arguments typed in the new-agent dialog, and status text.

import type { AgentInfo } from "../../proto/AgentInfo";

export type LineKind = "add" | "del" | "ctx" | "hunk" | "meta";

/** One line of a file's diff, with its numbers in the old and new file. */
export type DiffLine = { kind: LineKind; text: string; old?: number; new?: number };

/**
 * Splits `git diff` output into each file's text, keyed by the file's path
 * (the new path for renames, the old one for deletions).
 */
export function splitPatch(patch: string): Map<string, string> {
  const starts: number[] = patch.startsWith("diff --git ") ? [0] : [];
  for (let i = patch.indexOf("\ndiff --git "); i >= 0; i = patch.indexOf("\ndiff --git ", i + 1)) {
    starts.push(i + 1);
  }
  const files = new Map<string, string>();
  starts.forEach((start, k) => {
    const text = patch.slice(start, starts[k + 1] ?? patch.length);
    const path = patchPath(text);
    if (path !== null) files.set(path, text);
  });
  return files;
}

/** The path a file's diff is about, from its header lines. */
function patchPath(text: string): string | null {
  let minus: string | null = null;
  let plus: string | null = null;
  let renameTo: string | null = null;
  const end = text.search(/\n@@|\nBinary files /);
  const head = (end < 0 ? text : text.slice(0, end)).split("\n");
  for (const line of head) {
    if (line.startsWith("+++ ")) plus = stripPrefix(line.slice(4), "b/");
    else if (line.startsWith("--- ")) minus = stripPrefix(line.slice(4), "a/");
    else if (line.startsWith("rename to ")) renameTo = unquote(line.slice(10));
  }
  if (renameTo) return renameTo;
  if (plus && plus !== "/dev/null") return plus;
  if (minus && minus !== "/dev/null") return minus;
  // No ---/+++ lines (binary, mode-only): `diff --git a/x b/x`.
  const first = head[0] ?? "";
  const b = first.lastIndexOf(" b/");
  return b >= 0 ? unquote(first.slice(b + 3)) : null;
}

function stripPrefix(path: string, prefix: string): string {
  const p = unquote(path.replace(/\t$/, ""));
  return p.startsWith(prefix) ? p.slice(prefix.length) : p;
}

/** Git quotes paths with unusual characters in C style. */
function unquote(path: string): string {
  if (!path.startsWith('"') || !path.endsWith('"')) return path;
  const body = path.slice(1, -1);
  const bytes: number[] = [];
  for (let i = 0; i < body.length; i++) {
    const c = body[i];
    if (c !== "\\") {
      bytes.push(...new TextEncoder().encode(c));
      continue;
    }
    const n = body[++i];
    if (/[0-7]/.test(n)) {
      bytes.push(parseInt(body.slice(i, i + 3), 8));
      i += 2;
    } else {
      const map: Record<string, number> = { n: 10, t: 9, '"': 34, "\\": 92 };
      bytes.push(map[n] ?? n.charCodeAt(0));
    }
  }
  return new TextDecoder().decode(new Uint8Array(bytes));
}

/** Classifies one file's diff into numbered lines. */
export function diffLines(text: string): DiffLine[] {
  const out: DiffLine[] = [];
  let oldNo = 0;
  let newNo = 0;
  let inHunk = false;
  const lines = text.split("\n");
  if (lines[lines.length - 1] === "") lines.pop();
  for (const line of lines) {
    if (line.startsWith("@@")) {
      const m = /^@@ -(\d+)(?:,\d+)? \+(\d+)/.exec(line);
      oldNo = m ? Number(m[1]) : 0;
      newNo = m ? Number(m[2]) : 0;
      inHunk = true;
      out.push({ kind: "hunk", text: line });
    } else if (!inHunk) {
      out.push({ kind: "meta", text: line });
    } else if (line.startsWith("+")) {
      out.push({ kind: "add", text: line.slice(1), new: newNo++ });
    } else if (line.startsWith("-")) {
      out.push({ kind: "del", text: line.slice(1), old: oldNo++ });
    } else if (line.startsWith("\\")) {
      out.push({ kind: "meta", text: line });
    } else {
      out.push({ kind: "ctx", text: line.slice(1), old: oldNo++, new: newNo++ });
    }
  }
  return out;
}

/**
 * Splits an arguments line like a shell would for plain words and quotes:
 * `-c 'exec "$SHELL" -l'` is `["-c", 'exec "$SHELL" -l']`.
 */
export function splitArgs(line: string): string[] {
  const args: string[] = [];
  let current = "";
  let quote: string | null = null;
  let started = false;
  for (const c of line) {
    if (quote) {
      if (c === quote) quote = null;
      else current += c;
    } else if (c === '"' || c === "'") {
      quote = c;
      started = true;
    } else if (/\s/.test(c)) {
      if (started) args.push(current);
      current = "";
      started = false;
    } else {
      current += c;
      started = true;
    }
  }
  if (started) args.push(current);
  return args;
}

/** The part of a default branch name rigd takes from the command. */
export function programName(cmd: string): string {
  const base = cmd.split(/[/\\]/).pop() ?? cmd;
  const clean = base.replace(/\.exe$/i, "").replace(/[^A-Za-z0-9_-]/g, "");
  return clean || "agent";
}

export type AgentState = "running" | "exited" | "failed" | "killed" | "unknown";

export function agentState(agent?: AgentInfo): AgentState {
  if (!agent) return "unknown";
  if (agent.status.state === "running") return "running";
  if (agent.status.code === null) return "killed";
  return agent.status.code === 0 ? "exited" : "failed";
}

export function stateLabel(agent?: AgentInfo): string {
  if (!agent) return "unknown";
  if (agent.status.state === "running") return "running";
  return agent.status.code === null ? "killed" : `exited ${agent.status.code}`;
}

/** `now`, `12s`, `5m`, `3h`, `2d`. */
export function since(ms: number | undefined, now = Date.now()): string | null {
  if (ms === undefined) return null;
  const s = Math.max(0, Math.floor((now - ms) / 1000));
  if (s < 5) return "now";
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.floor(s / 60)}m`;
  if (s < 86400) return `${Math.floor(s / 3600)}h`;
  return `${Math.floor(s / 86400)}d`;
}
