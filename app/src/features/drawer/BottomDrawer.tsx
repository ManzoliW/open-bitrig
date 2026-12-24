// The bottom drawer under the tabs, like Xcode's debug area: Issues, the
// build log and, for a run, the app's own output after launch. It follows
// the active build tab, else the newest job. Resizable, collapsible
// (Ctrl+J), and it opens by itself when the job it follows fails.

import { useEffect, useMemo, useRef, useState } from "react";
import { ChevronDown, ChevronUp, CircleX, TriangleExclamationPoint } from "lucide-react";
import { IconTooltip } from "../../components/ui/icon-tooltip";
import { sortedJobs, type JobState } from "../../lib/jobs";
import { BUILD_TAB, useWorkspace } from "../../shell/store";
import { Splitter, usePaneSize } from "../../ui/Splitter";
import { IssuesList } from "../build/IssuesList";
import { LogActions, LogView, useLogControls } from "../build/LogView";
import { countIssues, matchesFilter, type IssueFilter } from "../build/issues";
import { splitLog } from "../build/logText";
import { StatusIcon } from "../build/status";
import { AuditActions, AuditPanel, useAudit } from "../audit/AuditPanel";
import { FixButton } from "../fix/FixButton";
import { showDrawer, toggleDrawer, useDrawer, type DrawerTab } from "./drawerState";
import "../build/build.css";
import "./drawer.css";

/** The job the drawer shows: the active build tab's, else the newest. */
function useFollowedJob(): JobState | null {
  const { active, jobs } = useWorkspace();
  return useMemo(() => {
    if (active?.startsWith(BUILD_TAB)) {
      const job = jobs[active.slice(BUILD_TAB.length)];
      if (job) return job;
    }
    return sortedJobs(jobs)[0] ?? null;
  }, [active, jobs]);
}

export function BottomDrawer() {
  const ws = useWorkspace();
  const job = useFollowedJob();
  const drawer = useDrawer();
  const [height, setHeight] = usePaneSize({ id: "drawer", initial: 240, min: 96, max: 1200 });
  const [filter, setFilter] = useState<IssueFilter>("all");
  const buildControls = useLogControls();
  const appControls = useLogControls();
  const audit = useAudit();

  // Ctrl+J, except in a terminal, where agents read it as a newline.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!(e.ctrlKey || e.metaKey) || e.altKey || e.shiftKey || e.key.toLowerCase() !== "j") return;
      if ((e.target as HTMLElement | null)?.closest?.(".xterm")) return;
      e.preventDefault();
      toggleDrawer();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  // Open by itself when the followed job finishes with errors or fails.
  const seen = useRef(new Map<string, string>());
  useEffect(() => {
    if (!job) return;
    const before = seen.current.get(job.info.id);
    seen.current.set(job.info.id, job.info.status);
    if (before !== "running" || job.info.status === "running") return;
    if (job.info.errors > 0) showDrawer("issues");
    else if (job.info.status === "failed") showDrawer("build");
  }, [job?.info.id, job?.info.status, job?.info.errors]);

  // A job not watched from its start has no log or diagnostics yet.
  const { loadJob, report } = ws;
  useEffect(() => {
    if (job && !job.complete && drawer.open) void loadJob(job.info.id).catch(report);
  }, [job?.info.id, job?.complete, drawer.open]);

  const split = useMemo(() => (job ? splitLog(job) : null), [job?.log, job?.info.kind]);
  const counts = useMemo(() => countIssues(job?.diagnostics ?? []), [job?.diagnostics]);
  const hasApp = split?.app != null;
  const tab: DrawerTab = drawer.tab === "app" && !hasApp ? "build" : drawer.tab;
  const running = job?.info.status === "running";
  // What "Send N issues to agent" sends: the issues the filter shows.
  const shownIssues = useMemo(
    () => (job?.diagnostics ?? []).filter((d) => matchesFilter(d, filter)),
    [job?.diagnostics, filter],
  );
  const fixable = shownIssues.length;

  const tabs: { id: DrawerTab; label: string }[] = [
    { id: "issues", label: `Issues (${counts.errors + counts.warnings})` },
    { id: "build", label: hasApp || job?.info.kind === "build" || !job ? "Build log" : "Log" },
    ...(hasApp ? [{ id: "app" as const, label: "App log" }] : []),
    { id: "audit", label: "Audit" },
  ];

  const header = (
    <div className="drawer-head">
      <div className="drawer-tabs" role="tablist">
        {tabs.map((t) => (
          <button
            key={t.id}
            role="tab"
            aria-selected={drawer.open && tab === t.id}
            className={`drawer-tab ${drawer.open && tab === t.id ? "active" : ""}`}
            onClick={() => showDrawer(t.id)}
          >
            {t.id === "issues" && counts.errors > 0 && <CircleX size={12} className="out-ic s-error" />}
            {t.id === "issues" && counts.errors === 0 && counts.warnings > 0 && (
              <TriangleExclamationPoint size={12} className="out-ic s-warning" />
            )}
            {t.label}
          </button>
        ))}
      </div>
      {job && tab !== "audit" && (
        <span className="drawer-job muted" title={`${job.info.project} on ${job.info.node}`}>
          <StatusIcon status={job.info.status} size={12} />
          <span className="drawer-job-title">
            {job.info.kind} · {job.info.title}
          </span>
        </span>
      )}
      <span className="spacer" />
      {drawer.open && tab === "issues" && (
        <div className="out-seg" role="radiogroup" aria-label="Show">
          {(
            [
              ["all", "All"],
              ["errors", `Errors ${counts.errors}`],
              ["warnings", `Warnings ${counts.warnings}`],
            ] as const
          ).map(([id, label]) => (
            <button
              key={id}
              role="radio"
              aria-checked={filter === id}
              className={filter === id ? "on" : ""}
              onClick={() => setFilter(id)}
            >
              {label}
            </button>
          ))}
        </div>
      )}
      {drawer.open && tab === "issues" && job && !running && fixable > 0 && (
        <FixButton
          job={job}
          issues={fixable === job.diagnostics.length ? undefined : shownIssues}
          label={`Send ${fixable} ${fixable === 1 ? "issue" : "issues"} to agent`}
        />
      )}
      {drawer.open && tab === "audit" && <AuditActions audit={audit} />}
      {drawer.open && tab === "build" && <LogActions controls={buildControls} />}
      {drawer.open && tab === "app" && <LogActions controls={appControls} />}
      <IconTooltip label={drawer.open ? "Hide the drawer (Ctrl+J)" : "Show the drawer (Ctrl+J)"}><button
        className="out-btn"
        aria-label={drawer.open ? "Hide the drawer" : "Show the drawer"}
        onClick={toggleDrawer}
      >
        {drawer.open ? <ChevronDown size={14} /> : <ChevronUp size={14} />}
      </button></IconTooltip>
    </div>
  );

  if (!drawer.open) return <section className="drawer collapsed">{header}</section>;

  // Nothing to show yet: one line, not a tall empty panel.
  if (!job && tab !== "audit") {
    return (
      <section className="drawer">
        {header}
        <div className="issues-empty muted">No builds yet. Build or run a project to see its issues and log here.</div>
      </section>
    );
  }

  let body;
  if (tab === "audit" || !job) {
    body = <AuditPanel audit={audit} />;
  } else if (tab === "issues") {
    body = (
      <IssuesList
        diagnostics={job.diagnostics}
        filter={filter}
        action={
          running
            ? undefined
            : (d) => <FixButton job={job} issues={[d]} label="Fix this issue with an agent" compact />
        }
        empty={
          !job.complete
            ? "Loading…"
            : running
              ? "No issues so far."
              : filter === "all"
                ? "No issues."
                : `No ${filter}.`
        }
      />
    );
  } else if (tab === "app") {
    body = (
      <LogView
        key={"app" + job.info.id}
        text={split?.app ?? ""}
        controls={appControls}
        visible
        empty={split?.launched ? "No output from the app yet." : running ? "The app has not launched yet." : "The app did not launch."}
      />
    );
  } else {
    body = (
      <LogView
        key={"build" + job.info.id}
        text={split?.build ?? ""}
        controls={buildControls}
        visible
        empty={job.complete ? "No output." : "Loading the log…"}
      />
    );
  }

  return (
    <>
      <Splitter axis="y" side={1} size={height} onSize={setHeight} label="Resize the drawer" />
      <section className="drawer" style={{ height }}>
        {header}
        <div className="drawer-body">{body}</div>
      </section>
    </>
  );
}
