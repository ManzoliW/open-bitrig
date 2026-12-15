// Global shortcuts: Ctrl+R run, Ctrl+B build, Ctrl+. stop, Ctrl+K palette
// (Cmd on macOS). Inside a terminal only the palette key is taken, so
// shells keep Ctrl+R (history search) and Ctrl+B. Ctrl+Shift+F folds or
// unfolds an emulated iPhone Duo (Ctrl+F alone is the log's search).

export type Shortcut = "run" | "build" | "stop" | "palette" | "fold";

export type KeyLike = {
  key: string;
  ctrlKey: boolean;
  metaKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
};

export function isMac(platform: string = globalThis.navigator?.platform ?? ""): boolean {
  return /mac|iphone|ipad/i.test(platform);
}

export function shortcutFor(e: KeyLike, mac: boolean, inTerminal: boolean): Shortcut | null {
  const mod = mac ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey;
  if (mod && e.shiftKey && !e.altKey && !inTerminal && e.key.toLowerCase() === "f") return "fold";
  if (!mod || e.altKey || e.shiftKey) return null;
  const key = e.key.toLowerCase();
  if (key === "k") return "palette";
  if (inTerminal) return null;
  if (key === "r") return "run";
  if (key === "b") return "build";
  if (key === ".") return "stop";
  return null;
}

/** "Ctrl+Shift+F" or "⇧⌘F": fold or unfold the emulated iPhone Duo. */
export function foldKeyLabel(mac: boolean = isMac()): string {
  return mac ? "⇧⌘F" : "Ctrl+Shift+F";
}

/** "Ctrl+R" or "⌘R", for menus and tooltips. */
export function keyLabel(key: string, mac: boolean = isMac()): string {
  return mac ? `⌘${key.toUpperCase()}` : `Ctrl+${key.toUpperCase()}`;
}
