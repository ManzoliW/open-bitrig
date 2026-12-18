// An explicit preference, independent from the currently resolved appearance.
export type Theme = "light" | "dark";
export type ThemePreference = Theme | "system";
const KEY = "rig.theme";
let volatilePreference: ThemePreference | null = null;

export function themePreference(): ThemePreference {
  if (volatilePreference !== null) return volatilePreference;
  const applied = document.documentElement.dataset.theme;
  if (applied === "light" || applied === "dark") return applied;
  try {
    const value = localStorage.getItem(KEY);
    return value === "light" || value === "dark" ? value : "system";
  } catch {
    const value = document.documentElement.dataset.theme;
    return value === "light" || value === "dark" ? value : "system";
  }
}

export function currentTheme(): Theme {
  const preference = themePreference();
  if (preference !== "system") return preference;
  return window.matchMedia?.("(prefers-color-scheme: light)").matches ? "light" : "dark";
}

export function setTheme(theme: ThemePreference) {
  if (theme === "system") delete document.documentElement.dataset.theme;
  else document.documentElement.dataset.theme = theme;
  try {
    if (theme === "system") localStorage.removeItem(KEY);
    else localStorage.setItem(KEY, theme);
    volatilePreference = null;
  } catch { volatilePreference = theme; }
}

export function toggleTheme(): Theme {
  const next = currentTheme() === "dark" ? "light" : "dark";
  setTheme(next);
  return next;
}

export function applySavedTheme() {
  if (typeof document === "undefined") return;
  const preference = themePreference();
  if (preference === "system") delete document.documentElement.dataset.theme;
  else document.documentElement.dataset.theme = preference;
}
