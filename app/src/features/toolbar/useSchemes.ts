// The schemes of the folder the toolbar builds, from `project.schemes`
// (rigd runs `xcodebuild -list` in exactly that folder, here or, synced, on
// a paired Mac). Cached per folder and machine for the session.

import { useCallback, useEffect, useRef, useState } from "react";
import type { RigClient } from "../../lib/rpc";
import type { XcodeList } from "../../proto/XcodeList";

export type Schemes = {
  list: XcodeList | null;
  error: string | null;
  loading: boolean;
  reload: () => void;
};

/** `node` is the Mac to ask, or "" for the only one. */
export function useSchemes(client: RigClient, path: string | null, node: string, enabled: boolean): Schemes {
  const key = path === null ? null : JSON.stringify([path, node]);
  const cache = useRef(new Map<string, XcodeList | string>());
  const [, bump] = useState(0);
  const [loading, setLoading] = useState<string | null>(null);

  const fetchList = useCallback(
    async (k: string) => {
      const [p, on] = JSON.parse(k) as [string, string];
      setLoading(k);
      try {
        cache.current.set(k, await client.call("project.schemes", { path: p, node: on || undefined }));
      } catch (e) {
        cache.current.set(k, e instanceof Error ? e.message : String(e));
      }
      setLoading((l) => (l === k ? null : l));
      bump((n) => n + 1);
    },
    [client],
  );

  useEffect(() => {
    if (key && enabled && !cache.current.has(key)) void fetchList(key);
  }, [key, enabled, fetchList]);

  const hit = key ? cache.current.get(key) : undefined;
  return {
    list: typeof hit === "object" ? hit : null,
    error: typeof hit === "string" ? hit : null,
    loading: key !== null && loading === key,
    reload: () => {
      if (key) void fetchList(key);
    },
  };
}
