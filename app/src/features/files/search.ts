// Finding files by name, and cutting text into marked and plain parts.
import { fuzzyMatch } from "../palette/fuzzy";

export type FileHit = { path: string; indices: number[] };

/**
 * The files whose name, or else path, matches, best first. A match in the
 * name counts for more than one spread over folders; shorter paths win ties.
 */
export function findFiles(paths: string[], query: string, limit: number): FileHit[] {
  // People paste paths with either slash.
  const wanted = query.trim().replace(/\\/g, "/");
  if (!wanted) return [];
  const hits: (FileHit & { score: number })[] = [];
  for (const path of paths) {
    const start = path.lastIndexOf("/") + 1;
    const name = wanted.includes("/") ? null : fuzzyMatch(wanted, path.slice(start));
    if (name) {
      hits.push({ path, indices: name.indices.map(i => i + start), score: name.score + 100 });
      continue;
    }
    const whole = fuzzyMatch(wanted, path);
    if (whole) hits.push({ path, indices: whole.indices, score: whole.score });
  }
  hits.sort((a, b) => b.score - a.score || a.path.length - b.path.length || (a.path < b.path ? -1 : 1));
  return hits.slice(0, limit).map(({ path, indices }) => ({ path, indices }));
}

export type Part = { text: string; marked: boolean };

/** `text` cut at the ranges (start, end), which are in order. */
export function parts(text: string, ranges: readonly (readonly [number, number])[]): Part[] {
  const out: Part[] = [];
  let at = 0;
  for (const [start, end] of ranges) {
    if (start > at) out.push({ text: text.slice(at, start), marked: false });
    if (end > start) out.push({ text: text.slice(start, end), marked: true });
    at = Math.max(at, end);
  }
  if (at < text.length) out.push({ text: text.slice(at), marked: false });
  return out;
}

/** Neighbouring indices as ranges. */
export function ranges(indices: number[]): [number, number][] {
  const out: [number, number][] = [];
  for (const i of indices) {
    const last = out.at(-1);
    if (last && last[1] === i) last[1] = i + 1;
    else out.push([i, i + 1]);
  }
  return out;
}

/** "1\n2\n3", for the line numbers beside a file. */
export function lineNumbers(content: string): string {
  let lines = 1;
  for (let i = content.indexOf("\n"); i >= 0; i = content.indexOf("\n", i + 1)) lines++;
  // The end of the last line does not start another one.
  if (lines > 1 && content.endsWith("\n")) lines--;
  return Array.from({ length: lines }, (_, i) => i + 1).join("\n");
}
