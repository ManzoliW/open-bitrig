// Projects, their agents, and recent builds.

import { useState } from "react";
import type { FormEvent, ReactNode } from "react";
import { ChevronRight, FolderGit2, FolderPlus, GitBranch, Hammer, Plus, X } from "lucide-react";
import type { AgentInfo } from "../../proto/AgentInfo";
import type { Project } from "../../proto/Project";
import { sortedJobs } from "../../lib/jobs";
import { joinPath } from "../../lib/targets";
import { BUILD_TAB, useWorkspace } from "../../shell/store";
import { AgentList } from "../agents/AgentList";
import { BuildForm } from "../build/BuildForm";
import { BuildList } from "../build/BuildList";
import { ADD_PROJECT_INPUT, addProject, inDesktopApp, readCollapsed, writeCollapsed } from "./folders";
import "./sidebar.css";

export function Sidebar() {
  const ws = useWorkspace();
  const [collapsed, setCollapsed] = useState(readCollapsed);
  const listed = new Set(ws.projects.map((p) => p.path));
  const others = ws.agents.filter((a) => !listed.has(a.repo));
  const desktop = inDesktopApp();

  const toggle = (path: string) =>
    setCollapsed((old) => {
      const next = new Set(old);
      if (!next.delete(path)) next.add(path);
      writeCollapsed(next);
      return next;
    });
  const add = () => void addProject(ws.openProject).catch(ws.report);

  return (
    <aside className="sidebar">
      <div className="sb-header">
        <span className="sb-title">Projects</span>
        <IconButton label="Add project" onClick={add}>
          <FolderPlus size={15} />
        </IconButton>
      </div>
      {desktop ? (
        <button className="sb-add" onClick={add}>
          <FolderPlus size={14} />
          Add project…
        </button>
      ) : (
        <AddProjectInput onOpen={ws.openProject} />
      )}
      <div className="scroll">
        {ws.projects.length === 0 && (
          <p className="sb-hint muted small">Add a git repository to start agents in it.</p>
        )}
        {ws.projects.map((project) => (
          <ProjectSection
            key={project.path}
            project={project}
            agents={ws.agents.filter((a) => a.repo === project.path)}
            collapsed={collapsed.has(project.path)}
            onToggle={() => toggle(project.path)}
          />
        ))}
        {others.length > 0 && (
          <section className="sb-project">
            <div className="sb-row">
              <span className="sb-name-static project-name">Other agents</span>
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

/** A small icon button; its label is both the tooltip and the accessible name. */
export function IconButton({
  label,
  onClick,
  pressed,
  children,
}: {
  label: string;
  onClick: () => void;
  pressed?: boolean;
  children: ReactNode;
}) {
  return (
    <button
      type="button"
      className={`icon-btn ${pressed ? "pressed" : ""}`}
      aria-label={label}
      aria-pressed={pressed}
      title={label}
      onClick={onClick}
    >
      {children}
    </button>
  );
}

function AddProjectInput({ onOpen }: { onOpen: (path: string) => Promise<void> }) {
  const [path, setPath] = useState("");
  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (!path.trim()) return;
    await onOpen(path.trim());
    setPath("");
  };
  return (
    <form className="sb-add-form" onSubmit={(e) => void submit(e)}>
      <FolderPlus size={14} className="sb-add-icon" aria-hidden />
      <input
        id={ADD_PROJECT_INPUT}
        placeholder="Add project: path to a git repo"
        aria-label="Add project: path to a git repo"
        value={path}
        onChange={(e) => setPath(e.target.value)}
        spellCheck={false}
      />
    </form>
  );
}

type Panel = "agent" | "build" | null;

function ProjectSection({
  project,
  agents,
  collapsed,
  onToggle,
}: {
  project: Project;
  agents: AgentInfo[];
  collapsed: boolean;
  onToggle: () => void;
}) {
  const ws = useWorkspace();
  const [panel, setPanel] = useState<Panel>(null);
  const [cmd, setCmd] = useState("claude");
  const [branch, setBranch] = useState("");
  const [args, setArgs] = useState("");
  const [busy, setBusy] = useState(false);

  const show = (which: Panel) => setPanel((p) => (p === which ? null : which));

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (!cmd.trim()) return;
    setBusy(true);
    const ok = await ws.spawn(project.path, cmd.trim(), branch, args);
    setBusy(false);
    if (ok) {
      setPanel(null);
      setBranch("");
      setArgs("");
    }
  };

  const running = agents.filter((a) => a.status.state === "running").length;
  const open = !collapsed || panel !== null;

  return (
    <section className="sb-project">
      <div className={`sb-row ${panel ? "has-panel" : ""}`} title={project.path}>
        <button
          type="button"
          className="sb-toggle"
          aria-expanded={open}
          aria-label={`${project.name}, ${agents.length} ${agents.length === 1 ? "branch" : "branches"}`}
          onClick={onToggle}
        >
          <ChevronRight size={14} className={`sb-chevron ${open ? "open" : ""}`} aria-hidden />
          <FolderGit2 size={14} className="sb-folder" aria-hidden />
          <span className="project-name">{project.name}</span>
          {agents.length > 0 && (
            <span
              className={`sb-count ${running > 0 ? "live" : ""}`}
              title={`${agents.length} ${agents.length === 1 ? "branch" : "branches"}, ${running} running`}
            >
              <GitBranch size={11} aria-hidden />
              {agents.length}
            </span>
          )}
        </button>
        <span className="sb-actions">
          <IconButton label="New agent" pressed={panel === "agent"} onClick={() => show("agent")}>
            <Plus size={14} />
          </IconButton>
          <IconButton label="Build" pressed={panel === "build"} onClick={() => show("build")}>
            <Hammer size={13} />
          </IconButton>
          <IconButton label="Remove" onClick={() => void ws.closeProject(project.path)}>
            <X size={14} />
          </IconButton>
        </span>
      </div>
      {panel === "agent" && (
        <form className="spawn" onSubmit={(e) => void submit(e)}>
          <label>
            Command
            <input autoFocus value={cmd} onChange={(e) => setCmd(e.target.value)} spellCheck={false} />
          </label>
          <label>
            Arguments
            <input
              value={args}
              placeholder="optional"
              onChange={(e) => setArgs(e.target.value)}
              spellCheck={false}
            />
          </label>
          <label>
            Branch
            <input
              value={branch}
              placeholder={`rig/${cmd || "cmd"}-N`}
              onChange={(e) => setBranch(e.target.value)}
              spellCheck={false}
            />
          </label>
          <div className="sb-panel-actions">
            <button type="button" className="link quiet" onClick={() => setPanel(null)}>
              Cancel
            </button>
            <button type="submit" className="primary" disabled={busy}>
              {busy ? "Starting…" : "Start agent"}
            </button>
          </div>
        </form>
      )}
      {panel === "build" && (
        <BuildForm
          targets={ws.targets}
          onBuild={(folder, o) => ws.build(joinPath(project.path, folder), o)}
          onRun={(folder, o) => ws.run(joinPath(project.path, folder), o)}
          onDone={() => setPanel(null)}
        />
      )}
      {open && (
        <div className="sb-children">
          <AgentList agents={agents} active={ws.active} onSelect={ws.openTab} />
          {agents.length === 0 && panel === null && (
            <button type="button" className="sb-empty" onClick={() => show("agent")}>
              No agents yet. Start one
            </button>
          )}
        </div>
      )}
    </section>
  );
}
