// Pieces the single-device preview and the iPhone Duo preview share: the
// header's tool buttons, remembered view settings, and screenshots.

import { useEffect, useState } from "react";
import type { LucideIcon } from "lucide-react";
import type { JobState } from "../../lib/jobs";
import type { RigClient } from "../../lib/rpc";
import { runLabel } from "./runs";
import { IconTooltip } from "../../components/ui/icon-tooltip";

// View settings are a per-viewer convenience: kept in localStorage when it
// works, defaults otherwise.
export function useStored<T extends string>(key: string, initial: T, allowed: readonly T[]) {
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

/** A short-lived message ("Screenshot copied"), cleared after a moment. */
export function useNote() {
  const [note, setNote] = useState<string | null>(null);
  useEffect(() => {
    if (!note) return;
    const timer = setTimeout(() => setNote(null), NOTE_MS);
    return () => clearTimeout(timer);
  }, [note]);
  return [note, setNote] as const;
}

export function ToolButton({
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
    <IconTooltip label={label} disabled={disabled}><button
      type="button"
      className="pv-tool"
      aria-label={label}
      aria-pressed={pressed}
      onClick={onClick}
      disabled={disabled}
    >
      <Icon size={15} aria-hidden />
    </button></IconTooltip>
  );
}

/** The frame on screen as a PNG (the clipboard takes PNG, not JPEG). */
export function lastFrameAsPng(img: HTMLImageElement | null): Promise<Blob> {
  return new Promise((resolve, reject) => {
    if (!img || !img.naturalWidth) return reject(new Error("No frame to save yet"));
    const canvas = document.createElement("canvas");
    canvas.width = img.naturalWidth;
    canvas.height = img.naturalHeight;
    canvas.getContext("2d")?.drawImage(img, 0, 0);
    canvas.toBlob((b) => (b ? resolve(b) : reject(new Error("Couldn't encode the frame"))), "image/png");
  });
}

/**
 * Save and Copy for one simulator's screen: a fresh PNG from the simulator
 * while the run is live, else the last frame shown in `img`.
 */
export function useScreenshots(
  client: RigClient,
  node: string,
  udid: string,
  fileName: string,
  live: boolean,
  img: () => HTMLImageElement | null,
  setNote: (note: string) => void,
) {
  const [busy, setBusy] = useState<"save" | "copy" | null>(null);

  const screenshot = async (): Promise<Blob> => {
    if (live) {
      const shot = await client.call("sim.screenshot", { node, simulator: udid });
      const bytes = Uint8Array.from(atob(shot.png), (c) => c.charCodeAt(0));
      return new Blob([bytes], { type: "image/png" });
    }
    return lastFrameAsPng(img());
  };

  const save = async () => {
    setBusy("save");
    try {
      const blob = await screenshot();
      const href = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = href;
      a.download = `${fileName.replace(/[^\w.-]+/g, "-")}.png`;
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

  return { busy, save, copy };
}

/** Which run to show, when there are several. */
export function RunPicker({ run, runs, onPick }: { run: JobState; runs: JobState[]; onPick: (id: string) => void }) {
  if (runs.length < 2) return null;
  return (
    <div className="pv-picker">
      <select aria-label="Run to show" value={run.info.id} onChange={(e) => onPick(e.target.value)}>
        {runs.map((r) => (
          <option key={r.info.id} value={r.info.id}>
            {runLabel(r)}
          </option>
        ))}
      </select>
    </div>
  );
}
