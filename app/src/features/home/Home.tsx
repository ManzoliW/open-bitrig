import { useEffect, useId, useState } from "react";
import { ArrowUp, ChevronDown, Laptop, Monitor, Plus, Smartphone, SquarePlus, Tablet, Watch, Glasses } from "lucide-react";
import type { Project } from "../../proto/Project";
import "./home.css";

type HomeProps = {
  projects: Project[];
  onStart: (projectPath: string, draft: string) => void;
  onCreate: (draft: string) => void;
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
            <button key={name} type="button" className="home-platform" aria-label={name} title={`Add ${name} as context to your draft`} aria-pressed={platform === name} onClick={() => setPlatform(platform === name ? "" : name)}>
              <Icon size={22} strokeWidth={1.8} aria-hidden="true" />
            </button>
          ))}
        </div>
      </div>

      <form className="home-composer" onSubmit={(event) => {
        event.preventDefault();
        if (canStart) onStart(selected, draftWithPlatform);
      }}>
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
          <button className="home-new-project" type="button" onClick={() => onCreate(draftWithPlatform)} disabled={busy} title="Create a project">
            <Plus size={16} aria-hidden="true" /><span>New project</span>
          </button>
        </div>
        <label className="home-sr-only" htmlFor={messageId}>Describe what you want to build</label>
        <textarea id={messageId} value={draft} onChange={(event) => setDraft(event.target.value)} placeholder="Describe what you want to build…" rows={2} disabled={busy} />
        <div className="home-actions">
          <span>Choose a model in the conversation</span>
          <button className="home-submit" type="submit" aria-label="Continue" title="Continue to conversation" disabled={!canStart}>
            <ArrowUp size={20} aria-hidden="true" />
          </button>
        </div>
      </form>
    </section>
  );
}
