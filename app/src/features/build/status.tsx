// A job's status in words and as an icon, and durations.

import { useEffect, useState } from "react";
import { Ban, CircleCheck, CircleX, LoaderCircle } from "lucide-react";
import type { JobStatus } from "../../proto/JobStatus";

/** `queued` is how many builds are ahead of a job still waiting for its turn. */
export function statusText(status: JobStatus, kind = "build", queued?: number): string {
  switch (status) {
    case "running":
      if (queued) return `Queued (${queued} ahead)`;
      return kind === "run" ? "Running" : "Building";
    case "succeeded":
      return kind === "run" ? "Exited" : "Succeeded";
    case "failed":
      return "Failed";
    case "cancelled":
      return kind === "run" ? "Stopped" : "Cancelled";
  }
}

export function StatusIcon({ status, size = 14 }: { status: JobStatus; size?: number }) {
  const props = { size, className: `status-icon s-${status}`, "aria-hidden": true };
  switch (status) {
    case "running":
      return <LoaderCircle {...props} />;
    case "succeeded":
      return <CircleCheck {...props} />;
    case "failed":
      return <CircleX {...props} />;
    case "cancelled":
      return <Ban {...props} />;
  }
}

/** `850 ms`, `12.3 s`, `2 m 05 s`. */
export function formatDuration(ms: number): string {
  if (ms < 1000) return `${Math.max(0, Math.round(ms))} ms`;
  if (ms < 60_000) return `${(ms / 1000).toFixed(1)} s`;
  const s = Math.floor(ms / 1000);
  return `${Math.floor(s / 60)} m ${String(s % 60).padStart(2, "0")} s`;
}

/** The current time, ticking every second while `live`. */
export function useNow(live: boolean): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!live) return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [live]);
  return now;
}
