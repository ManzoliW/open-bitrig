// The device frame's geometry and the pane's zoom, as plain numbers so
// they can be tested. Sizes are in image pixels until scaled to CSS pixels.

export type Platform = "ios" | "android";

/** Screen sizes used before the first frame arrives (iPhone 17, a 1080p Pixel). */
export const PLACEHOLDER_SCREEN: Record<Platform, { width: number; height: number }> = {
  ios: { width: 1206, height: 2622 },
  android: { width: 1080, height: 2400 },
};

export type Device = {
  /** The bezel's thickness around the screen. */
  bezel: number;
  /** The screen's corner radius. */
  screenRadius: number;
  /** The whole device, bezel included. */
  width: number;
  height: number;
};

/**
 * The device around a `width` × `height` screen. Bezels and corners follow
 * the screen's short side, so a landscape frame gets the same phone turned.
 * Without a frame, the device is just the screen with small corners.
 */
export function deviceGeometry(
  width: number,
  height: number,
  platform: Platform,
  framed: boolean,
): Device {
  const short = Math.max(1, Math.min(width, height));
  const bezel = framed ? short * (platform === "ios" ? 0.045 : 0.032) : 0;
  const screenRadius = framed ? short * (platform === "ios" ? 0.13 : 0.06) : short * 0.02;
  return { bezel, screenRadius, width: width + 2 * bezel, height: height + 2 * bezel };
}

export type Zoom = "fit" | "actual";

/**
 * CSS pixels per image pixel. "actual" shows one image pixel per screen
 * pixel; "fit" fills the available box, never past twice the actual size
 * (a tiny frame stays readable without turning into a blur).
 */
export function zoomScale(
  zoom: Zoom,
  device: { width: number; height: number },
  available: { width: number; height: number },
  devicePixelRatio = 1,
): number {
  const actual = 1 / (devicePixelRatio > 0 ? devicePixelRatio : 1);
  if (zoom === "actual") return actual;
  if (device.width <= 0 || device.height <= 0) return actual;
  const fit = Math.min(available.width / device.width, available.height / device.height);
  return Math.max(0, Math.min(fit, actual * 2));
}

/** Frames per second over the frames that arrived in the last `windowMs`. */
export function framesPerSecond(arrivals: number[], now: number, windowMs = 3000): number {
  const recent = arrivals.filter((t) => now - t <= windowMs);
  if (recent.length < 2) return recent.length === 1 ? 1000 / windowMs : 0;
  const span = Math.max(now - recent[0], 1);
  return (recent.length * 1000) / Math.max(span, windowMs / 3);
}

/** "5 fps", "0.5 fps": one decimal below 10. */
export function formatFps(fps: number): string {
  if (fps <= 0) return "0 fps";
  return `${fps < 10 ? Math.round(fps * 10) / 10 : Math.round(fps)} fps`;
}
