// The bottom drawer's open state and tab, shared by the drawer and anything
// that wants to show it (the build tab's issue counts, a palette command).
// A tiny external store, so callers need no provider; remembered across
// reloads in localStorage.

import { useSyncExternalStore } from "react";

export type DrawerTab = "issues" | "build" | "app" | "audit";
export type DrawerState = { open: boolean; tab: DrawerTab };

const KEY = "rig.drawer";
const listeners = new Set<() => void>();

function load(): DrawerState {
  try {
    const saved = JSON.parse(localStorage.getItem(KEY) ?? "null") as Partial<DrawerState> | null;
    if (saved && typeof saved.open === "boolean") {
      const tab = saved.tab === "build" || saved.tab === "app" || saved.tab === "audit" ? saved.tab : "issues";
      return { open: saved.open, tab };
    }
  } catch {
    // Private mode or a bad value: the defaults.
  }
  // Closed until there is something to read: a failure opens it by itself.
  return { open: false, tab: "issues" };
}

let state: DrawerState = load();

function set(next: DrawerState) {
  if (next.open === state.open && next.tab === state.tab) return;
  state = next;
  try {
    localStorage.setItem(KEY, JSON.stringify(state));
  } catch {
    // Not remembered.
  }
  listeners.forEach((l) => l());
}

export function useDrawer(): DrawerState {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => state,
  );
}

/** Opens the drawer on `tab`. */
export function showDrawer(tab: DrawerTab) {
  set({ open: true, tab });
}

/** Ctrl+J. */
export function toggleDrawer() {
  set({ ...state, open: !state.open });
}

export function setDrawerOpen(open: boolean) {
  set({ ...state, open });
}
