import { useEffect, useId, useRef, useState } from "react";
import { ArrowUp, ChevronDown, Laptop, Monitor, Plus, Smartphone, SquarePlus, Tablet, Watch, Glasses } from "lucide-react";
import { Button } from "../../components/ui/button";
import { InputGroup, InputGroupTextarea } from "../../components/ui/input-group";
import { RigClient } from "../../lib/rpc";
import { findConnection } from "../../lib/connection";
import type { Project } from "../../proto/Project";
import "./home.css";

type HomeProps = {
  projects: Project[];
  onStart: (projectPath: string, draft: string, model: string) => void;
  onCreate: (draft: string, model: string) => void;
  busy?: boolean;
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
export function Home({ projects, onStart, onCreate, busy = false }: HomeProps) {
  const [draft, setDraft] = useState("");
  const [selected, setSelected] = useState(() => projects[0]?.path ?? "");
  const [platform, setPlatform] = useState("");
  const [models, setModels] = useState<{ id: string; display_name: string }[]>([]);
  const [model, setModel] = useState("");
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
      setModels(result.models);
      setModel(current => current.startsWith("claude:") || result.models.some(item => item.id === current) ? current : result.models.some(item => item.id === result.default_model) ? result.default_model! : result.models[0]?.id ?? "");
      setModelStatus("ready");
    } catch { if (mounted.current && modelRequest.current === request) setModelStatus("error"); }
    finally { client?.close(); if (modelSocket.current === client) modelSocket.current = null; if (modelRequest.current === request) modelLoading.current = false; }
  };
  useEffect(() => { mounted.current = true; void loadModels(); return () => { mounted.current = false; modelRequest.current++; modelLoading.current = false; modelSocket.current?.close(); modelSocket.current = null; }; }, []);
  const messageId = useId();
  const projectId = useId();

  useEffect(() => {
    if (!projects.some((project) => project.path === selected)) {
      setSelected(projects[0]?.path ?? "");
    }
  }, [projects, selected]);

  const canStart = !busy && projects.some((project) => project.path === selected);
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
            <Button key={name} type="button" variant="ghost" size="icon" className="home-platform" aria-label={name} title={`Add ${name} as context to your draft`} aria-pressed={platform === name} onClick={() => setPlatform(platform === name ? "" : name)}>
              <Icon size={22} strokeWidth={1.8} aria-hidden="true" />
            </Button>
          ))}
        </div>
      </div>

      <form className="home-form" onSubmit={(event) => {
        event.preventDefault();
        if (canStart) onStart(selected, draftWithPlatform, model);
      }}>
        <InputGroup className="home-composer">
        <div className="home-project-row">
          <div className="home-project-picker">
            <SquarePlus size={16} aria-hidden="true" />
            <label className="home-sr-only" htmlFor={projectId}>Choose a project</label>
            <select id={projectId} value={selected} onChange={(event) => setSelected(event.target.value)} disabled={busy || projects.length === 0}>
              {projects.length === 0 && <option value="">Choose a project</option>}
              {projects.map((project) => <option key={project.path} value={project.path}>{project.name}</option>)}
            </select>
            <ChevronDown size={14} aria-hidden="true" />
          </div>
          <Button variant="ghost" size="sm" className="home-new-project" type="button" onClick={() => onCreate(draftWithPlatform, model)} disabled={busy} title="Create a project">
            <Plus aria-hidden="true" /><span>New project</span>
          </Button>
        </div>
        <label className="home-sr-only" htmlFor={messageId}>Describe what you want to build</label>
        <InputGroupTextarea id={messageId} value={draft} onChange={(event) => setDraft(event.target.value)} placeholder="Describe what you want to build…" rows={2} disabled={busy} />
        <div className="home-actions">
          <div className="home-models">
            <label className="home-model"><span className="home-sr-only">Model</span><select value={model} onChange={event => setModel(event.target.value)}>
              {!model && <option value="">Choose a model</option>}
              {models.length > 0 && <optgroup label="Codex">{models.map(item => <option key={item.id} value={item.id}>{item.display_name}</option>)}</optgroup>}
              <optgroup label="Claude Code · opens terminal"><option value="claude:default">Claude · Default</option><option value="claude:sonnet">Claude · Sonnet</option><option value="claude:opus">Claude · Opus</option><option value="claude:haiku">Claude · Haiku</option></optgroup>
            </select><ChevronDown size={13} aria-hidden="true" /></label>
            {modelStatus !== "ready" && <button type="button" className="home-load-models" disabled={modelStatus === "loading"} onClick={() => void loadModels()}>{modelStatus === "loading" ? "Loading Codex…" : modelStatus === "idle" ? "Connect Codex" : "Retry Codex"}</button>}
            {modelStatus === "login" && <span role="status">Sign in to Codex, then retry.</span>}
            {modelStatus === "error" && <span role="status">Codex unavailable.</span>}
            {modelStatus === "ready" && models.length === 0 && <span role="status">No Codex models available.</span>}
          </div>
          <Button variant="default" size="icon" className="home-submit" type="submit" aria-label="Continue" title="Continue to conversation" disabled={!canStart}>
            <ArrowUp aria-hidden="true" />
          </Button>
        </div>
        </InputGroup>
      </form>
    </section>
  );
}
