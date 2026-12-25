import { createContext, lazy, Suspense, useContext, useEffect, useState, type ReactNode } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { useWorkspace } from "@/shell/store";
import type { Provider } from "../providers/detection";
import { firstLaunch, initialSetup, readSetup, saveSetup, type Setup } from "./setupState";

const FirstLaunch = lazy(() => import("./FirstLaunch"));

type MacSetup = {
  // undefined retains the pre-onboarding model picker behaviour on upgrades.
  agent: Provider | null | undefined;
  reopen: () => void;
};
const SetupContext = createContext<MacSetup | null>(null);
export const useMacSetup = () => useContext(SetupContext);

export function SetupGate({ children }: { children: ReactNode }) {
  if (!isTauri() || !/Macintosh|Mac OS X/.test(navigator.userAgent)) return children;
  return <MacSetupGate>{children}</MacSetupGate>;
}

function MacSetupGate({ children }: { children: ReactNode }) {
  const { client, node, projects } = useWorkspace();
  const [setup, setSetup] = useState(readSetup);
  const [review, setReview] = useState(false);
  const [temporary, setTemporary] = useState(false);

  useEffect(() => {
    if (setup) return;
    // The first node and project lists arrive together. Never interpret an
    // initial empty array as a new profile, or strand an upgrade on RPC failure.
    if (!node) {
      // If we can't confirm an upgrade, don't preload a provider or write
      // progress until the user makes a choice.
      const timer = setTimeout(() => setSetup(initialSetup), 5000);
      return () => clearTimeout(timer);
    }
    const initial = firstLaunch(projects.length > 0);
    setTemporary(!saveSetup(initial));
    setSetup(initial);
  }, [node, projects.length, setup]);

  const waiting = <div className="centered" role="status">Opening OpenBitRig…</div>;
  if (!setup) return waiting;
  const ready = setup.step === "done" || setup.step === "existing";
  function commit(next: Setup) {
    setTemporary(!saveSetup(next));
    setSetup(next);
  }
  return (
    <SetupContext.Provider value={{ agent: setup.step === "existing" ? undefined : setup.agent, reopen: () => setReview(true) }}>
      {/* Mount Home only on entry. Reconfiguration keeps drafts and terminals alive. */}
      {ready && children}
      {(!ready || review) && (
        <Suspense fallback={waiting}>
          <FirstLaunch
            client={client}
            initialStep={setup.step === "done" || setup.step === "existing" ? "welcome" : setup.step}
            initialAgent={setup.agent}
            temporary={temporary}
            onProgress={review ? undefined : commit}
            onCancel={review ? () => setReview(false) : undefined}
            onFinish={agent => { commit({ step: "done", agent }); setReview(false); }}
          />
        </Suspense>
      )}
    </SetupContext.Provider>
  );
}
