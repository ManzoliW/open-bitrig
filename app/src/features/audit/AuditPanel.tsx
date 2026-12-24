// The drawer's Audit tab: known App Store and Google Play problems in the
// project the shown tab is about, in the same list as build issues.

import { useState } from "react";
import { ShieldCheck } from "lucide-react";
import type { AuditReport } from "../../proto/AuditReport";
import { useWorkspace } from "../../shell/store";
import { IssuesList } from "../build/IssuesList";
import { FixButton } from "../fix/FixButton";
import { auditPlace, toFix, type AuditPlace } from "./audit";
import "./audit.css";

/** The last audit of a folder. */
type Result = { running: boolean; report?: AuditReport; error?: string };

export type Audit = {
  place: AuditPlace | null;
  result: Result | null;
  run: () => Promise<void>;
};

export function useAudit(): Audit {
  const ws = useWorkspace();
  const [results, setResults] = useState<Record<string, Result>>({});
  const place = auditPlace(ws.active, ws.jobs, ws.agents);
  return {
    place,
    result: (place && results[place.path]) ?? null,
    run: async () => {
      if (!place) return;
      const { path } = place;
      const set = (result: Result) => setResults((all) => ({ ...all, [path]: result }));
      set({ ...results[path], running: true });
      try {
        set({ running: false, report: await ws.client.call("project.audit", { path }) });
      } catch (e) {
        set({ running: false, error: e instanceof Error ? e.message : String(e) });
      }
    },
  };
}

const name = (path: string) => path.split(/[\\/]/).filter(Boolean).pop() ?? path;

/** The drawer header's part: what was found, and the buttons. */
export function AuditActions({ audit: { place, result, run } }: { audit: Audit }) {
  if (!place) return null;
  const report = result?.report;
  const issues = report ? toFix(report.findings, place.folder) : [];
  return (
    <>
      {report && (
        <span className="audit-summary muted" role="status" title={report.root}>
          {report.summary}
        </span>
      )}
      {issues.length > 0 && !result?.running && (
        <FixButton
          job={{ info: { kind: "audit", title: name(place.path), project: place.root }, log: "", diagnostics: issues }}
          label={`Send ${issues.length} ${issues.length === 1 ? "issue" : "issues"} to agent`}
        />
      )}
      <button className="audit-run" disabled={result?.running} onClick={() => void run()} title={`Audit ${place.path}`}>
        <ShieldCheck size={13} />
        {result?.running ? "Auditing…" : result ? "Audit again" : "Run audit"}
      </button>
    </>
  );
}

export function AuditPanel({ audit: { place, result } }: { audit: Audit }) {
  if (!place) return <div className="issues-empty muted">Open a chat, an agent or a build to audit its project.</div>;
  if (result?.error) return <div className="issues-empty" role="alert">{result.error}</div>;
  const report = result?.report;
  if (!report) {
    return (
      <div className="issues-empty muted">
        Checks {name(place.path)} for problems that commonly get an app refused at upload or rejected in review. It only
        reads the project's files.
      </div>
    );
  }
  return (
    <>
      <IssuesList diagnostics={report.findings} filter="all" empty="No known problems found." />
      <div className="audit-note muted">Only known problems are checked; a store can still refuse the app.</div>
    </>
  );
}
