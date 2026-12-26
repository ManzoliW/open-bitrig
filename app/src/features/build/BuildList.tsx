// Recent builds and runs in the sidebar.

import { Hammer, Play } from "lucide-react";
import type { JobState } from "../../lib/jobs";
import { StatusIcon, formatDuration, statusText } from "./status";
import "./build.css";

export function BuildList({
  jobs,
  active,
  onSelect,
}: {
  jobs: JobState[];
  /** The active tab id (`build:<id>` for a job). */
  active: string | null;
  onSelect: (id: string) => void;
}) {
  if (jobs.length === 0) return null;
  return (
    <section className="project">
      <div className="project-head">
        <span className="project-name">Builds and runs</span>
      </div>
      <ul className="agents job-list">
        {jobs.map((job) => {
          const { info } = job;
          const Kind = info.kind === "run" ? Play : Hammer;
          const status = statusText(info.status, info.kind, info.queued);
          return (
            <li key={info.id}>
              <button
                className={`agent job-item ${active === "build:" + info.id ? "active" : ""}`}
                onClick={() => onSelect(info.id)}
                title={`${status} · ${info.project} on ${info.node}`}
              >
                <StatusIcon status={info.status} size={14} />
                <span className="job-item-text">
                  <span className="job-item-title">{info.title}</span>
                  <span className="job-item-sub muted">
                    <Kind size={11} /> {status}
                    {info.duration_ms !== undefined && ` · ${formatDuration(info.duration_ms)}`}
                  </span>
                </span>
                {info.errors > 0 && <span className="out-err">{info.errors}</span>}
                {info.warnings > 0 && <span className="out-warn">{info.warnings}</span>}
              </button>
            </li>
          );
        })}
      </ul>
    </section>
  );
}

export function JobDot({ job }: { job?: JobState }) {
  const status = job?.info.status ?? "cancelled";
  return <span className={`dot job-${status}`} title={statusText(status, job?.info.kind, job?.info.queued)} />;
}
