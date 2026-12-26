// A simulator's screen, streamed while `live`: JPEG frames from an iOS
// simulator, PNG frames from an Android device. Each frame
// becomes a blob: URL (the previous one is revoked); the last frame stays
// when the stream stops. The stream stops when `live` turns false or the
// component using it unmounts.

import { useEffect, useRef, useState } from "react";
import { imageType } from "../../lib/frame";
import type { RigClient } from "../../lib/rpc";
import { framesPerSecond } from "./geometry";

export type SimStreamState = {
  /** blob: URL of the newest frame, or null before the first. */
  src: string | null;
  /** Frames per second over the last few seconds. */
  fps: number;
  /** When the newest frame arrived (ms, `performance.now()`), or null. */
  lastFrame: number | null;
  /** Why there is no frame (yet): an error, or null. */
  error: string | null;
};

const FPS_TICK_MS = 1000;

/** `node` is the machine the simulator is on: Android ids repeat between machines. */
export function useSimStream(client: RigClient, node: string, udid: string, live: boolean): SimStreamState {
  const [src, setSrc] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [lastFrame, setLastFrame] = useState<number | null>(null);
  const [fps, setFps] = useState(0);
  const url = useRef<string | null>(null);
  const arrivals = useRef<number[]>([]);

  useEffect(() => {
    if (!live) return;
    let stream: number | null = null;
    let off = () => {};
    let ended = false;
    const stop = (id: number) => void client.call("sim.stream.stop", { stream: id }).catch(() => {});
    setError(null);
    client.call("sim.stream.start", { node, simulator: udid }).then(
      (started) => {
        if (ended) return stop(started.stream);
        stream = started.stream;
        off = client.onFrame(started.stream, (frame) => {
          const type = imageType(frame.payload);
          const next = URL.createObjectURL(new Blob([frame.payload], { type }));
          if (url.current) URL.revokeObjectURL(url.current);
          url.current = next;
          const now = performance.now();
          arrivals.current = [...arrivals.current.filter((t) => now - t < 5000), now];
          setSrc(next);
          setLastFrame(now);
        });
      },
      (e: Error) => {
        if (!ended) setError(e.message);
      },
    );
    // The rate decays while no frames come, so it is ticked, not only
    // recomputed on arrival.
    const tick = setInterval(
      () => setFps(framesPerSecond(arrivals.current, performance.now())),
      FPS_TICK_MS,
    );
    return () => {
      ended = true;
      clearInterval(tick);
      off();
      if (stream !== null) stop(stream);
      arrivals.current = [];
      setFps(0);
    };
  }, [client, node, udid, live]);

  useEffect(
    () => () => {
      if (url.current) URL.revokeObjectURL(url.current);
    },
    [],
  );

  return { src, fps, lastFrame, error };
}
