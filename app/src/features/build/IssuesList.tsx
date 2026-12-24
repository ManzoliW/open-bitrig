// The Issues navigator: a job's diagnostics grouped by file, errors first.
// A row opens the file at the line in the editor (a `vscode://file` link);
// "Copy path" copies `path:line:col` for any other editor.

import { useMemo, useState, type ReactNode } from "react";
import { ChevronDown, ChevronRight, CircleX, Copy, FileCode, Info, TriangleExclamationPoint } from "lucide-react";
import { IconTooltip } from "../../components/ui/icon-tooltip";
import { diagnosticLocation } from "../../lib/jobs";
import { editorLink, groupIssues, lineCol, type Issue, type IssueFilter } from "./issues";

export function IssuesList<T extends Issue>({
  diagnostics,
  filter,
  empty,
  action,
}: {
  diagnostics: T[];
  filter: IssueFilter;
  /** Shown when nothing matches. */
  empty: string;
  /** An extra button for a row, such as "Fix with agent". */
  action?: (d: T) => ReactNode;
}) {
  const groups = useMemo(() => groupIssues(diagnostics, filter), [diagnostics, filter]);
  const [closed, setClosed] = useState<Set<string>>(() => new Set());
  if (groups.length === 0) return <div className="issues-empty muted">{empty}</div>;
  const toggle = (key: string) =>
    setClosed((c) => {
      const next = new Set(c);
      if (!next.delete(key)) next.add(key);
      return next;
    });
  return (
    <ul className="issues" role="tree">
      {groups.map((g) => {
        const open = !closed.has(g.key);
        return (
          <li key={g.key} role="treeitem" aria-expanded={open}>
            <button className="issue-file" onClick={() => toggle(g.key)} title={g.key || undefined}>
              {open ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
              <FileCode size={13} className="muted" />
              <span className="issue-file-name">{g.name ?? "Other issues"}</span>
              {g.dir && <span className="issue-file-dir muted">{g.dir}</span>}
              <span className="issue-file-counts">
                {g.errors > 0 && <span className="out-err">{g.errors}</span>}
                {g.warnings > 0 && <span className="out-warn">{g.warnings}</span>}
              </span>
            </button>
            {open && (
              <ul role="group">
                {g.items.map((d, i) => (
                  <IssueRow key={i} d={d} action={action} />
                ))}
              </ul>
            )}
          </li>
        );
      })}
    </ul>
  );
}

function IssueRow<T extends Issue>({ d, action }: { d: T; action?: (d: T) => ReactNode }) {
  const [copied, setCopied] = useState(false);
  const href = editorLink(d);
  const location = diagnosticLocation(d);
  const at = lineCol(d);
  const copy = async () => {
    if (!location) return;
    try {
      await navigator.clipboard.writeText(location);
      setCopied(true);
      setTimeout(() => setCopied(false), 1200);
    } catch {
      // No clipboard (an insecure page): the row's title shows the path.
    }
  };
  const Icon = { error: CircleX, warning: TriangleExclamationPoint, info: Info }[d.severity];
  const body = (
    <>
      <Icon size={14} className={`issue-icon ${d.severity}`} aria-label={d.severity} />
      <span className="issue-message">
        {d.message}
        {d.fix && <span className="issue-fix muted">{d.fix}</span>}
      </span>
      {at && <span className="issue-at">{at}</span>}
    </>
  );
  return (
    <li className={`issue ${d.severity}`} role="treeitem">
      {href ? (
        <a className="issue-row" href={href} title={`Open ${location} in the editor`}>
          {body}
        </a>
      ) : (
        <div className="issue-row" title={location ?? d.category ?? undefined}>
          {body}
        </div>
      )}
      {action?.(d)}
      {location && (
        <IconTooltip label={copied ? "Copied" : `Copy ${location}`}><button
          className="out-btn issue-copy"
          aria-label="Copy path"
          onClick={() => void copy()}
        >
          {copied ? <span className="small">Copied</span> : <Copy size={13} />}
        </button></IconTooltip>
      )}
    </li>
  );
}
