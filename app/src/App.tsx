// Connecting to rigd (token, offline, retry); once connected, the workspace.
// In the desktop app, a rigd that is not running is started first
// (docs/decisions/011-packaging.md).

import { lazy, Suspense, useCallback, useEffect, useRef, useState } from "react";
import { isTauri } from "@tauri-apps/api/core";
import type { FormEvent } from "react";
import { RigClient } from "./lib/rpc";
import { findConnection, forgetToken, saveToken } from "./lib/connection";
import { checkAtStartup } from "./features/desktop/updates";
import { TooltipProvider } from "./components/ui/tooltip";

// The workspace is its own chunk, fetched while the socket connects, so this
// screen paints first (docs/decisions/010-ui-overhaul.md » Bundle size).
const loadWorkspace = import("./shell/Workspace");
loadWorkspace.catch(() => {}); // a failure surfaces when it renders
const Workspace = lazy(() => loadWorkspace.then((m) => ({ default: m.Workspace })));

type Phase =
  | { kind: "connecting" }
  | { kind: "starting" }
  | { kind: "need-token"; url: string; error?: string }
  | { kind: "offline"; url: string; error: string }
  /** `lost` says why the connection ended, while the workspace stays for its shared chats. */
  | { kind: "ready"; client: RigClient; lost?: string };

/** Waits between tries to come back to a workspace that is still on screen. */
const RETRY_MS = [500, 1000, 2000, 4000, 8000, 15_000];

export function App() {
  return <TooltipProvider delayDuration={450}><AppContent /></TooltipProvider>;
}

function AppContent() {
  const [phase, setPhase] = useState<Phase>({ kind: "connecting" });
  // A shared chat has a connection of its own and shows its own state, so
  // the page around it stays when only the main connection drops.
  const chatOpen = useRef(false);
  const onChatOpen = useCallback((open: boolean) => { chatOpen.current = open; }, []);

  const adopt = useCallback((client: RigClient, url: string) => {
    client.onClose((reason) =>
      setPhase((now) => {
        if (now.kind !== "ready" || now.client !== client) return now;
        return chatOpen.current ? { ...now, lost: reason } : { kind: "offline", url, error: reason };
      }),
    );
    setPhase({ kind: "ready", client });
  }, []);

  const connect = useCallback(async (tokenOverride?: string) => {
    setPhase({ kind: "connecting" });
    let url = "";
    try {
      const found = await findConnection(() => setPhase({ kind: "starting" }));
      url = found.url;
      const token = tokenOverride ?? found.token;
      if (!token) {
        setPhase({ kind: "need-token", url });
        return;
      }
      const client = await RigClient.connect(url, token);
      if (tokenOverride) saveToken(tokenOverride);
      adopt(client, url);
    } catch (e) {
      const error = e instanceof Error ? e.message : String(e);
      if (/unauthorized/i.test(error)) {
        forgetToken();
        setPhase({ kind: "need-token", url, error: "rigd refused that token." });
      } else {
        setPhase({ kind: "offline", url, error });
      }
    }
  }, [adopt]);

  const lost = phase.kind === "ready" ? phase.lost : undefined;
  const [tryNow, setTryNow] = useState(0);
  useEffect(() => {
    if (lost === undefined) return;
    let ended = false;
    let attempt = 0;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const again = async () => {
      let url = "";
      try {
        const found = await findConnection();
        url = found.url;
        const client = await RigClient.connect(url, found.token ?? "");
        if (ended) client.close();
        else adopt(client, url);
      } catch (e) {
        if (ended) return;
        if (/unauthorized/i.test(e instanceof Error ? e.message : String(e))) {
          forgetToken();
          setPhase({ kind: "need-token", url, error: `rigd refused that token (${lost}).` });
          return;
        }
        timer = setTimeout(() => void again(), RETRY_MS[Math.min(attempt++, RETRY_MS.length - 1)]);
      }
    };
    timer = setTimeout(() => void again(), tryNow > 0 ? 0 : RETRY_MS[0]);
    return () => { ended = true; clearTimeout(timer); };
  }, [lost, tryNow, adopt]);

  useEffect(() => {
    // Packaging (decision 011): a quiet update check, desktop app only.
    checkAtStartup();
    void connect();
    // A `rig ui` link opened in a tab already showing the UI changes only
    // the fragment, which does not reload the page.
    const onHash = () => {
      if (location.hash.includes("token=")) void connect();
    };
    window.addEventListener("hashchange", onHash);
    return () => window.removeEventListener("hashchange", onHash);
  }, [connect]);

  switch (phase.kind) {
    case "connecting":
      return <Centered>Connecting to rigd…</Centered>;
    case "starting":
      return (
        <Centered>
          <h2>Starting rigd…</h2>
          <p className="muted">rig's background service runs your agents and builds.</p>
        </Centered>
      );
    case "need-token":
      return <TokenPrompt error={phase.error} onToken={(t) => void connect(t)} />;
    case "offline":
      return (
        <Centered>
          <h2>{isTauri() ? "rigd is not running" : "rigd is not reachable"}</h2>
          <p className="muted offline-error">
            {phase.url ? `${phase.url}: ` : ""}
            {phase.error}
          </p>
          <p>
            {isTauri() ? (
              <>Retry starts it again. You can also start it yourself with <code>rigd</code> in a terminal.</>
            ) : (
              <>
                Start it with <code>rigd</code> in a terminal, then retry.
              </>
            )}
          </p>
          <button onClick={() => void connect()}>Retry</button>
        </Centered>
      );
    case "ready":
      return (
        <Suspense fallback={<Centered>Connecting to rigd…</Centered>}>
          <div className="connected">
            <div className="connected-workspace"><Workspace client={phase.client} onChatOpen={onChatOpen} /></div>
            {lost !== undefined && (
              <div className="banner" role="status" aria-label="Connection">
                <span>Not connected to rigd ({lost}). Reconnecting… Shared chats keep working while their own connection is up.</span>
                <button onClick={() => setTryNow((n) => n + 1)}>Try now</button>
              </div>
            )}
          </div>
        </Suspense>
      );
  }
}

function Centered({ children }: { children: React.ReactNode }) {
  return <div className="centered">{children}</div>;
}

function TokenPrompt({ error, onToken }: { error?: string; onToken: (t: string) => void }) {
  const [token, setToken] = useState("");
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (token.trim()) onToken(token.trim());
  };
  return (
    <Centered>
      <h2>Connect to rigd</h2>
      <p>
        Run <code>rig ui</code> in a terminal to open this page signed in, or paste the
        token from <code>~/.rig/local-token</code>. On a shared hub, open your invite link
        instead.
      </p>
      {error && <p className="error">{error}</p>}
      <form onSubmit={submit} className="row">
        <input
          autoFocus
          type="password"
          placeholder="64-character token"
          value={token}
          onChange={(e) => setToken(e.target.value)}
        />
        <button type="submit">Connect</button>
      </form>
    </Centered>
  );
}
