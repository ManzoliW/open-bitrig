// The audit's logic: which folder it checks, and its findings as the Issues
// list and the agents take them.

import type { Jobs } from "../../lib/jobs";
import { joinPath } from "../../lib/targets";
import type { AgentInfo } from "../../proto/AgentInfo";
import type { AuditFinding } from "../../proto/AuditFinding";
import type { Diagnostic } from "../../proto/Diagnostic";
import { loadSelection } from "../toolbar/selection";

export type AuditPlace = {
  /** The repository's checkout or an agent's worktree. */
  root: string;
  /** The app's folder inside it, from Build settings; "" for the root. */
  folder: string;
  /** The folder to audit. */
  path: string;
};

const BUILD_TAB = "build:"; // as in shell/store, which pulls in the whole UI

/** What the shown tab is about: its build's folder, its chat's checkout or its agent's worktree. */
export function auditPlace(
  active: string | null,
  jobs: Jobs,
  agents: AgentInfo[],
  folderOf: (project: string) => string = (project) => loadSelection(project).folder,
): AuditPlace | null {
  if (!active) return null;
  const place = (root: string, folder: string): AuditPlace => ({ root, folder, path: joinPath(root, folder) });
  if (active.startsWith(BUILD_TAB)) {
    const project = jobs[active.slice(BUILD_TAB.length)]?.info.project;
    return project ? place(project, "") : null;
  }
  if (active.startsWith("chat:")) {
    try {
      const [project, checkout] = active.slice(5).split(":").map(decodeURIComponent);
      return project ? place(checkout || project, folderOf(project)) : null;
    } catch {
      return null; // A malformed legacy tab id.
    }
  }
  const agent = agents.find((a) => a.id === active);
  return agent ? place(agent.worktree, folderOf(agent.repo)) : null;
}

/** Errors and warnings as an agent gets them: with the fix, and paths from the repository's root. */
export function toFix(findings: AuditFinding[], folder: string): Diagnostic[] {
  const prefix = folder.trim().replace(/\\/g, "/").replace(/^\/+|\/+$/g, "");
  return findings.flatMap((f) =>
    f.severity === "info"
      ? []
      : [{
          severity: f.severity,
          message: `${f.message}. ${f.fix}`,
          file: f.file && prefix ? `${prefix}/${f.file}` : f.file,
          path: f.path,
          line: f.line,
          category: f.id,
        }],
  );
}
