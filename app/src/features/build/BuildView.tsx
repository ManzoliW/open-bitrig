// One build or run in its tab: a header (status, title, node, duration,
// issue counts, Cancel/Stop), a progress bar while it runs, and the log.
// Issues are listed in the bottom drawer (features/drawer); a run's screen
// shows in the preview pane (features/preview).

import { useEffect } from "react";
import { Clock, CircleX, Server, Square, TriangleExclamationPoint } from "lucide-react";
import type { JobState } from "../../lib/jobs";
import { showDrawer } from "../drawer/drawerState";
import { FixButton } from "../fix/FixButton";
import { LogActions, LogView, useLogControls } from "./LogView";
import { StatusIcon, formatDuration, statusText, useNow } from "./status";
import "./build.css";

export { statusText } from "./status";

type Props = {
  job: JobState;
  visible: boolean;
  onCancel: () => void;
  onLoad: () => void;
};

export function BuildView({ job, visible, onCancel, onLoad }: Props) {
  const { info } = job;
  const controls = useLogControls();
  const running = info.status === "running";
  const now = useNow(running && visible);

  useEffect(() => {
    if (!job.complete) onLoad();
    // Once per job: later changes arrive as notifications.
  }, [info.id]);

  const duration = info.duration_ms ?? (running ? now - info.started_ms : undefined);
  return (
    <div className="build-view bv" style={{ display: visible ? "flex" : "none" }}>
      <header className="bv-head">
        <span className={`bv-badge s-${info.status}`}>
          <StatusIcon status={info.status} size={13} />
          {statusText(info.status, info.kind, info.queued)}
        </span>
        <span className="bv-title" title={info.project}>
          {info.title}
        </span>
        <span className="bv-meta muted">
          <span className="bv-kind">{info.kind}</span>
          <span className="bv-node" title="The machine doing the work">
            <Server size={12} /> {info.node}
          </span>
          {duration !== undefined && (
            <span title={running ? "Elapsed" : "Duration"}>
              <Clock size={12} /> {formatDuration(duration)}
            </span>
          )}
        </span>
        <span className="spacer" />
        {info.status === "failed" && job.complete && <FixButton job={job} label="Fix with agent" />}
        <button
          className={`bv-count ${info.errors ? "has-error" : ""}`}
          title="Show the errors in the Issues list (Ctrl+J toggles the drawer)"
          onClick={() => showDrawer("issues")}
        >
          <CircleX size={13} /> {info.errors}
        </button>
        <button
          className={`bv-count ${info.warnings ? "has-warning" : ""}`}
          title="Show the warnings in the Issues list"
          onClick={() => showDrawer("issues")}
        >
          <TriangleExclamationPoint size={13} /> {info.warnings}
        </button>
        <span className="bv-sep" />
        <LogActions controls={controls} />
        {running && (
          <button className="bv-stop" onClick={onCancel} title={info.kind === "run" ? "Stop the app" : "Cancel the build"}>
            <Square size={11} fill="currentColor" />
            {info.kind === "run" ? "Stop" : "Cancel"}
          </button>
        )}
      </header>
      <div className={`bv-progress ${running ? "on" : ""}`} role={running ? "progressbar" : undefined} aria-label={running ? "In progress" : undefined} />
      <LogView
        text={job.log}
        controls={controls}
        visible={visible}
        globalFind
        empty={job.complete ? (running ? "Waiting for output…" : "No output.") : "Loading the log…"}
      />
    </div>
  );
}
