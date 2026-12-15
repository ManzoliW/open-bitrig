// Choosing a project folder: the system's folder picker in the desktop app,
// a typed path in a browser (a web page cannot read local paths).

/** Whether the page runs inside the Tauri window. */
export function inDesktopApp(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

/** Opens the folder picker; the chosen folder, or null when cancelled. */
export async function pickFolder(title = "Add project"): Promise<string | null> {
  // Loaded on demand, so the browser build never fetches it.
  const { open } = await import("@tauri-apps/plugin-dialog");
  const chosen = await open({ directory: true, multiple: false, title });
  return typeof chosen === "string" ? chosen : null;
}

/** The input a browser types the path into; focused by "Add project" elsewhere. */
export const ADD_PROJECT_INPUT = "add-project-input";

/** Adds a project the best way this host allows. */
export async function addProject(openProject: (path: string) => Promise<unknown>) {
  if (inDesktopApp()) {
    const path = await pickFolder();
    if (path) await openProject(path);
    return;
  }
  document.getElementById(ADD_PROJECT_INPUT)?.focus();
}

/** Projects folded in the sidebar, by path. */
const COLLAPSED = "rig.sidebar.collapsed";

export function readCollapsed(): Set<string> {
  try {
    return new Set(parseCollapsed(localStorage.getItem(COLLAPSED)));
  } catch {
    return new Set();
  }
}

export function writeCollapsed(paths: Set<string>) {
  try {
    localStorage.setItem(COLLAPSED, JSON.stringify([...paths]));
  } catch {
    // Not remembered.
  }
}

export function parseCollapsed(text: string | null): string[] {
  if (!text) return [];
  try {
    const value: unknown = JSON.parse(text);
    return Array.isArray(value) ? value.filter((x): x is string => typeof x === "string") : [];
  } catch {
    return [];
  }
}
