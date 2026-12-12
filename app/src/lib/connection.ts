// Where the UI finds rigd and its token.
//
// - In the desktop app, the Tauri shell reads ~/.rig/local-token and the
//   config and hands them over (`connection` command).
// - In a browser, the page was served by rigd itself (or by `npm run dev`,
//   which proxies /rpc), so the socket is on the page's own host. The token
//   arrives once in the URL fragment (`rig ui` opens /#token=...), which
//   browsers never send to servers, and is kept in localStorage.

import { invoke, isTauri } from "@tauri-apps/api/core";

const TOKEN_KEY = "rig.token";

export type Connection = { url: string; token: string | null };

export async function findConnection(): Promise<Connection> {
  if (isTauri()) {
    return invoke<Connection>("connection");
  }
  const scheme = location.protocol === "https:" ? "wss" : "ws";
  const url = `${scheme}://${location.host}/rpc`;
  const fragment = new URLSearchParams(location.hash.slice(1));
  const fromUrl = fragment.get("token");
  if (fromUrl) {
    saveToken(fromUrl);
    history.replaceState(null, "", location.pathname + location.search);
  }
  return { url, token: fromUrl ?? localStorage.getItem(TOKEN_KEY) };
}

export function saveToken(token: string) {
  localStorage.setItem(TOKEN_KEY, token.trim());
}

export function forgetToken() {
  localStorage.removeItem(TOKEN_KEY);
}
