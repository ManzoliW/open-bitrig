import { useEffect, useId, useState } from "react";
import { ArrowUpRight, ChevronDown, FolderGit2, Plus, Sparkles } from "lucide-react";
import type { Project } from "../../proto/Project";
import "./home.css";

type HomeProps = {
  projects: Project[];
  onStart: (projectPath: string, draft: string) => void;
  onCreate: (draft: string) => void;
  busy?: boolean;
};

/** A draft is carried into a new conversation; it is never sent from here. */
export function Home({ projects, onStart, onCreate, busy = false }: HomeProps) {
  const [draft, setDraft] = useState("");
  const [selected, setSelected] = useState(() => projects[0]?.path ?? "");
  const messageId = useId();
  const projectId = useId();

  useEffect(() => {
    if (!projects.some((project) => project.path === selected)) {
      setSelected(projects[0]?.path ?? "");
    }
  }, [projects, selected]);

  const canStart = !busy && projects.some((project) => project.path === selected);

  return (
    <section className="home" aria-labelledby="home-title">
      <div className="home-content">
        <div className="home-mark" aria-hidden="true"><Sparkles size={20} strokeWidth={1.7} /></div>
        <h1 id="home-title">What will you build?</h1>
        <p className="home-intro">Start a conversation, then bring your idea to life.</p>

        <form className="home-composer" onSubmit={(event) => {
          event.preventDefault();
          if (canStart) onStart(selected, draft);
        }}>
          <label className="home-sr-only" htmlFor={messageId}>Describe what you want to build</label>
          <textarea
            id={messageId}
            value={draft}
            onChange={(event) => setDraft(event.target.value)}
            placeholder="Describe what you want to build…"
            rows={4}
            disabled={busy}
          />
          <div className="home-actions">
            <div className="home-project-picker">
              <FolderGit2 size={16} aria-hidden="true" />
              <label className="home-sr-only" htmlFor={projectId}>Choose a project</label>
              <select id={projectId} value={selected} onChange={(event) => setSelected(event.target.value)} disabled={busy || projects.length === 0}>
                {projects.length === 0 && <option value="">Choose a project</option>}
                {projects.map((project) => <option key={project.path} value={project.path}>{project.name}</option>)}
              </select>
              <ChevronDown size={14} aria-hidden="true" />
            </div>
            <button className="home-submit" type="submit" disabled={!canStart}>
              Continue <ArrowUpRight size={15} aria-hidden="true" />
            </button>
          </div>
        </form>

        <div className="home-footer">
          <button className="home-new-project" type="button" onClick={() => onCreate(draft)} disabled={busy}>
            <Plus size={15} aria-hidden="true" /> New project
          </button>
          <span>Choose and connect a provider in the conversation.</span>
        </div>
      </div>
    </section>
  );
}
