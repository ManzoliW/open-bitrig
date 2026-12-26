// The preview of an emulated iPhone Duo run (docs/decisions/012-duo-emulation.md):
// both simulators stream at once, and a foldable frame shows the one the
// posture puts the app on. Closed (or a tent): the cover display, from the
// small iPhone. Open tall: the inner display, from the iPad mini, with the
// fold down its middle. Partially folded: the inner display as a book, each
// half turned 30°. Folding and unfolding turn the halves over ~600 ms
// (none with reduced motion). The frame and the fold are drawn here in
// CSS, after mbdev3/react-mockframe's IPhoneDuo (MIT): its poses and its
// shaded 3D halves; no code of it is copied.

import { useEffect, useLayoutEffect, useReducer, useRef, useState } from "react";
import { Copy, Download, FoldHorizontal, UnfoldHorizontal } from "lucide-react";
import type { JobState } from "../../lib/jobs";
import type { RigClient } from "../../lib/rpc";
import type { Simulator } from "../../proto/Simulator";
import { PreviewHeader } from "./PreviewHeader";
import {
  displaySpec,
  emulatedNote,
  FOLD_MS,
  frameAt,
  halfTilt,
  hingeAt,
  hingeDeg,
  INITIAL,
  POSTURES,
  reduce,
  visibleDisplay,
  type DisplayId,
  type PostureId,
} from "./duo";
import { onFoldRequest } from "./duoEvents";
import { formatFps } from "./geometry";
import { RunPicker, ToolButton, useNote, useScreenshots } from "./parts";
import { containedRect, relativePoint, screenProps, useSimInput, type Locate, type SimInput } from "./input";
import { isBuilding, runPhase } from "./runs";
import { useSimStream, type SimStreamState } from "./useSimStream";
import "./duo.css";

const FOLD_KEYS = /mac|iphone|ipad/i.test(globalThis.navigator?.platform ?? "") ? "⇧⌘F" : "Ctrl+Shift+F";

function useReducedMotion(): boolean {
  const query = "(prefers-reduced-motion: reduce)";
  const [reduced, setReduced] = useState(() => globalThis.matchMedia?.(query).matches ?? false);
  useEffect(() => {
    const list = globalThis.matchMedia?.(query);
    if (!list) return;
    const change = () => setReduced(list.matches);
    list.addEventListener("change", change);
    return () => list.removeEventListener("change", change);
  }, []);
  return reduced;
}

/** The hinge's angle on screen, moving to `target` over FOLD_MS. */
function useHinge(target: number, reduced: boolean): number {
  const [angle, setAngle] = useState(target);
  const current = useRef(target);
  useEffect(() => {
    const from = current.current;
    if (from === target) return;
    if (reduced) {
      current.current = target;
      setAngle(target);
      return;
    }
    const start = performance.now();
    let frame = 0;
    const step = (now: number) => {
      const next = hingeAt(from, target, now - start, FOLD_MS, false);
      current.current = next;
      setAngle(next);
      if (next !== target) frame = requestAnimationFrame(step);
    };
    frame = requestAnimationFrame(step);
    return () => cancelAnimationFrame(frame);
  }, [target, reduced]);
  return angle;
}

export function DuoPreview({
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
  const duo = run.info.duo!;
  const live = run.info.status === "running";
  const streams: Record<DisplayId, SimStreamState> = {
    cover: useSimStream(client, run.info.node, duo.cover.udid, live),
    inner: useSimStream(client, run.info.node, duo.inner.udid, live),
  };
  const sims: Record<DisplayId, Simulator> = { cover: duo.cover, inner: duo.inner };
  const [state, dispatch] = useReducer(reduce, INITIAL);
  const reduced = useReducedMotion();
  const angle = useHinge(hingeDeg(state.posture), reduced);
  useEffect(() => onFoldRequest(() => dispatch({ type: "toggle" })), []);

  const visible = visibleDisplay(state.posture);
  const sim = sims[visible];
  const stream = streams[visible];
  const [note, setNote] = useNote();
  const imgs = useRef<Record<DisplayId, HTMLImageElement | null>>({ cover: null, inner: null });
  const shots = useScreenshots(
    client,
    run.info.node,
    sim.udid,
    `iPhone-Duo-${visible}-${sim.name}`,
    live,
    () => imgs.current[visible],
    setNote,
  );

  const hasFrame = stream.src !== null;
  // Clicks reach the display shown once it lies flat (closed, open tall or
  // tent); a turning or partly folded book has no flat screen to map.
  const flat = frameAt(angle, state.posture) === visible && (visible === "cover" || halfTilt(angle) < 1);
  const locate: Locate = (e) => {
    const img = imgs.current[visible];
    if (!img) return null;
    // The image box spans the whole display (both halves when open); the
    // stand-in's screen is letterboxed inside it.
    const screen = containedRect(img.getBoundingClientRect(), img.naturalWidth, img.naturalHeight);
    return relativePoint(screen, e.clientX, e.clientY);
  };
  const input = useSimInput(client, run.info.node, sim.udid, live && hasFrame && flat, setNote, locate);
  const canShoot = live || hasFrame;
  const status = !live ? "stopped" : hasFrame ? "live" : "waiting";
  const statusText =
    status === "live" ? (stream.fps > 0 ? `Live · ${formatFps(stream.fps)}` : "Live") : status === "waiting" ? "Connecting" : "Stopped";
  const open = visible === "inner";
  const foldLabel = open ? "Fold iPhone Duo" : "Unfold iPhone Duo";

  return (
    <>
      <PreviewHeader>
        <div className="pv-title">
          <div className="pv-device-name" title={`${duo.cover.name} and ${duo.inner.name}`}>
            iPhone Duo <span className="pv-duo-tag">emulated</span>
          </div>
          <div className="pv-subline">
            <span className={`pv-live pv-live-${status}`}>
              <span className="pv-dot" aria-hidden />
              {statusText}
            </span>
            <span className="pv-runtime">
              {visible === "cover" ? "Cover display" : "Inner display"} · {sim.name}
            </span>
          </div>
        </div>
        <div className="pv-tools" role="toolbar" aria-label="Preview tools">
          <ToolButton
            icon={open ? FoldHorizontal : UnfoldHorizontal}
            label={`${foldLabel} (${FOLD_KEYS})`}
            onClick={() => dispatch({ type: "toggle" })}
          />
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
        </div>
      </PreviewHeader>
      <RunPicker run={run} runs={runs} onPick={onPick} />
      <div className="pv-duo-bar">
        <select
          aria-label="Posture"
          value={state.posture}
          onChange={(e) => dispatch({ type: "set", posture: e.target.value as PostureId })}
        >
          {POSTURES.map((p) => (
            <option key={p.id} value={p.id}>
              {p.name}
            </option>
          ))}
        </select>
        <span className="pv-duo-note" title="Hinge events, ReservedRegion, ArrangementView and side toolbars need a real iPhone Duo simulator (Xcode 27.1 on Apple silicon)">
          {emulatedNote(duo.cover.name, duo.inner.name)}
        </span>
      </div>
      <DuoStage
        angle={angle}
        posture={state.posture}
        streams={streams}
        sims={sims}
        phase={stream.error ?? runPhase(run)}
        busy={live && !stream.error}
        failed={stream.error !== null || run.info.status === "failed"}
        badge={isBuilding(run) ? "Building…" : null}
        imgRef={(display, img) => {
          imgs.current[display] = img;
        }}
        input={input}
      />
      <div className="pv-note" role="status" aria-live="polite">
        {note && <span>{note}</span>}
      </div>
    </>
  );
}

/** Room kept around the device inside the stage, in CSS pixels. */
const MARGIN = 16;
/** The bezel, as a share of the display's short side. */
const BEZEL = 0.04;

function DuoStage({
  angle,
  posture,
  streams,
  sims,
  phase,
  busy,
  failed,
  badge,
  imgRef,
  input,
}: {
  angle: number;
  posture: PostureId;
  streams: Record<DisplayId, SimStreamState>;
  sims: Record<DisplayId, Simulator>;
  phase: string;
  busy: boolean;
  failed: boolean;
  badge: string | null;
  imgRef: (display: DisplayId, img: HTMLImageElement | null) => void;
  input: SimInput | null;
}) {
  const stage = useRef<HTMLDivElement>(null);
  const [box, setBox] = useState({ width: 0, height: 0 });
  useLayoutEffect(() => {
    const el = stage.current;
    if (!el) return;
    const measure = () => setBox({ width: el.clientWidth, height: el.clientHeight });
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  const drawn = frameAt(angle, posture);
  const spec = displaySpec(drawn);
  const bezel = Math.min(spec.width_pt, spec.height_pt) * BEZEL;
  const device = { width: spec.width_pt + 2 * bezel, height: spec.height_pt + 2 * bezel };
  const scale = Math.max(
    0,
    Math.min((box.width - 2 * MARGIN) / device.width, (box.height - 2 * MARGIN) / device.height, 1.5),
  );
  const tilt = drawn === "inner" ? halfTilt(angle) : 0;
  const src = streams[drawn].src;
  const name = `${sims[drawn].name} (${drawn} display)`;
  // The open book draws a bezel on each half, so the halves can turn.
  const book = drawn === "inner" && src !== null;

  const screen = (half: "left" | "right" | null) => (
    <ScreenImage
      src={src}
      alt={half === "right" ? "" : `${name} screen`}
      half={half}
      phase={phase}
      busy={busy}
      imgRef={half === "right" ? undefined : (img) => imgRef(drawn, img)}
    />
  );

  return (
    <div ref={stage} className="pv-stage pv-duo-stage" data-display={drawn} data-posture={posture}>
      <div
        className={[
          "pv-duo-device",
          `pv-duo-${drawn}`,
          posture === "tent" ? "pv-duo-tent" : "",
          book ? "pv-duo-open" : "",
          src ? "" : "pv-skeleton",
          !src && busy ? "pv-busy" : "",
          !src && failed ? "pv-failed" : "",
          input && src ? "pv-interactive" : "",
        ]
          .filter(Boolean)
          .join(" ")}
        style={{
          width: device.width * scale,
          height: device.height * scale,
          padding: book ? 0 : bezel * scale,
          ["--pv-duo-bezel" as string]: `${bezel * scale}px`,
          borderRadius: (spec.corner_radius_pt + bezel) * scale,
          ["--pv-duo-radius" as string]: `${spec.corner_radius_pt * scale}px`,
          ["--pv-duo-tilt" as string]: `${tilt}deg`,
          ["--pv-duo-shade" as string]: String(Math.min(0.55, tilt / 120)),
        }}
        {...(input && src ? screenProps(input, name) : {})}
      >
        {drawn === "cover" || !src ? (
          <div className="pv-duo-screen">
            {screen(null)}
            {drawn === "inner" && <span className="pv-duo-hinge" aria-hidden />}
          </div>
        ) : (
          <div className="pv-duo-book">
            <div className="pv-duo-half pv-duo-left">
              <div className="pv-duo-glass">{screen("left")}</div>
            </div>
            <div className="pv-duo-half pv-duo-right">
              <div className="pv-duo-glass">{screen("right")}</div>
            </div>
            {tilt < 1 && <span className="pv-duo-hinge" aria-hidden />}
          </div>
        )}
        {badge && src && (
          <span className="pv-badge" role="status">
            {badge}
          </span>
        )}
        {posture === "tent" && <span className="pv-duo-posture">Tent</span>}
      </div>
    </div>
  );
}

/** One display's stream, letterboxed (object-fit: contain), or a placeholder. */
function ScreenImage({
  src,
  alt,
  half,
  phase,
  busy,
  imgRef,
}: {
  src: string | null;
  alt: string;
  half: "left" | "right" | null;
  phase: string;
  busy: boolean;
  imgRef?: (img: HTMLImageElement | null) => void;
}) {
  if (!src) {
    return (
      <div className="pv-placeholder" role="status">
        {busy && <span className="pv-duo-spinner" aria-hidden />}
        <span>{phase}</span>
      </div>
    );
  }
  return (
    <div className={half ? "pv-duo-whole" : "pv-duo-fill"}>
      <img ref={imgRef} src={src} alt={alt} aria-hidden={alt === "" || undefined} draggable={false} />
    </div>
  );
}
