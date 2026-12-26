// One shared thread over a connection of its own. When that drops, it
// reconnects by itself and goes on after the last event it has; messages
// that were being sent are sent again under the same key, which the hub
// takes only once.

import { useCallback, useEffect, useRef, useState } from "react";
import type { ChatEventParams } from "../../proto/ChatEventParams";
import type { ChatOpenResult } from "../../proto/ChatOpenResult";
import type { ChatPresence } from "../../proto/ChatPresence";
import { findConnection } from "../../lib/connection";
import { errorText, RigClient, RpcCallError } from "../../lib/rpc";
import { applyEvents, emptyThread, type ThreadState } from "./thread";

/** `closed`: the thread is gone or not ours to see; trying again is no use. */
export type Link = "connecting" | "live" | "reconnecting" | "closed";
/** Sent to the window when this member's own sign-in changed. */
export const LOGIN_CHANGED = "rig:chat-login";
export type Outgoing = { key: string; text: string };

const RETRY_MS = [500, 1000, 2000, 4000, 8000, 15_000];
const TYPING_EVERY_MS = 3000;
const NOT_FOUND = -32002;
const UNAUTHORIZED = -32001;

/** Threads seen since the page loaded, so opening one again only fetches what is new. */
const known = new Map<string, ThreadState>();

export function useThread(id: string) {
  const [thread, setThread] = useState<ThreadState>(() => known.get(id) ?? emptyThread);
  const [info, setInfo] = useState<ChatOpenResult | null>(null);
  const [presence, setPresence] = useState<ChatPresence[]>([]);
  const [link, setLink] = useState<Link>("connecting");
  const [error, setError] = useState<string | null>(null);
  const [outbox, setOutbox] = useState<Outgoing[]>([]);
  const client = useRef<RigClient | null>(null);
  const waiting = useRef<Outgoing[]>([]);
  const flushing = useRef(false);
  const refused = useRef<(text: string) => void>(() => {});

  const flush = useCallback(async () => {
    if (flushing.current) return;
    flushing.current = true;
    try {
      while (client.current && waiting.current.length > 0) {
        const next = waiting.current[0];
        try {
          await client.current.call("chat.send", { thread: id, text: next.text, key: next.key });
        } catch (e) {
          // No answer: it goes out again once we are back.
          if (!(e instanceof RpcCallError)) return;
          setError(errorText(e));
          refused.current(next.text);
        }
        waiting.current = waiting.current.slice(1);
        setOutbox(waiting.current);
      }
    } finally {
      flushing.current = false;
    }
  }, [id]);

  useEffect(() => {
    let ended = false;
    let attempt = 0;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let current: RigClient | null = null;
    let reopen: (() => void) | null = null;
    let state = known.get(id) ?? emptyThread;

    const retry = () => {
      if (ended) return;
      setLink("reconnecting");
      setPresence([]);
      clearTimeout(timer);
      timer = setTimeout(() => void connect(), RETRY_MS[Math.min(attempt++, RETRY_MS.length - 1)]);
    };

    const connect = async () => {
      clearTimeout(timer);
      timer = undefined;
      let socket: RigClient | null = null;
      try {
        const { url, token } = await findConnection();
        socket = await RigClient.connect(url, token ?? "");
        if (ended) { socket.close(); return; }
        const here = socket;
        current = here;
        // Events may come before the answer that says where they start.
        let early: ChatEventParams[] | null = [];
        const open = async () => {
          early = [];
          const result = await here.call("chat.open", { thread: id, after_seq: state.seq });
          if (result.after_seq !== state.seq) state = emptyThread;
          setInfo(result);
          const held = early;
          early = null;
          held.forEach(take);
        };
        const take = (params: ChatEventParams) => {
          if (params.thread !== id) return;
          if (early) { early.push(params); return; }
          if (params.presence) setPresence(params.presence);
          const next = applyEvents(state, params.events);
          if (!next) { void open().catch(() => here.close()); return; }
          state = next;
          known.set(id, state);
          setThread(state);
        };
        here.on("chat.event", take);
        here.onClose(() => {
          if (current !== here) return;
          current = null;
          client.current = null;
          retry();
        });
        await open();
        if (ended) return;
        reopen = () => { if (client.current === here) void open().catch(() => {}); };
        attempt = 0;
        client.current = here;
        setThread(state);
        setLink("live");
        void flush();
      } catch (e) {
        if (ended) return;
        if (current === socket) current = null;
        socket?.close();
        if (e instanceof RpcCallError && (e.code === NOT_FOUND || e.code === UNAUTHORIZED)) {
          setLink("closed");
          return;
        }
        retry();
      }
    };

    // Back online or back on screen: do not sit out a long wait.
    const wake = () => { if (timer !== undefined && document.visibilityState === "visible") void connect(); };
    // Who may send depends on the owner's sign-in; ask again when it may have changed.
    const signedIn = () => reopen?.();
    window.addEventListener(LOGIN_CHANGED, signedIn);
    window.addEventListener("online", wake);
    document.addEventListener("visibilitychange", wake);
    void connect();
    return () => {
      ended = true;
      clearTimeout(timer);
      window.removeEventListener(LOGIN_CHANGED, signedIn);
      window.removeEventListener("online", wake);
      document.removeEventListener("visibilitychange", wake);
      client.current = null;
      current?.close();
    };
  }, [id, flush]);

  /** Runs a call and shows its error; true when it worked. */
  const run = useCallback(async (call: (client: RigClient) => Promise<unknown>) => {
    if (!client.current) return false;
    setError(null);
    try {
      await call(client.current);
      return true;
    } catch (e) {
      if (e instanceof RpcCallError) setError(errorText(e));
      return false;
    }
  }, []);

  /** `onRefused` gets the text back when the hub does not take it. */
  const send = useCallback((text: string, onRefused: (text: string) => void) => {
    setError(null);
    refused.current = onRefused;
    waiting.current = [...waiting.current, { key: crypto.randomUUID(), text }];
    setOutbox(waiting.current);
    void flush();
  }, [flush]);

  const typed = useRef(0);
  const typing = useCallback((on: boolean) => {
    if (on && Date.now() - typed.current < TYPING_EVERY_MS) return;
    if (!on && typed.current === 0) return;
    typed.current = on ? Date.now() : 0;
    client.current?.call("chat.presence", { thread: id, typing: on }).catch(() => {});
  }, [id]);

  return { thread, info, presence, link, error, outbox, run, send, typing, clearError: () => setError(null) };
}
