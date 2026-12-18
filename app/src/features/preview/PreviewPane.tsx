// The right-hand pane: the screen of a run (the newest running one unless
// the user picked another), live while it runs, inside a phone frame. A
// header names the device, says whether the screen is live, and holds the
// screenshot and view buttons. An emulated iPhone Duo run shows both of its
// screens in a foldable frame instead (DuoPreview, loaded on demand).

import { Suspense, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Copy, Download, Maximize, Smartphone, ZoomIn } from "lucide-react";
import { sortedJobs, type JobState } from "../../lib/jobs";
import type { RigClient } from "../../lib/rpc";
import { DuoPreview } from "../../shell/lazy";
import { useWorkspace } from "../../shell/store";
import { keyLabel } from "../toolbar/shortcuts";
import { formatFps, type Zoom } from "./geometry";
import { RunPicker, ToolButton, useNote, useScreenshots, useStored } from "./parts";
import { chosenRun, isBuilding, platformOf, previewRuns, runPhase, type Pick } from "./runs";
import { useSimInput } from "./input";
import { SimScreen } from "./SimScreen";
import { PreviewHeader } from "./PreviewHeader";
import { useSimStream } from "./useSimStream";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "../../components/ui/tabs";
import "./preview.css";

export function PreviewPane() {
  const { client, jobs } = useWorkspace();
  const runs = previewRuns(sortedJobs(jobs));
  const [pick, setPick] = useState<Pick | null>(null);
  const run = chosenRun(runs, pick);
  const onPick = (id: string) => setPick({ id, newest: runs[0].info.id });

  // The region and its toggle keep the Preview label while it is the only
  // available view. Rename them when Files or Changes becomes functional.
  return (
    <Tabs asChild defaultValue="preview">
    <section id="preview-pane" className="preview" aria-label="Preview">
      <RightPanelTabs />
      <TabsContent value="preview" forceMount className="right-panel-content">
      {run?.info.duo ? (
        <Suspense fallback={<div className="pv-empty" />}>
          <DuoPreview key={run.info.id} client={client} run={run} runs={runs} onPick={onPick} />
        </Suspense>
      ) : run ? (
        <RunPreview key={run.info.id} client={client} run={run} runs={runs} onPick={onPick} />
      ) : (
        <EmptyPreview />
      )}
      </TabsContent>
    </section>
    </Tabs>
  );
}

function RightPanelTabs() {
  const [slot, setSlot] = useState<HTMLElement | null>(null);
  useEffect(() => setSlot(document.getElementById("preview-header-slot")), []);
  return slot ? createPortal(
    <TabsList className="right-panel-tabs" aria-label="Right panel views">
      <TabsTrigger value="preview">Preview</TabsTrigger>
      <TabsTrigger value="files" disabled aria-label="Files (coming soon)" title="Coming soon">Files</TabsTrigger>
      <TabsTrigger value="changes" disabled aria-label="Changes (coming soon)" title="Coming soon">Changes</TabsTrigger>
    </TabsList>, slot) : null;
}

function EmptyPreview() {
  return (
    <>
      <div className="pv-empty">
        <div className="pv-empty-illustration" aria-hidden="true">
          <Smartphone className="pv-empty-icon" size={25} strokeWidth={1.5} />
        </div>
        <div className="pv-empty-title">No app running</div>
        <div className="pv-empty-hint">
          Click Run in the toolbar or press <kbd>{keyLabel("R")}</kbd> to build your app and see it
          here.
        </div>
      </div>
    </>
  );
}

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
  const [note, setNote] = useNote();
  const img = useRef<HTMLImageElement>(null);
  const shots = useScreenshots(client, sim.udid, sim.name, live, () => img.current, setNote);

  const hasFrame = stream.src !== null;
  // iOS apps rig ran answer taps and keys (Android: not yet).
  const input = useSimInput(client, sim.udid, live && hasFrame && platform === "ios", setNote);
  const canShoot = live || hasFrame;
  const status = !live ? "stopped" : hasFrame ? "live" : "waiting";
  const statusText =
    status === "live" ? (stream.fps > 0 ? `Live · ${formatFps(stream.fps)}` : "Live") : status === "waiting" ? "Connecting" : "Stopped";

  return (
    <>
      <PreviewHeader>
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
            onClick={() => void shots.save()}
            disabled={!canShoot || shots.busy !== null}
          />
          <ToolButton
            icon={Copy}
            label="Copy screenshot"
            onClick={() => void shots.copy()}
            disabled={!canShoot || shots.busy !== null}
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
      </PreviewHeader>
      <RunPicker run={run} runs={runs} onPick={onPick} />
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
        input={input}
      />
      <div className="pv-note" role="status" aria-live="polite">
        {note && <span>{note}</span>}
      </div>
    </>
  );
}
