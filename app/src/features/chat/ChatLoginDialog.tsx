// A member's own sign-in to the hub's agents (decision 027): an API key,
// which goes one way only, or the CLI's own sign-in in a terminal. This page
// never sees a subscription's login. It has a connection of its own: closing
// it ends a sign-in that was not finished.

import { useCallback, useEffect, useRef, useState, type FormEvent } from "react";
import { X } from "lucide-react";
import { Button } from "../../components/ui/button";
import { IconTooltip } from "../../components/ui/icon-tooltip";
import { Input } from "../../components/ui/input";
import { NativeSelect, NativeSelectOption } from "../../components/ui/native-select";
import { findConnection } from "../../lib/connection";
import { errorText, RigClient } from "../../lib/rpc";
import type { ChatLogin } from "../../proto/ChatLogin";
import type { ChatLoginState } from "../../proto/ChatLoginState";
import type { ChatProvider } from "../../proto/ChatProvider";
import { LoginTerminal } from "./LoginTerminal";
import { providerNames } from "./providers";
import { LOGIN_CHANGED } from "./useThread";
import "../projects/project-dialog.css";
import "./chat-login.css";

const keyNames: Record<ChatProvider, string> = { codex: "OpenAI API key", claude: "Anthropic API key" };
const stateText: Record<ChatLogin, string> = {
  none: "Not signed in.",
  api_key: "Signed in with an API key. Everyone who can write in your chats can use it there.",
  subscription: "Signed in with your personal subscription. Only you can send messages in your chats.",
};

export function ChatLoginDialog({ provider: first, onClose }: { provider: ChatProvider; onClose: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [client, setClient] = useState<RigClient | null>(null);
  const [attempt, setAttempt] = useState(0);
  const [provider, setProvider] = useState(first);
  const [states, setStates] = useState<ChatLoginState[] | null>(null);
  const [key, setKey] = useState("");
  const [busy, setBusy] = useState(false);
  /** The CLI's sign-in: running, or over with its last words still shown. */
  const [terminal, setTerminal] = useState<"running" | "over" | null>(null);
  const [error, setError] = useState("");
  useEffect(() => { const element = dialog.current; element?.showModal(); return () => element?.close(); }, []);

  useEffect(() => {
    let ended = false;
    let mine: RigClient | null = null;
    const lost = () => {
      if (ended) return;
      setClient(null);
      setTerminal(null);
      setError("The connection to the hub was lost.");
    };
    void (async () => {
      try {
        const { url, token } = await findConnection();
        mine = await RigClient.connect(url, token ?? "");
        if (ended) { mine.close(); return; }
        mine.onClose(lost);
        setStates(await mine.call("chat.login.list", null));
        if (!ended) setClient(mine);
      } catch (e) {
        if (!ended) setError(errorText(e));
      }
    })();
    return () => { ended = true; mine?.close(); };
  }, [attempt]);

  const changed = useCallback(async (from: RigClient) => {
    window.dispatchEvent(new Event(LOGIN_CHANGED));
    setStates(await from.call("chat.login.list", null));
  }, []);
  const attemptTo = async (work: (client: RigClient) => Promise<unknown>) => {
    if (!client || busy) return;
    setBusy(true);
    setError("");
    try {
      await work(client);
      await changed(client);
    } catch (e) {
      setError(errorText(e));
    }
    setBusy(false);
  };
  const saveKey = (event: FormEvent) => {
    event.preventDefault();
    const value = key.trim();
    if (!value) return;
    setKey("");
    void attemptTo((to) => to.call("chat.login.key", { provider, key: value }));
  };

  const state = states?.find((one) => one.provider === provider);
  const name = providerNames[provider];
  const running = terminal === "running";
  const blocked = !client || busy || running;

  return (
    <dialog
      ref={dialog}
      className={`project-dialog chat-login${terminal ? " chat-login-wide" : ""}`}
      aria-labelledby="chat-login-title"
      // Escape belongs to the CLI while it runs.
      onCancel={(event) => { event.preventDefault(); if (!running) onClose(); }}
    >
      <div className="project-dialog-header">
        <div>
          <h2 id="chat-login-title">Your agent sign-ins</h2>
          <p>Shared chats you start run on these. They are kept on the hub, for you alone.</p>
        </div>
        <IconTooltip label="Close"><Button variant="ghost" size="icon-sm" type="button" onClick={onClose} aria-label="Close"><X aria-hidden="true" /></Button></IconTooltip>
      </div>
      <div className="chat-login-body">
        <label htmlFor="chat-login-provider">Agent</label>
        <NativeSelect id="chat-login-provider" value={provider} disabled={busy || running} onChange={(event) => { setProvider(event.target.value as ChatProvider); setKey(""); setTerminal(null); setError(""); }}>
          {(Object.keys(providerNames) as ChatProvider[]).map((id) => <NativeSelectOption key={id} value={id}>{providerNames[id]}</NativeSelectOption>)}
        </NativeSelect>
        <div className="chat-login-state">
          <p role="status" aria-label="Sign-in state">{!state ? (error ? "Unknown." : "Loading…") : !state.installed ? `${name} is not installed on the hub.` : stateText[state.login]}</p>
          {state && state.login !== "none" && <Button variant="outline" size="sm" type="button" disabled={blocked} onClick={() => void attemptTo((to) => to.call("chat.login.clear", { provider }))}>Sign out</Button>}
        </div>
        {error && <p className="project-dialog-error" role="alert">{error}</p>}
        {!client && error && <div><Button variant="outline" size="sm" type="button" onClick={() => { setError(""); setAttempt((n) => n + 1); }}>Try again</Button></div>}
        {state?.installed && !terminal && (
          <>
            <form onSubmit={saveKey}>
              <label htmlFor="chat-login-key">{keyNames[provider]}</label>
              <div className="chat-login-key">
                <Input id="chat-login-key" type="password" autoComplete="off" spellCheck={false} value={key} disabled={blocked} onChange={(event) => setKey(event.target.value)} />
                <Button size="sm" type="submit" disabled={blocked || !key.trim()}>Save key</Button>
              </div>
              <p className="project-dialog-note">It is never shown again. To change it, save another one.</p>
            </form>
            <div>
              <Button variant="outline" size="sm" type="button" disabled={blocked} onClick={() => { setError(""); setTerminal("running"); }}>Sign in with {name} itself</Button>
              <p className="project-dialog-note">Opens the CLI's own sign-in on the hub, for a personal subscription.</p>
            </div>
          </>
        )}
        {terminal && client && (
          <>
            <LoginTerminal
              key={provider}
              client={client}
              provider={provider}
              onDone={(login) => {
                setTerminal(login === "none" ? "over" : null);
                if (login === "none") setError("The sign-in did not finish.");
                void changed(client).catch(() => {});
              }}
              onFailed={(message) => { setTerminal(null); setError(message); }}
            />
            <div className="project-dialog-actions">
              {running
                ? <Button variant="outline" size="sm" type="button" onClick={() => void client.call("chat.login.cancel", null).catch((e: unknown) => setError(errorText(e)))}>Cancel sign-in</Button>
                : <Button variant="outline" size="sm" type="button" onClick={() => { setTerminal(null); setError(""); }}>Back</Button>}
            </div>
          </>
        )}
      </div>
    </dialog>
  );
}
