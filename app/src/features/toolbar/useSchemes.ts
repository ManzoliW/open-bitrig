// The schemes of the folder the toolbar builds, from `project.schemes`
// (rigd syncs the project to the Mac and runs `xcodebuild -list` there, in
// exactly that folder). Cached per folder for the session.

import { useCallback, useEffect, useRef, useState } from "react";
import type { RigClient } from "../../lib/rpc";
import type { XcodeList } from "../../proto/XcodeList";

export type Schemes = {
  list: XcodeList | null;
  error: string | null;
  loading: boolean;
  reload: () => void;
};

export function useSchemes(client: RigClient, path: string | null, enabled: boolean): Schemes {
  const cache = useRef(new Map<string, XcodeList | string>());
  const [, bump] = useState(0);
  const [loading, setLoading] = useState<string | null>(null);

  const fetchList = useCallback(
    async (p: string) => {
      setLoading(p);
      try {
        cache.current.set(p, await client.call("project.schemes", { path: p }));
      } catch (e) {
        cache.current.set(p, e instanceof Error ? e.message : String(e));
      }
      setLoading((l) => (l === p ? null : l));
      bump((n) => n + 1);
    },
    [client],
  );

  useEffect(() => {
    if (path && enabled && !cache.current.has(path)) void fetchList(path);
  }, [path, enabled, fetchList]);

  const hit = path ? cache.current.get(path) : undefined;
  return {
    list: typeof hit === "object" ? hit : null,
    error: typeof hit === "string" ? hit : null,
    loading: path !== null && loading === path,
    reload: () => {
      if (path) void fetchList(path);
    },
  };
}
