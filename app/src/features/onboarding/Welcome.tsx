// First run: while there are no projects, the centre shows three steps and
// their live state. Dismissing it is remembered in this browser.

import { useState } from "react";
import type { ReactNode } from "react";
import { Check, CircleDashed, CircleMinus, X } from "lucide-react";
import { IconTooltip } from "../../components/ui/icon-tooltip";
import { useWorkspace } from "../../shell/store";
import { addProject, inDesktopApp } from "../sidebar/folders";
import { MAC_SKIPPED, WELCOME_DISMISSED, onboardingSteps, readFlag, writeFlag } from "./steps";
import type { StepState } from "./steps";
import "./onboarding.css";

export function Welcome() {
  const ws = useWorkspace();
  const [dismissed, setDismissed] = useState(() => readFlag(WELCOME_DISMISSED));
  const [macSkipped, setMacSkipped] = useState(() => readFlag(MAC_SKIPPED));

  if (dismissed || ws.projects.length > 0 || ws.tabs.length > 0) return null;

  const steps = onboardingSteps(ws.node, ws.nodes, ws.projects, macSkipped);
  const skipMac = (on: boolean) => {
    writeFlag(MAC_SKIPPED, on);
    setMacSkipped(on);
  };
  const dismiss = () => {
    writeFlag(WELCOME_DISMISSED, true);
    setDismissed(true);
  };

  return (
    <section className="welcome" aria-labelledby="welcome-title">
      <div className="welcome-card">
        <header className="welcome-head">
          <div>
            <h1 id="welcome-title">Welcome to rig</h1>
            <p className="muted">
              Code here with your agents; build and run Apple apps on your Mac, Android apps on this
              machine.
            </p>
          </div>
          <IconTooltip label="Dismiss"><button
            type="button"
            className="icon-btn"
            aria-label="Dismiss the welcome"
            onClick={dismiss}
          >
            <X size={16} />
          </button></IconTooltip>
        </header>
        <ol className="welcome-steps">
          <Step n={1} state={steps.rigd} title="rigd is running">
            {ws.node ? (
              <>
                Connected to <strong>{ws.node.name}</strong> · rigd {ws.node.version} ·{" "}
                {ws.node.os}/{ws.node.arch}
              </>
            ) : (
              "Connecting…"
            )}
          </Step>
          <Step n={2} state={steps.mac} title="Pair a Mac">
            {steps.mac === "done" ? (
              steps.macNote
            ) : steps.mac === "skipped" ? (
              <>
                Skipped: Android only.{" "}
                <button type="button" className="link" onClick={() => skipMac(false)}>
                  Pair a Mac after all
                </button>
              </>
            ) : (
              <>
                <span>To build and run iOS apps. Run <code>rig pair</code> on the Mac.</span>
                <div className="welcome-actions">
                  <button type="button" className="primary" onClick={() => ws.openPairing()}>
                    Pair a Mac…
                  </button>
                  <button type="button" className="link quiet" onClick={() => skipMac(true)}>
                    Android only — skip
                  </button>
                </div>
              </>
            )}
          </Step>
          <Step n={3} state={steps.project} title="Add a project">
            <span>A git repository on this machine; agents work in its branches.</span>
            <div className="welcome-actions">
              <button
                type="button"
                className={steps.mac === "todo" ? "" : "primary"}
                onClick={() => void addProject(ws.openProject).catch(ws.report)}
              >
                {inDesktopApp() ? "Choose a folder…" : "Type its path in the sidebar"}
              </button>
            </div>
          </Step>
        </ol>
      </div>
    </section>
  );
}

function Step({
  n,
  state,
  title,
  children,
}: {
  n: number;
  state: StepState;
  title: string;
  children: ReactNode;
}) {
  const label = state === "done" ? "done" : state === "skipped" ? "skipped" : "to do";
  return (
    <li className={`welcome-step ${state}`} data-step={n}>
      <span className="welcome-mark" role="img" aria-label={label} title={label}>
        {state === "done" ? (
          <Check size={14} strokeWidth={3} />
        ) : state === "skipped" ? (
          <CircleMinus size={16} />
        ) : (
          <CircleDashed size={16} />
        )}
      </span>
      <div className="welcome-body">
        <div className="welcome-title">{title}</div>
        <div className="welcome-text muted">{children}</div>
      </div>
    </li>
  );
}
