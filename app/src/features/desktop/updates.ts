// Desktop-app only (docs/decisions/011-packaging.md): app updates and the
// start-at-login switch, through the Tauri shell's own commands
// (app/src-tauri/src/update.rs, main.rs). In a browser every function here
// does nothing, so the UI shows neither.

import { useSyncExternalStore } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";

export type UpdateState =
  | { kind: "idle" }
  | { kind: "checking" }
  | { kind: "available"; version: string }
  | { kind: "installing"; version: string }
  /** Shown for a few seconds after a check the user asked for. */
  | { kind: "message"; text: string; error?: boolean };

type UpdateInfo = { version: string; current: string; notes: string | null };

let state: UpdateState = { kind: "idle" };
const listeners = new Set<() => void>();
let clearTimer: ReturnType<typeof setTimeout> | undefined;

function set(next: UpdateState) {
  state = next;
  clearTimeout(clearTimer);
  if (next.kind === "message") clearTimer = setTimeout(() => set({ kind: "idle" }), 6000);
  for (const l of listeners) l();
}

export function useUpdateState(): UpdateState {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => state,
  );
}

/**
 * Asks GitHub Releases for a newer app. `quiet` (the check at startup)
 * says nothing when up to date or when updates are not set up.
 */
export async function checkForUpdate(quiet: boolean): Promise<void> {
  if (!isTauri() || state.kind === "checking" || state.kind === "installing") return;
  if (!quiet) set({ kind: "checking" });
  try {
    const found = await invoke<UpdateInfo | null>("update_check");
    if (found) set({ kind: "available", version: found.version });
    else if (!quiet) set({ kind: "message", text: "rig is up to date" });
  } catch (e) {
    if (!quiet) set({ kind: "message", text: `Update check failed: ${String(e)}`, error: true });
  }
}

/** Downloads and installs the update, then the app restarts. */
export async function installUpdate(): Promise<void> {
  if (state.kind !== "available") return;
  const { version } = state;
  set({ kind: "installing", version });
  try {
    await invoke("update_install");
  } catch (e) {
    set({ kind: "message", text: `Update failed: ${String(e)}`, error: true });
  }
}

let startupChecked = false;

/** One quiet check per app start. */
export function checkAtStartup() {
  if (startupChecked || !isTauri()) return;
  startupChecked = true;
  void checkForUpdate(true);
  void setAutostart();
}

/** Whether the app opens at login; `null` outside the app or before known. */
let autostart: boolean | null = null;

export function autostartEnabled(): boolean | null {
  return autostart;
}

/** Reads (enable undefined) or sets the start-at-login switch. */
export async function setAutostart(enable?: boolean): Promise<boolean | null> {
  if (!isTauri()) return null;
  try {
    autostart = await invoke<boolean>("autostart", { enable: enable ?? null });
  } catch (e) {
    if (enable !== undefined) set({ kind: "message", text: `Start at login: ${String(e)}`, error: true });
  }
  return autostart;
}
