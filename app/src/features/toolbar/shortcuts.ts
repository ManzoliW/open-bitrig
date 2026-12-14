// Global shortcuts: Ctrl+R run, Ctrl+B build, Ctrl+. stop, Ctrl+K palette
// (Cmd on macOS). Inside a terminal only the palette key is taken, so
// shells keep Ctrl+R (history search) and Ctrl+B.

export type Shortcut = "run" | "build" | "stop" | "palette";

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
  if (!mod || e.altKey || e.shiftKey) return null;
  const key = e.key.toLowerCase();
  if (key === "k") return "palette";
  if (inTerminal) return null;
  if (key === "r") return "run";
  if (key === "b") return "build";
  if (key === ".") return "stop";
  return null;
}

/** "Ctrl+R" or "⌘R", for menus and tooltips. */
export function keyLabel(key: string, mac: boolean = isMac()): string {
  return mac ? `⌘${key.toUpperCase()}` : `Ctrl+${key.toUpperCase()}`;
}
