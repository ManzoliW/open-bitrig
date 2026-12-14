// Projects, their agents, and recent builds.

import { useState } from "react";
import type { FormEvent } from "react";
import type { AgentInfo } from "../../proto/AgentInfo";
import type { Project } from "../../proto/Project";
import { sortedJobs } from "../../lib/jobs";
import { joinPath } from "../../lib/targets";
import { BUILD_TAB, useWorkspace } from "../../shell/store";
import { AgentList } from "../agents/AgentList";
import { NewAgentButton } from "../agents/NewAgentDialog";
import { BuildForm } from "../build/BuildForm";
import { BuildList } from "../build/BuildList";

export function Sidebar() {
  const ws = useWorkspace();
  const listed = new Set(ws.projects.map((p) => p.path));
  const others = ws.agents.filter((a) => !listed.has(a.repo));
  return (
    <aside className="sidebar">
      <div className="scroll">
        <AddProject onOpen={ws.openProject} />
        {ws.projects.length === 0 && (
          <p className="muted small">Add a git repository to start agents in it.</p>
        )}
        {ws.projects.map((project) => (
          <ProjectSection
            key={project.path}
            project={project}
            agents={ws.agents.filter((a) => a.repo === project.path)}
          />
        ))}
        {others.length > 0 && (
          <section className="project">
            <div className="project-head">
              <span className="project-name">Other agents</span>
            </div>
            <AgentList agents={others} active={ws.active} onSelect={ws.openTab} />
          </section>
        )}
        <BuildList
          jobs={sortedJobs(ws.jobs).slice(0, 8)}
          active={ws.active}
          onSelect={(id) => ws.openTab(BUILD_TAB + id)}
        />
      </div>
    </aside>
  );
}

function AddProject({ onOpen }: { onOpen: (path: string) => Promise<void> }) {
  const [path, setPath] = useState("");
  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (!path.trim()) return;
    await onOpen(path.trim());
    setPath("");
  };
  return (
    <form className="add-project" onSubmit={(e) => void submit(e)}>
      <input
        placeholder="Add project: path to a git repo"
        value={path}
        onChange={(e) => setPath(e.target.value)}
        spellCheck={false}
      />
    </form>
  );
}

function ProjectSection({ project, agents }: { project: Project; agents: AgentInfo[] }) {
  const ws = useWorkspace();
  const [buildForm, setBuildForm] = useState(false);

  return (
    <section className="project">
      <div className="project-head" title={project.path}>
        <span className="project-name">{project.name}</span>
        <NewAgentButton repo={project.path} />
        <button className="link" onClick={() => setBuildForm((f) => !f)}>
          {buildForm ? "Cancel" : "Build"}
        </button>
        <button
          className="link quiet"
          title="Remove from the list"
          onClick={() => void ws.closeProject(project.path)}
        >
          ×
        </button>
      </div>
      {buildForm && (
        <BuildForm
          targets={ws.targets}
          onBuild={(folder, o) => ws.build(joinPath(project.path, folder), o)}
          onRun={(folder, o) => ws.run(joinPath(project.path, folder), o)}
          onDone={() => setBuildForm(false)}
        />
      )}
      <AgentList agents={agents} active={ws.active} onSelect={ws.openTab} />
    </section>
  );
}
