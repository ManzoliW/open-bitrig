// The right-hand pane: the screen of a run (the newest running one unless
// the user picked another), live while it runs, inside a phone frame. A
// header names the device, says whether the screen is live, and holds the
// screenshot and view buttons.

import { useEffect, useRef, useState } from "react";
import {
  Copy,
  Download,
  Maximize,
  Smartphone,
  ZoomIn,
  type LucideIcon,
} from "lucide-react";
import { sortedJobs, type JobState } from "../../lib/jobs";
import type { RigClient } from "../../lib/rpc";
import { useWorkspace } from "../../shell/store";
import { formatFps, type Zoom } from "./geometry";
import { chosenRun, isBuilding, platformOf, previewRuns, runLabel, runPhase, type Pick } from "./runs";
import { SimScreen } from "./SimScreen";
import { useSimStream } from "./useSimStream";
import "./preview.css";

export function PreviewPane() {
  const { client, jobs } = useWorkspace();
  const runs = previewRuns(sortedJobs(jobs));
  const [pick, setPick] = useState<Pick | null>(null);
  const run = chosenRun(runs, pick);

  return (
    <section className="preview" aria-label="Preview">
      {run ? (
        <RunPreview
          key={run.info.id}
          client={client}
          run={run}
          runs={runs}
          onPick={(id) => setPick({ id, newest: runs[0].info.id })}
        />
      ) : (
        <EmptyPreview />
      )}
    </section>
  );
}

function EmptyPreview() {
  return (
    <div className="pv-empty">
      <Smartphone className="pv-empty-icon" size={36} strokeWidth={1.5} aria-hidden />
      <div className="pv-empty-title">No app running</div>
      <div className="pv-empty-hint">
        Click Run in the toolbar or press <kbd>Ctrl</kbd>+<kbd>R</kbd> to build your app and see it
        here.
      </div>
    </div>
  );
}

// View settings are a per-viewer convenience: kept in localStorage when it
// works, defaults otherwise.
function useStored<T extends string>(key: string, initial: T, allowed: readonly T[]) {
  const [value, setValue] = useState<T>(() => {
    try {
      const v = localStorage.getItem(key) as T | null;
      return v && allowed.includes(v) ? v : initial;
    } catch {
      return initial;
    }
  });
  const set = (v: T) => {
    setValue(v);
    try {
      localStorage.setItem(key, v);
    } catch {
      // Private window or blocked storage: the setting lasts this session.
    }
  };
  return [value, set] as const;
}

const NOTE_MS = 2500;

function RunPreview({
  client,
  run,
  runs,
  onPick,
}: {
  client: RigClient;
  run: JobState;
  runs: JobState[];
  onPick: (id: string) => void;
}) {
  const sim = run.info.simulator!;
  const live = run.info.status === "running";
  const platform = platformOf(run);
  const stream = useSimStream(client, sim.udid, live);
  const [framed, setFramed] = useStored("rig.preview.frame", "on", ["on", "off"] as const);
  const [zoom, setZoom] = useStored<Zoom>("rig.preview.zoom", "fit", ["fit", "actual"] as const);
  const [scale, setScale] = useState(1);
  const [busy, setBusy] = useState<"save" | "copy" | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const img = useRef<HTMLImageElement>(null);

  useEffect(() => {
    if (!note) return;
    const timer = setTimeout(() => setNote(null), NOTE_MS);
    return () => clearTimeout(timer);
  }, [note]);

  // A screenshot: a fresh PNG from the simulator while the run is live,
  // else the last frame shown.
  const screenshot = async (): Promise<Blob> => {
    if (live) {
      const shot = await client.call("sim.screenshot", { simulator: sim.udid });
      const bytes = Uint8Array.from(atob(shot.png), (c) => c.charCodeAt(0));
      return new Blob([bytes], { type: "image/png" });
    }
    return lastFrameAsPng(img.current);
  };

  const save = async () => {
    setBusy("save");
    try {
      const blob = await screenshot();
      const href = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = href;
      a.download = `${sim.name.replace(/[^\w.-]+/g, "-")}.png`;
      a.click();
      setTimeout(() => URL.revokeObjectURL(href), 10_000);
      setNote("Screenshot saved");
    } catch (e) {
      setNote((e as Error).message);
    } finally {
      setBusy(null);
    }
  };

  const copy = async () => {
    if (typeof ClipboardItem === "undefined" || !navigator.clipboard?.write) {
      setNote("Copying images isn't available here; use Save");
      return;
    }
    setBusy("copy");
    try {
      // A promise inside the item keeps the user's click as the gesture
      // that allows the write, even though the PNG arrives later.
      await navigator.clipboard.write([new ClipboardItem({ "image/png": screenshot() })]);
      setNote("Screenshot copied");
    } catch (e) {
      setNote(`Couldn't copy: ${(e as Error).message || "clipboard refused"}; use Save`);
    } finally {
      setBusy(null);
    }
  };

  const hasFrame = stream.src !== null;
  const canShoot = live || hasFrame;
  const status = !live ? "stopped" : hasFrame ? "live" : "waiting";
  const statusText =
    status === "live" ? (stream.fps > 0 ? `Live · ${formatFps(stream.fps)}` : "Live") : status === "waiting" ? "Connecting" : "Stopped";

  return (
    <>
      <header className="pv-header">
        <div className="pv-title">
          <div className="pv-device-name" title={`${sim.name} (${sim.runtime})`}>
            {sim.name}
          </div>
          <div className="pv-subline">
            <span className={`pv-live pv-live-${status}`}>
              <span className="pv-dot" aria-hidden />
              {statusText}
            </span>
            {sim.runtime && <span className="pv-runtime">{sim.runtime}</span>}
          </div>
        </div>
        <div className="pv-tools" role="toolbar" aria-label="Preview tools">
          <ToolButton
            icon={Download}
            label="Save screenshot"
            onClick={() => void save()}
            disabled={!canShoot || busy !== null}
          />
          <ToolButton
            icon={Copy}
            label="Copy screenshot"
            onClick={() => void copy()}
            disabled={!canShoot || busy !== null}
          />
          <ToolButton
            icon={zoom === "fit" ? ZoomIn : Maximize}
            label={zoom === "fit" ? `Actual size (now ${Math.round(scale * 100)}%)` : "Fit to pane"}
            onClick={() => setZoom(zoom === "fit" ? "actual" : "fit")}
          />
          <ToolButton
            icon={Smartphone}
            label={framed === "on" ? "Hide device frame" : "Show device frame"}
            pressed={framed === "on"}
            onClick={() => setFramed(framed === "on" ? "off" : "on")}
          />
        </div>
      </header>
      {runs.length > 1 && (
        <div className="pv-picker">
          <select
            aria-label="Run to show"
            value={run.info.id}
            onChange={(e) => onPick(e.target.value)}
          >
            {runs.map((r) => (
              <option key={r.info.id} value={r.info.id}>
                {runLabel(r)}
              </option>
            ))}
          </select>
        </div>
      )}
      <SimScreen
        src={stream.src}
        name={`${sim.name} (${sim.runtime})`}
        platform={platform}
        framed={framed === "on"}
        zoom={zoom}
        phase={stream.error ?? runPhase(run)}
        busy={live && !stream.error}
        failed={stream.error !== null || run.info.status === "failed"}
        badge={isBuilding(run) ? "Building…" : null}
        onScale={setScale}
        imgRef={img}
      />
      <div className="pv-note" role="status" aria-live="polite">
        {note && <span>{note}</span>}
      </div>
    </>
  );
}

function ToolButton({
  icon: Icon,
  label,
  onClick,
  disabled,
  pressed,
}: {
  icon: LucideIcon;
  label: string;
  onClick: () => void;
  disabled?: boolean;
  pressed?: boolean;
}) {
  return (
    <button
      type="button"
      className="pv-tool"
      title={label}
      aria-label={label}
      aria-pressed={pressed}
      onClick={onClick}
      disabled={disabled}
    >
      <Icon size={15} aria-hidden />
    </button>
  );
}

/** The frame on screen as a PNG (the clipboard takes PNG, not JPEG). */
function lastFrameAsPng(img: HTMLImageElement | null): Promise<Blob> {
  return new Promise((resolve, reject) => {
    if (!img || !img.naturalWidth) return reject(new Error("No frame to save yet"));
    const canvas = document.createElement("canvas");
    canvas.width = img.naturalWidth;
    canvas.height = img.naturalHeight;
    canvas.getContext("2d")?.drawImage(img, 0, 0);
    canvas.toBlob((b) => (b ? resolve(b) : reject(new Error("Couldn't encode the frame"))), "image/png");
  });
}
