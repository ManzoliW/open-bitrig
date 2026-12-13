// One build or run: status, diagnostics as clickable `file:line:col`, live
// log, and for a run the simulator's screen.

import { useEffect, useRef, useState } from "react";
import type { Diagnostic } from "./proto/Diagnostic";
import { diagnosticLocation, type JobState } from "./lib/jobs";
import type { RigClient } from "./lib/rpc";
import { SimScreen } from "./SimScreen";

type Props = {
  client: RigClient;
  job: JobState;
  visible: boolean;
  onCancel: () => void;
  onLoad: () => void;
};

export function BuildView({ client, job, visible, onCancel, onLoad }: Props) {
  const logRef = useRef<HTMLPreElement>(null);
  const [follow, setFollow] = useState(true);
  const { info } = job;

  useEffect(() => {
    if (!job.complete) onLoad();
    // Once per job: later changes arrive as notifications.
  }, [info.id]);

  useEffect(() => {
    const el = logRef.current;
    if (el && follow && visible) el.scrollTop = el.scrollHeight;
    // Diagnostics appearing above the log shrink it: stay at the tail.
  }, [job.log, job.diagnostics.length, follow, visible]);

  const onScroll = () => {
    const el = logRef.current;
    if (el) setFollow(el.scrollHeight - el.scrollTop - el.clientHeight < 40);
  };

  const running = info.status === "running";
  const log = (
    <pre className="build-log" ref={logRef} onScroll={onScroll}>
      {job.log || (job.complete ? "" : "Loading the log…")}
    </pre>
  );
  return (
    <div className="build-view" style={{ display: visible ? "flex" : "none" }}>
      <header className="build-head">
        <span className={`badge ${info.status}`}>{statusText(info.status, info.kind)}</span>
        <span className="build-title">{info.title}</span>
        <span className="muted small">
          on {info.node}
          {info.duration_ms !== undefined && ` · ${(info.duration_ms / 1000).toFixed(1)} s`}
          {` · ${plural(info.errors, "error")}, ${plural(info.warnings, "warning")}`}
        </span>
        {running && (
          <button onClick={onCancel}>{info.kind === "run" ? "Stop" : "Cancel"}</button>
        )}
      </header>
      {job.diagnostics.length > 0 && (
        <ul className="diagnostics">
          {job.diagnostics.map((d, i) => (
            <DiagnosticRow key={i} d={d} />
          ))}
        </ul>
      )}
      {info.simulator ? (
        <div className="run-body">
          <SimScreen
            client={client}
            udid={info.simulator.udid}
            name={`${info.simulator.name} (${info.simulator.runtime})`}
            live={running && visible}
          />
          {log}
        </div>
      ) : (
        log
      )}
    </div>
  );
}

function DiagnosticRow({ d }: { d: Diagnostic }) {
  const [copied, setCopied] = useState(false);
  const location = diagnosticLocation(d);
  const shown = d.file
    ? [d.file, d.line, d.column].filter((x) => x !== undefined).join(":")
    : null;
  const copy = async () => {
    if (!location) return;
    try {
      await navigator.clipboard.writeText(location);
      setCopied(true);
      setTimeout(() => setCopied(false), 1200);
    } catch {
      // No clipboard (an insecure page): the title still shows the path.
    }
  };
  return (
    <li className={`diagnostic ${d.severity}`}>
      <button
        className="diagnostic-row"
        onClick={() => void copy()}
        title={location ? `Copy ${location}` : undefined}
        disabled={!location}
      >
        <span className="severity">{d.severity}</span>
        {shown && <span className="location">{shown}</span>}
        <span className="message">{d.message}</span>
        {copied && <span className="muted small">copied</span>}
      </button>
    </li>
  );
}

export function statusText(status: JobState["info"]["status"], kind = "build"): string {
  switch (status) {
    case "running":
      return kind === "run" ? "Running" : "Building";
    case "succeeded":
      return kind === "run" ? "Exited" : "Succeeded";
    case "failed":
      return "Failed";
    case "cancelled":
      return kind === "run" ? "Stopped" : "Cancelled";
  }
}

function plural(n: number, noun: string) {
  return `${n} ${noun}${n === 1 ? "" : "s"}`;
}
