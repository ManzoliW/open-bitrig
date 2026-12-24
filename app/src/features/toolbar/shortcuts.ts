// Default bindings live here so dispatch and visible labels share one source.
// A future settings UI can replace these bindings without changing actions.
export const DEFAULT_SHORTCUTS = {
  palette: { key: "k", shift: false, inTerminal: true },
  newChat: { key: "n", shift: false, inTerminal: false },
  search: { key: "p", shift: false, inTerminal: false },
  sidebar: { key: "b", shift: false, inTerminal: false },
  build: { key: "b", shift: true, inTerminal: false },
  run: { key: "r", shift: false, inTerminal: false },
  stop: { key: ".", shift: false, inTerminal: false },
  fold: { key: "f", shift: true, inTerminal: false },
} as const;

export type Shortcut = keyof typeof DEFAULT_SHORTCUTS;
export type KeyLike = { key: string; ctrlKey: boolean; metaKey: boolean; altKey: boolean; shiftKey: boolean };

export function isMac(platform: string = globalThis.navigator?.platform ?? ""): boolean {
  return /mac|iphone|ipad/i.test(platform);
}

export function shortcutFor(e: KeyLike, mac: boolean, inTerminal: boolean): Shortcut | null {
  const mod = mac ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey;
  if (!mod || e.altKey) return null;
  for (const [action, binding] of Object.entries(DEFAULT_SHORTCUTS)) {
    // Cmd+B does not consume the shell's Ctrl+B (tmux/readline). On other
    // platforms Ctrl+B belongs to the terminal when it has focus.
    const allowedInTerminal = binding.inTerminal || (mac && action === "sidebar");
    if (e.key.toLowerCase() === binding.key && e.shiftKey === binding.shift && (!inTerminal || allowedInTerminal)) return action as Shortcut;
  }
  return null;
}

export function shortcutLabel(action: Shortcut, mac: boolean = isMac()): string {
  const binding = DEFAULT_SHORTCUTS[action];
  return mac ? `${binding.shift ? "⇧" : ""}⌘${binding.key.toUpperCase()}` : `Ctrl+${binding.shift ? "Shift+" : ""}${binding.key.toUpperCase()}`;
}
export function foldKeyLabel(mac: boolean = isMac()): string { return shortcutLabel("fold", mac); }
export function keyLabel(key: string, mac: boolean = isMac()): string { return mac ? `⌘${key.toUpperCase()}` : `Ctrl+${key.toUpperCase()}`; }
