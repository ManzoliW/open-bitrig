import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { RigClient } from "@/lib/rpc";
import { detectProviders } from "../providers/detection";

type Tools = { git: boolean | null; xcode: boolean | null };

async function checkTools() {
  const tools = await invoke<Tools>("mac_setup_status");
  if (![tools?.git, tools?.xcode].every(value => value === null || typeof value === "boolean")) {
    throw new Error("Invalid tool status");
  }
  return tools;
}

// A failed check must not erase the other result or strand the user on a
// progress indicator. Ignore replies from a previous attempt after refocus.
function useCheck<T>(check: () => Promise<T>) {
  const [result, setResult] = useState<T | null>();
  const [attempt, setAttempt] = useState(0);
  const refresh = useCallback(() => setAttempt(i => i + 1), []);
  useEffect(() => {
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, [refresh]);
  useEffect(() => {
    let active = true;
    setResult(undefined);
    const finish = (value: T | null) => {
      if (!active) return;
      active = false;
      clearTimeout(timer);
      setResult(value);
    };
    const timer = setTimeout(() => finish(null), 6000);
    void check().then(finish, () => finish(null));
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [check, attempt]);
  return { result, refresh };
}

export function useSetupChecks(client: RigClient) {
  const checkAgents = useCallback(() => detectProviders(client), [client]);
  const tools = useCheck(checkTools);
  const agents = useCheck(checkAgents);
  return { tools, agents };
}
