// Desktop notifications for agents that need the user: the notification
// plugin in the Tauri app, the Web Notification API in a browser. Whether
// to send them at all is the user's choice, kept in localStorage.
//
// Permission is only ever asked for from a click (`requestPermission`),
// never on load: browsers ignore or penalise prompts nobody asked for.

import { useSyncExternalStore } from "react";
import { isTauri } from "@tauri-apps/api/core";
import * as plugin from "@tauri-apps/plugin-notification";

const ENABLED_KEY = "rig.notifications";
const PROMPT_KEY = "rig.notifications.prompt";

export type Permission = "granted" | "denied" | "default" | "unsupported";

const listeners = new Set<() => void>();
const emit = () => listeners.forEach((l) => l());
const subscribe = (l: () => void) => {
  listeners.add(l);
  return () => listeners.delete(l);
};

function read(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

function write(key: string, value: string | null) {
  try {
    if (value === null) localStorage.removeItem(key);
    else localStorage.setItem(key, value);
  } catch {
    // Private mode: the choice lasts until the page closes.
  }
  emit();
}

/** On unless the user turned them off. */
export function notificationsEnabled(): boolean {
  return read(ENABLED_KEY) !== "off";
}

export function setNotificationsEnabled(on: boolean) {
  write(ENABLED_KEY, on ? null : "off");
}

export function useNotificationsEnabled(): boolean {
  return useSyncExternalStore(subscribe, notificationsEnabled);
}

/** The user dismissed the status bar's "turn on notifications" offer. */
export function promptDismissed(): boolean {
  return read(PROMPT_KEY) === "dismissed";
}

export function dismissPrompt() {
  write(PROMPT_KEY, "dismissed");
}

export function usePromptDismissed(): boolean {
  return useSyncExternalStore(subscribe, promptDismissed);
}

// The Tauri plugin answers asynchronously; keep its last answer here so
// rendering can read it synchronously.
let tauriPermission: Permission = "default";

function browserPermission(): Permission {
  return typeof Notification === "undefined" ? "unsupported" : Notification.permission;
}

export function currentPermission(): Permission {
  return isTauri() ? tauriPermission : browserPermission();
}

export function usePermission(): Permission {
  return useSyncExternalStore(subscribe, currentPermission);
}

/** Learns the Tauri app's permission (a browser's is known at once). */
export async function checkPermission(): Promise<Permission> {
  if (isTauri()) {
    try {
      tauriPermission = (await plugin.isPermissionGranted()) ? "granted" : "default";
    } catch {
      tauriPermission = "unsupported";
    }
    emit();
  }
  return currentPermission();
}

/** Asks the user; call only from a click or key press. */
export async function requestPermission(): Promise<Permission> {
  try {
    if (isTauri()) {
      const answer = await plugin.requestPermission();
      tauriPermission = answer === "granted" ? "granted" : answer === "denied" ? "denied" : "default";
    } else if (typeof Notification !== "undefined") {
      await Notification.requestPermission();
    }
  } catch {
    // Treated as not granted below.
  }
  emit();
  return currentPermission();
}

/**
 * Shows a notification. `onClick` runs when the user clicks it, where the
 * platform reports that (browsers do; the Tauri plugin does not on desktop,
 * where the click just brings the app forward). `tag` replaces an earlier
 * notification with the same tag instead of stacking.
 */
export async function showNotification(
  title: string,
  body: string,
  tag: string,
  onClick: () => void,
): Promise<void> {
  if (currentPermission() !== "granted") return;
  try {
    if (isTauri()) {
      plugin.sendNotification({ title, body });
      return;
    }
    const note = new Notification(title, { body, tag });
    note.onclick = () => {
      window.focus();
      onClick();
      note.close();
    };
  } catch {
    // A notification that cannot be shown is not worth an error banner.
  }
}
