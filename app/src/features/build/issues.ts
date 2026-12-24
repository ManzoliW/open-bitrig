// The Issues list's logic: diagnostics grouped by file, errors first, and
// the links that open a file in the editor.

import type { Diagnostic } from "../../proto/Diagnostic";

/** What the list shows: a build's diagnostic, or an audit's finding with a note severity and a fix. */
export type Issue = Omit<Diagnostic, "severity"> & {
  severity: Diagnostic["severity"] | "info";
  fix?: string;
};

export type IssueFilter = "all" | "errors" | "warnings";

export type IssueGroup<T extends Issue = Diagnostic> = {
  /** Unique per group: the file as rigd reported it, or "" without a file. */
  key: string;
  /** The file's name, or `null` for issues without a file. */
  name: string | null;
  /** The folder part of the reported file ("" at the project's root). */
  dir: string;
  errors: number;
  warnings: number;
  items: T[];
};

export function matchesFilter(d: Issue, filter: IssueFilter): boolean {
  if (filter === "errors") return d.severity === "error";
  if (filter === "warnings") return d.severity === "warning";
  return true;
}

function splitPath(file: string): { dir: string; name: string } {
  const cut = Math.max(file.lastIndexOf("/"), file.lastIndexOf("\\"));
  return { dir: cut < 0 ? "" : file.slice(0, cut), name: file.slice(cut + 1) };
}

const rank = (d: Issue) => ["error", "warning", "info"].indexOf(d.severity);

/**
 * Groups by file: files with errors first, then by name; issues without a
 * file last. Inside a file: errors first, then by line and column.
 */
export function groupIssues<T extends Issue>(diagnostics: T[], filter: IssueFilter = "all"): IssueGroup<T>[] {
  const groups = new Map<string, IssueGroup<T>>();
  for (const d of diagnostics) {
    if (!matchesFilter(d, filter)) continue;
    const file = d.file ?? d.path ?? "";
    let group = groups.get(file);
    if (!group) {
      const { dir, name } = splitPath(file);
      group = { key: file, name: file ? name : null, dir, errors: 0, warnings: 0, items: [] };
      groups.set(file, group);
    }
    group.items.push(d);
    if (d.severity === "error") group.errors++;
    else if (d.severity === "warning") group.warnings++;
  }
  const list = [...groups.values()];
  for (const g of list) {
    g.items.sort(
      (a, b) =>
        rank(a) - rank(b) || (a.line ?? 0) - (b.line ?? 0) || (a.column ?? 0) - (b.column ?? 0),
    );
  }
  return list.sort((a, b) => {
    if ((a.name === null) !== (b.name === null)) return a.name === null ? 1 : -1;
    if ((a.errors > 0) !== (b.errors > 0)) return a.errors > 0 ? -1 : 1;
    return (a.name ?? "").localeCompare(b.name ?? "") || a.dir.localeCompare(b.dir);
  });
}

export function countIssues(diagnostics: Issue[]) {
  let errors = 0;
  let warnings = 0;
  for (const d of diagnostics) {
    if (d.severity === "error") errors++;
    else if (d.severity === "warning") warnings++;
  }
  return { errors, warnings };
}

/** `line:col`, `line` or "" for a diagnostic. */
export function lineCol(d: Issue): string {
  if (d.line === undefined) return "";
  return d.column === undefined ? `${d.line}` : `${d.line}:${d.column}`;
}

/**
 * A `vscode://file/…:line:col` link that opens the diagnostic in VS Code (or
 * a fork that registers the scheme), or `null` when the file is not on this
 * machine (`path` is set only for files inside the synced project).
 */
export function editorLink(d: Issue): string | null {
  if (!d.path) return null;
  let path = d.path.replace(/\\/g, "/");
  if (!path.startsWith("/")) path = "/" + path;
  const at = [d.line, d.column].filter((x) => x !== undefined).join(":");
  return `vscode://file${encodeURI(path)}${at ? ":" + at : ""}`;
}
