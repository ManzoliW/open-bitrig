import { useLayoutEffect, useRef, useState } from "react";
import { ArrowLeft, ArrowRight, X } from "lucide-react";
import { Dialog as DialogPrimitive } from "radix-ui";
import { Button } from "@/components/ui/button";
import { Dialog, DialogDescription, DialogPortal, DialogTitle } from "@/components/ui/dialog";
import type { RigClient } from "@/lib/rpc";
import type { Provider } from "../providers/detection";
import { Appearance } from "./Appearance";
import { AgentDetails, MacDetails, Recheck } from "./SetupDetails";
import { SetupIllustration } from "./SetupIllustration";
import { steps, type Step } from "./setupState";
import { useSetupChecks } from "./useSetupChecks";
import "./first-launch.css";

const titles = {
  welcome: "Welcome to OpenBitRig",
  mac: "Your Mac",
  agents: "Choose your agent",
  complete: "Setup complete",
};

type Props = {
  client: RigClient;
  initialStep: Step;
  initialAgent: Provider | null;
  temporary: boolean;
  onProgress?: (state: { step: Step; agent: Provider | null }) => void;
  onFinish: (agent: Provider | null) => void;
  onCancel?: () => void;
};

export default function FirstLaunch({ client, initialStep, initialAgent, temporary, onProgress, onFinish, onCancel }: Props) {
  const [step, setStep] = useState(initialStep);
  const [agent, setAgent] = useState(initialAgent);
  const { tools, agents } = useSetupChecks(client);
  const heading = useRef<HTMLHeadingElement>(null);
  const page = useRef<HTMLDivElement>(null);
  const index = steps.indexOf(step);
  const hero = step === "welcome" || step === "complete";
  const check = step === "mac" ? tools : agents;
  const checkingChoice = !!agent && agents.result === undefined;
  const selected = checkingChoice || (agent && agents.result?.[agent]) ? agent : null;
  const blocked = (step === "agents" || step === "complete") && checkingChoice;

  function go(next: Step, choice = agent) {
    setStep(next);
    setAgent(choice);
    onProgress?.({ step: next, agent: choice });
  }

  useLayoutEffect(() => {
    page.current?.scrollTo(0, 0);
    heading.current?.focus({ preventScroll: true });
  }, [step]);

  const primary = {
    welcome: "Get started",
    mac: "Continue",
    agents: selected ? "Continue" : "Skip for now",
    complete: "Open workspace",
  }[step];

  function advance() {
    if (blocked) return;
    if (step === "complete") onFinish(selected);
    else go(steps[index + 1], step === "agents" ? selected : agent);
  }
  const back = () => go(steps[index - 1]);
  const skip = onCancel ?? (() => onFinish(null));
  const description = {
    welcome: "Build apps with a coding agent. Keep changes on separate Git branches and preview your work on a paired Mac.",
    mac: "Developer tools in standard locations on this Mac.",
    agents: "Choose a default for new chats or leave it for later.",
    complete: checkingChoice ? "Checking your agent…"
      : selected === "claude"
        ? "Claude Code is your default. Open a project and sign in through its terminal when you’re ready."
      : selected === "codex"
        ? "Codex is your default. Choose Connect Codex to load models. If you need to sign in, open a project chat first."
        : "Create a project or open an existing one. You can choose an agent later in Settings.",
  }[step];

  return (
    <Dialog open>
      <DialogPortal>
        <DialogPrimitive.Content className="first-launch" data-slot="dialog-content" aria-modal="true"
          onOpenAutoFocus={event => { event.preventDefault(); heading.current?.focus({ preventScroll: true }); }}
          onCloseAutoFocus={event => {
            event.preventDefault();
            document.querySelector<HTMLElement>(onCancel ? '.toolbar [aria-label="Settings"]' : ".home textarea")?.focus();
          }}
          onKeyDown={event => {
            if (event.key === "Enter" && event.target === heading.current && !event.repeat) advance();
          }}
          onEscapeKeyDown={event => {
            event.preventDefault();
            if (onCancel) onCancel();
            else if (index > 0) back();
            else skip();
          }}>
          <header data-tauri-drag-region>
            <ol aria-label="Setup progress" data-tauri-drag-region>
              {steps.map((s, i) => (
                <li key={s} aria-current={s === step ? "step" : undefined} data-reached={i <= index}>
                  <span className="sr-only">{titles[s]}</span>
                </li>
              ))}
            </ol>
            <Appearance />
            {onCancel && <Button variant="ghost" size="icon-sm" aria-label="Close setup" onClick={onCancel}><X /></Button>}
          </header>
          <div ref={page} className="setup-scroll">
            <div key={step} className={hero ? "setup-page setup-hero" : "setup-page"}>
              {hero && <SetupIllustration complete={step === "complete"} />}
              <div className="setup-heading">
                <DialogTitle ref={heading} tabIndex={-1} aria-describedby="setup-step">{titles[step]}</DialogTitle>
                <span className="sr-only" id="setup-step">Step {index + 1} of {steps.length}</span>
                {!hero && <Recheck check={check} />}
              </div>
              <DialogDescription>{description}</DialogDescription>
              {step === "mac" && <MacDetails result={tools.result} />}
              {step === "agents" && <AgentDetails result={agents.result} selected={selected} onSelect={value => go(step, value)} />}
              {step === "complete" && tools.result?.git === false && (
                <p className="setup-note">Git wasn’t detected. Install it before opening a project.</p>
              )}
              {step === "complete" && agent && agents.result !== undefined && !selected && (
                <p className="setup-note" role="status">We couldn’t verify your agent. Go back to check again or continue without a default.</p>
              )}
              {temporary && <p role="alert">Storage unavailable. Preferences will last only for this session.</p>}
              <footer>
                {step !== "welcome" && <Button variant="ghost" onClick={back}><ArrowLeft aria-hidden />Back</Button>}
                {step === "agents" && selected && (
                  <Button variant="ghost" className="setup-skip" onClick={() => go("complete", null)}>Skip for now</Button>
                )}
                <Button size="lg" className="setup-primary" disabled={blocked} onClick={advance}>
                  {primary} <ArrowRight aria-hidden />
                </Button>
                {step === "welcome" && <Button variant="ghost" onClick={skip}>{onCancel ? "Cancel" : "Set up later"}</Button>}
              </footer>
            </div>
          </div>
        </DialogPrimitive.Content>
      </DialogPortal>
    </Dialog>
  );
}
