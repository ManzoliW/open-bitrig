// Recent builds and runs in the sidebar.

import { statusText } from "./BuildView";
import type { JobState } from "../../lib/jobs";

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
      <ul className="agents">
        {jobs.map((job) => (
          <li key={job.info.id}>
            <button
              className={`agent ${active === "build:" + job.info.id ? "active" : ""}`}
              onClick={() => onSelect(job.info.id)}
              title={job.info.project}
            >
              <JobDot job={job} />
              <span className="agent-branch">{job.info.title}</span>
              <span className="muted small">
                {statusText(job.info.status, job.info.kind)}
                {job.info.errors > 0 && ` · ${job.info.errors} ✕`}
              </span>
            </button>
          </li>
        ))}
      </ul>
    </section>
  );
}

export function JobDot({ job }: { job?: JobState }) {
  const status = job?.info.status ?? "cancelled";
  return <span className={`dot job-${status}`} title={statusText(status, job?.info.kind)} />;
}
