// The shared threads of the hub this page talks to, for the sidebar and the
// tabs. A rigd that is not a hub does not know `chat.list`: then there is no
// list, and nothing of shared chat is shown.

import { useCallback, useEffect, useState } from "react";
import type { ChatThread } from "../../proto/ChatThread";
import type { RigClient } from "../../lib/rpc";

const REFRESH_MS = 10_000;

export type SharedThreads = {
  /** Null when this rigd has no shared chat. */
  threads: ChatThread[] | null;
  refreshThreads: () => Promise<void>;
};

export function useSharedThreads(client: RigClient): SharedThreads {
  const [threads, setThreads] = useState<ChatThread[] | null>(null);
  const refreshThreads = useCallback(async () => {
    const list = await client.call("chat.list", null).catch(() => null);
    if (Array.isArray(list)) setThreads(list);
  }, [client]);
  useEffect(() => { void refreshThreads(); }, [refreshThreads]);
  const available = threads !== null;
  useEffect(() => {
    if (!available) return;
    const timer = setInterval(() => void refreshThreads(), REFRESH_MS);
    return () => clearInterval(timer);
  }, [available, refreshThreads]);
  return { threads, refreshThreads };
}
