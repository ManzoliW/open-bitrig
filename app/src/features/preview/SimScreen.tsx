// A simulator's screen, streamed while `live`: JPEG frames from an iOS
// simulator on the Mac, PNG frames from an Android device here. The last
// frame stays when it stops.

import { useEffect, useRef, useState } from "react";
import { imageType } from "../../lib/frame";
import type { RigClient } from "../../lib/rpc";

type Props = {
  client: RigClient;
  /** UDID of the simulator to show. */
  udid: string;
  name: string;
  live: boolean;
};

export function SimScreen({ client, udid, name, live }: Props) {
  const [src, setSrc] = useState<string | null>(null);
  const [note, setNote] = useState("Connecting…");
  const [saving, setSaving] = useState(false);
  const url = useRef<string | null>(null);

  useEffect(() => {
    if (!live) return;
    let stream: number | null = null;
    let off = () => {};
    let ended = false;
    const stop = (id: number) => void client.call("sim.stream.stop", { stream: id }).catch(() => {});
    client.call("sim.stream.start", { simulator: udid }).then(
      (started) => {
        if (ended) return stop(started.stream);
        stream = started.stream;
        setNote(
          started.simulator.platform === "android"
            ? "Waiting for the emulator…"
            : "Waiting for the simulator…",
        );
        off = client.onFrame(started.stream, (frame) => {
          const type = imageType(frame.payload);
          const next = URL.createObjectURL(new Blob([frame.payload], { type }));
          if (url.current) URL.revokeObjectURL(url.current);
          url.current = next;
          setSrc(next);
        });
      },
      (e: Error) => setNote(e.message),
    );
    return () => {
      ended = true;
      off();
      if (stream !== null) stop(stream);
    };
  }, [client, udid, live]);

  useEffect(
    () => () => {
      if (url.current) URL.revokeObjectURL(url.current);
    },
    [],
  );

  const save = async () => {
    setSaving(true);
    try {
      const shot = await client.call("sim.screenshot", { simulator: udid });
      const a = document.createElement("a");
      a.href = `data:image/png;base64,${shot.png}`;
      a.download = `${shot.simulator.name.replace(/[^\w.-]+/g, "-")}.png`;
      a.click();
    } catch (e) {
      setNote((e as Error).message);
    } finally {
      setSaving(false);
    }
  };

  return (
    <figure className="sim-screen">
      {src ? <img src={src} alt={`${name} screen`} /> : <div className="sim-empty muted">{note}</div>}
      <figcaption>
        <span className="muted small">
          {name}
          {!live && src && " · stopped"}
        </span>
        <button className="link" onClick={() => void save()} disabled={saving || !live}>
          {saving ? "Saving…" : "Save PNG"}
        </button>
      </figcaption>
    </figure>
  );
}
