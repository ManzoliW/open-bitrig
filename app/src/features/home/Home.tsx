import { useEffect, useId, useRef, useState } from "react";
import { ArrowUp, Laptop, Monitor, Smartphone, Tablet, Watch, Glasses } from "lucide-react";
import { Button } from "../../components/ui/button";
import { IconTooltip } from "../../components/ui/icon-tooltip";
import { InputGroup } from "../../components/ui/input-group";
import { PromptInputTextarea } from "../../components/ai-elements/prompt-input";
import { RigClient } from "../../lib/rpc";
import { findConnection } from "../../lib/connection";
import { playFeedback } from "@/lib/feedback";
import type { Project } from "../../proto/Project";
import { ModelControls, type AvailableModel } from "../agents/ModelControls";
import { ProviderSetup } from "../providers/ProviderSetup";
import { useMacSetup } from "../onboarding/SetupGate";
import { ProjectPicker } from "./ProjectPicker";
import "./home.css";

type HomeProps = {
  projects: Project[];
  onStart: (projectPath: string, draft: string, model: string, effort: string, plan: boolean) => void;
  onCreate: (draft: string, model: string, effort: string, plan: boolean) => void;
  busy?: boolean;
  projectSelection?: { path: string; request: number };
};

const platforms = [
  { name: "Phone", icon: Smartphone },
  { name: "Tablet", icon: Tablet },
  { name: "Laptop", icon: Laptop },
  { name: "Watch", icon: Watch },
  { name: "Desktop", icon: Monitor },
  { name: "Spatial", icon: Glasses },
];

/** A draft is carried into a new conversation; it is never sent from here. */
export function Home({ projects, onStart, onCreate, busy = false, projectSelection }: HomeProps) {
  const [draft, setDraft] = useState("");
  // An empty selection means a new project; existing projects are explicit.
  const [selected, setSelected] = useState("");
  useEffect(() => { if (projectSelection) setSelected(projectSelection.path); }, [projectSelection]);
  const [platform, setPlatform] = useState("");
  const [models, setModels] = useState<AvailableModel[]>([]);
  const agent = useMacSetup()?.agent;
  const [model, setModel] = useState(agent === "claude" ? "claude:default" : "");
  const [effort, setEffort] = useState("");
  const [plan, setPlan] = useState(false);
  const [planAvailable, setPlanAvailable] = useState(false);
  const [modelStatus, setModelStatus] = useState<"idle" | "loading" | "ready" | "login" | "error">("idle");
  const modelSocket = useRef<RigClient | null>(null);
  const modelLoading = useRef(false);
  const mounted = useRef(false);
  const modelRequest = useRef(0);
  const loadModels = async () => {
    if (modelLoading.current) return;
    modelLoading.current = true;
    const request = ++modelRequest.current;
    setModelStatus("loading");
    let client: RigClient | null = null;
    try {
      const found = await findConnection();
      if (!found.token) throw new Error("No local connection");
      client = await RigClient.connect(found.url, found.token);
      if (!mounted.current || modelRequest.current !== request) return;
      modelSocket.current = client;
      await client.call("codex.start", null);
      const account = await client.call("codex.account", null);
      if (!account.authenticated) { if (mounted.current && modelRequest.current === request) setModelStatus("login"); return; }
      const result = await client.call("codex.models", null);
      if (!mounted.current || modelRequest.current !== request) return;
      const capabilities = await client.call("codex.capabilities", null).catch(() => null);
      if (!mounted.current || modelRequest.current !== request) return;
      setPlanAvailable(capabilities?.plan === true);
      setModels(result.models);
      setModel(current => current.startsWith("claude:") || result.models.some(item => item.id === current) ? current : result.models.some(item => item.id === result.default_model) ? result.default_model! : result.models[0]?.id ?? "");
      setModelStatus("ready");
    } catch { if (mounted.current && modelRequest.current === request) setModelStatus("error"); }
    finally { client?.close(); if (modelSocket.current === client) modelSocket.current = null; if (modelRequest.current === request) modelLoading.current = false; }
  };
  useEffect(() => {
    mounted.current = true;
    // Keep preloading for existing profiles. Choosing an agent in setup is
    // a preference, never consent to start a CLI or read an account.
    if (agent === undefined) void loadModels();
    else {
      setModel(agent === "claude" ? "claude:default" : "");
      setModelStatus("idle");
      setModels([]);
      setEffort("");
      setPlan(false);
      setPlanAvailable(false);
    }
    return () => {
      mounted.current = false;
      modelRequest.current++;
      modelLoading.current = false;
      modelSocket.current?.close();
      modelSocket.current = null;
    };
  }, [agent]);
  const messageId = useId();
  const projectErrorId = useId();

  const missingProject = !!selected && !projects.some((project) => project.path === selected);
  const canStart = !busy && !missingProject;
  // Platform is context for the agent, not a claim that a template or simulator exists.
  const draftWithPlatform = platform ? `Target platform: ${platform}.\n\n${draft}` : draft;

  return (
    <section className="home" aria-labelledby="home-title">
      <div className="home-welcome">
        <svg className="home-app-icon" viewBox="0 0 48 48" fill="none" aria-hidden="true">
          <rect x="3" y="3" width="42" height="42" rx="10" />
          <circle cx="24" cy="24" r="14" /><path d="M24 4v40M4 24h40M9 9l30 30M39 9 9 39" />
        </svg>
        <h1 id="home-title">What app do you want to build?</h1>
        <div className="home-platforms" role="group" aria-label="Optional target platform for the conversation">
          {platforms.map(({ name, icon: Icon }) => (
            <IconTooltip key={name} label={`Add ${name} as context to your draft`}><Button type="button" variant="ghost" size="icon" className="home-platform" aria-label={name} aria-pressed={platform === name} onClick={() => setPlatform(platform === name ? "" : name)}>
              <Icon size={22} strokeWidth={1.8} aria-hidden="true" />
            </Button></IconTooltip>
          ))}
        </div>
      </div>

      <form className="home-form" onSubmit={(event) => {
        event.preventDefault();
        if (!canStart) return;
        if (selected) onStart(selected, draftWithPlatform, model, effort, planAvailable && plan);
        else onCreate(draftWithPlatform, model, effort, planAvailable && plan);
      }}>
        <InputGroup className="home-composer">
          <label className="home-sr-only" htmlFor={messageId}>Describe what you want to build</label>
          <PromptInputTextarea id={messageId} value={draft} onChange={(event) => setDraft(event.target.value)} placeholder="Describe what you want to build…" rows={1} disabled={busy} />
          <IconTooltip label={selected ? "Continue to conversation" : "Create a project"} disabled={!canStart}><Button variant="default" size="icon" className="home-submit" type="submit" aria-label="Continue" disabled={!canStart} onClick={event => { if (event.isTrusted && canStart) playFeedback("confirm"); }}>
            <ArrowUp aria-hidden="true" />
          </Button></IconTooltip>
        </InputGroup>
        <div className="home-actions">
          <div className="home-models">
            <ModelControls models={models} model={model} effort={effort} plan={plan} planAvailable={planAvailable} onPlanChange={setPlan} onModelChange={value => { setModel(value); setEffort(""); }} onEffortChange={setEffort} />
            <ProviderSetup onRefresh={agent === undefined ? () => void loadModels() : undefined} />
            {modelStatus !== "ready" && <button type="button" className="home-load-models" disabled={modelStatus === "loading"} onClick={() => { setModel(""); void loadModels(); }}>{modelStatus === "loading" ? "Checking Codex…" : modelStatus === "idle" ? "Connect Codex" : "Retry Codex"}</button>}
            {model.startsWith("claude:") ? <span className="home-model-note">Claude Code opens in a terminal. Copy your message there to continue.</span> : <>
              {modelStatus === "login" && <span className="home-model-note" role="status">Sign in to Codex, then retry.</span>}
              {modelStatus === "error" && <span className="home-model-note" role="status">Could not connect to Codex. Check setup and try again.</span>}
              {modelStatus === "ready" && models.length === 0 && <span className="home-model-note" role="status">No Codex models available for this account.</span>}
            </>}
          </div>
          <div className="home-project-row">
            <div className="home-project-picker">
              <ProjectPicker projects={projects} value={selected} onChange={setSelected} disabled={busy} invalid={missingProject} errorId={missingProject ? projectErrorId : undefined} />
              {missingProject && <span id={projectErrorId} className="home-project-error" role="status">Choose another project.</span>}
            </div>
          </div>
        </div>
      </form>
    </section>
  );
}
