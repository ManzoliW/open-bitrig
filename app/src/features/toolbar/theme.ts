// Light or dark: follows the OS until someone picks one, which is then kept
// as `data-theme` on <html> and in localStorage.

export type Theme = "light" | "dark";

const KEY = "rig.theme";

function saved(): Theme | null {
  try {
    const v = localStorage.getItem(KEY);
    return v === "light" || v === "dark" ? v : null;
  } catch {
    return null;
  }
}

export function currentTheme(): Theme {
  const set = document.documentElement.dataset.theme;
  if (set === "light" || set === "dark") return set;
  return window.matchMedia?.("(prefers-color-scheme: light)").matches ? "light" : "dark";
}

export function setTheme(theme: Theme) {
  document.documentElement.dataset.theme = theme;
  try {
    localStorage.setItem(KEY, theme);
  } catch {
    // Kept for this page only.
  }
}

export function toggleTheme(): Theme {
  const next = currentTheme() === "dark" ? "light" : "dark";
  setTheme(next);
  return next;
}

/** Applies a theme picked earlier; runs once when the app loads. */
export function applySavedTheme() {
  if (typeof document === "undefined") return;
  const theme = saved();
  if (theme) document.documentElement.dataset.theme = theme;
}
