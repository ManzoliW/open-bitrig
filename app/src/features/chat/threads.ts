// The shared threads of the hub: the one this page talks to, or the one the
// machine joined. A rigd outside of a hub refuses `chat.list`: then there is
// no list, and nothing of shared chat is shown.

import { useCallback, useEffect, useState } from "react";
import type { ChatProvider } from "../../proto/ChatProvider";
import type { ChatThread } from "../../proto/ChatThread";
import { RpcCallError, type RigClient } from "../../lib/rpc";

const REFRESH_MS = 10_000;
const METHOD_NOT_FOUND = -32601;

export type SharedThreads = {
  /** Null when there is no shared chat here. */
  threads: ChatThread[] | null;
  refreshThreads: () => Promise<void>;
  /** The agent whose sign-in dialog is open. */
  signingIn: ChatProvider | null;
  signIn: (provider: ChatProvider | null) => void;
};

/** `orgRevision` changes when the machine joins or leaves a hub, among others. */
export function useSharedThreads(client: RigClient, orgRevision: number): SharedThreads {
  const [threads, setThreads] = useState<ChatThread[] | null>(null);
  const [none, setNone] = useState(false);
  const [signingIn, signIn] = useState<ChatProvider | null>(null);
  const refreshThreads = useCallback(async () => {
    try {
      const list = await client.call("chat.list", null);
      setNone(!Array.isArray(list));
      if (Array.isArray(list)) setThreads(list);
    } catch (e) {
      // Anything else passes, such as a joined machine that is offline.
      if (!(e instanceof RpcCallError) || e.code !== METHOD_NOT_FOUND) return;
      setNone(true);
      setThreads(null);
    }
  }, [client]);
  useEffect(() => { void refreshThreads(); }, [refreshThreads, orgRevision]);
  useEffect(() => {
    if (none) return;
    const timer = setInterval(() => void refreshThreads(), REFRESH_MS);
    return () => clearInterval(timer);
  }, [none, refreshThreads]);
  return { threads, refreshThreads, signingIn, signIn };
}
