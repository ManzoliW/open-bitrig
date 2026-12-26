// Where the UI finds rigd and its token.
//
// - In the desktop app, the Tauri shell reads ~/.rig/local-token and the
//   config and hands them over (`connection` command). When nothing answers
//   on the port it starts the rigd bundled with the app (`start_rigd`,
//   docs/decisions/011-packaging.md) and waits for it.
// - In a browser, the page was served by rigd itself (or by `npm run dev`,
//   which proxies /rpc), so the socket is on the page's own host. The token
//   arrives once in the URL fragment (`rig ui` opens /#token=...), which
//   browsers never send to servers, and is kept in localStorage.

import { invoke, isTauri } from "@tauri-apps/api/core";

const TOKEN_KEY = "rig.token";

export type Connection = { url: string; token: string | null };

/** What the Tauri shell's `connection` command returns. */
type ShellConnection = Connection & { running: boolean; log: string };

export async function findConnection(onStarting?: () => void): Promise<Connection> {
  if (isTauri()) {
    const found = await invoke<ShellConnection>("connection");
    if (found.running) return found;
    onStarting?.();
    // Resolves once rigd answers; the error names rigd's log.
    await invoke("start_rigd");
    return invoke<ShellConnection>("connection");
  }
  const url = rpcUrl();
  const fragment = new URLSearchParams(location.hash.slice(1));
  const fromUrl = fragment.get("token");
  if (fromUrl) {
    saveToken(fromUrl);
    history.replaceState(null, "", location.pathname + location.search);
  }
  return { url, token: fromUrl ?? localStorage.getItem(TOKEN_KEY) };
}

/** rigd's socket, for a page rigd served. */
export function rpcUrl(): string {
  const scheme = location.protocol === "https:" ? "wss" : "ws";
  return `${scheme}://${location.host}/rpc`;
}

export function saveToken(token: string) {
  localStorage.setItem(TOKEN_KEY, token.trim());
}

export function forgetToken() {
  localStorage.removeItem(TOKEN_KEY);
}
