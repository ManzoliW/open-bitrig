// The run's screen inside a phone drawn in CSS, scaled to fit the stage
// (or at actual size, scrolling). The frame's proportions come from the
// incoming image; before the first image, a skeleton device says what the
// run is doing.

import { useLayoutEffect, useRef, useState } from "react";
import type { Ref, SyntheticEvent } from "react";
import { LoaderCircle } from "lucide-react";
import {
  deviceGeometry,
  PLACEHOLDER_SCREEN,
  zoomScale,
  type Platform,
  type Zoom,
} from "./geometry";
import type { SimInput } from "./input";

type Props = {
  /** blob: URL of the newest frame, or null. */
  src: string | null;
  /** Alt text for the screen. */
  name: string;
  platform: Platform;
  framed: boolean;
  zoom: Zoom;
  /** Shown on the skeleton before the first frame, such as "Building…". */
  phase: string;
  /** Whether the skeleton should look busy (shimmer and spinner). */
  busy: boolean;
  /** Whether the phase is a failure (shown in red). */
  failed?: boolean;
  /** A small badge over the screen, such as "Building…" over an old frame. */
  badge?: string | null;
  /** Called with the current CSS pixels per image pixel. */
  onScale?: (scale: number) => void;
  /** The <img> showing the frame, for copying it. */
  imgRef?: Ref<HTMLImageElement>;
  /** Clicks, keys and the wheel on the screen act in the app. */
  input?: SimInput | null;
};

/** Room kept around the device inside the stage, in CSS pixels. */
const MARGIN = 16;

export function SimScreen({
  src,
  name,
  platform,
  framed,
  zoom,
  phase,
  busy,
  failed,
  badge,
  onScale,
  imgRef,
  input,
}: Props) {
  const stage = useRef<HTMLDivElement>(null);
  const [box, setBox] = useState({ width: 0, height: 0 });
  const [natural, setNatural] = useState<{ width: number; height: number } | null>(null);

  useLayoutEffect(() => {
    const el = stage.current;
    if (!el) return;
    const measure = () => setBox({ width: el.clientWidth, height: el.clientHeight });
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  const screen = (src && natural) || PLACEHOLDER_SCREEN[platform];
  const device = deviceGeometry(screen.width, screen.height, platform, framed);
  const available = {
    width: Math.max(0, box.width - 2 * MARGIN),
    height: Math.max(0, box.height - 2 * MARGIN),
  };
  const scale = zoomScale(zoom, device, available, window.devicePixelRatio || 1);

  const reported = useRef<number | null>(null);
  useLayoutEffect(() => {
    if (onScale && reported.current !== scale) {
      reported.current = scale;
      onScale(scale);
    }
  });

  const landscape = screen.width > screen.height;
  const classes = [
    "pv-device",
    `pv-${platform}`,
    framed ? "pv-framed" : "pv-bare",
    landscape ? "pv-landscape" : "",
    src ? "" : "pv-skeleton",
    !src && busy ? "pv-busy" : "",
    !src && failed ? "pv-failed" : "",
  ]
    .filter(Boolean)
    .join(" ");

  const onLoad = (e: SyntheticEvent<HTMLImageElement>) => {
    const { naturalWidth: width, naturalHeight: height } = e.currentTarget;
    if (width > 0 && height > 0 && (natural?.width !== width || natural?.height !== height)) {
      setNatural({ width, height });
    }
  };

  return (
    <div ref={stage} className={`pv-stage pv-zoom-${zoom}`}>
      <div
        className={classes}
        style={{
          width: device.width * scale,
          height: device.height * scale,
          padding: device.bezel * scale,
          borderRadius: (device.screenRadius + device.bezel) * scale,
          // The island and buttons scale with the device.
          ["--pv-unit" as string]: `${Math.min(screen.width, screen.height) * scale}px`,
        }}
      >
        <div
          className={input && src ? "pv-screen pv-interactive" : "pv-screen"}
          style={{ borderRadius: device.screenRadius * scale }}
          {...(input && src
            ? {
                ...input,
                tabIndex: 0,
                role: "application",
                "aria-label": `${name}: click to tap, type to enter text`,
                title: "Click to tap · type into the focused field · scroll with the wheel",
              }
            : {})}
        >
          {src ? (
            <img ref={imgRef} src={src} alt={`${name} screen`} onLoad={onLoad} draggable={false} />
          ) : (
            <div className="pv-placeholder" role="status">
              {busy && <LoaderCircle className="pv-spin" size={18} aria-hidden />}
              <span>{phase}</span>
            </div>
          )}
          {framed && <span className="pv-camera" aria-hidden />}
        </div>
        {badge && src && (
          <span className="pv-badge" role="status">
            <LoaderCircle className="pv-spin" size={12} aria-hidden />
            {badge}
          </span>
        )}
      </div>
    </div>
  );
}
