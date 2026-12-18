// Projects, their agents, and recent builds.

import { useEffect, useRef, useState } from "react";
import type { FormEvent, ReactNode } from "react";
import { ChevronRight, FolderGit2, FolderPlus, GitBranch, Hammer, Laptop, MessageSquare, Plus, Search, X } from "lucide-react";
import type { AgentInfo } from "../../proto/AgentInfo";
import type { Project } from "../../proto/Project";
import { sortedJobs } from "../../lib/jobs";
import { joinPath } from "../../lib/targets";
import { BUILD_TAB, useWorkspace } from "../../shell/store";
import { AgentList } from "../agents/AgentList";
import { NewAgentButton } from "../agents/NewAgentButton";
import { BuildForm } from "../build/BuildForm";
import { BuildList } from "../build/BuildList";
import { ADD_PROJECT_INPUT, addProject, inDesktopApp, readCollapsed, writeCollapsed } from "./folders";
import "./sidebar.css";

let nextChat = 0;

export function Sidebar({ onSearch }: { onSearch: () => void }) {
  const ws = useWorkspace();
  const sidebarRef = useRef<HTMLElement>(null);
  const [narrow, setNarrow] = useState(false);
  useEffect(() => {
    const element = sidebarRef.current;
    if (!element) return;
    const observer = new ResizeObserver(([entry]) => setNarrow(entry.contentRect.width <= 240));
    observer.observe(element);
    return () => observer.disconnect();
  }, []);
  const [collapsed, setCollapsed] = useState(readCollapsed);
  const listed = new Set(ws.projects.map((p) => p.path));
  const others = ws.agents.filter((a) => !listed.has(a.repo));
  const desktop = inDesktopApp();
  const projects = ws.projects;
  useEffect(() => {
    const show = (event: Event) => {
      const path = (event as CustomEvent<string>).detail;
      setCollapsed(old => { const next = new Set(old); next.delete(path); writeCollapsed(next); return next; });
      requestAnimationFrame(() => sidebarRef.current?.querySelectorAll<HTMLElement>("[data-project-path]").forEach(el => { if (el.dataset.projectPath === path) el.scrollIntoView({ block: "nearest" }); }));
    };
    window.addEventListener("rig:show-project", show);
    return () => window.removeEventListener("rig:show-project", show);
  }, []);

  const toggle = (path: string) =>
    setCollapsed((old) => {
      const next = new Set(old);
      if (!next.delete(path)) next.add(path);
      writeCollapsed(next);
      return next;
    });
  const add = () => void addProject(ws.openProject).catch(ws.report);

  return (
    <aside ref={sidebarRef} className={`sidebar${narrow ? " sidebar-narrow" : ""}`}>
      <div className="sb-machine" title={ws.node?.name ?? "This machine"}>
        <Laptop size={17} aria-hidden />
        <span>{ws.node?.name ?? "This machine"}</span>
      </div>
      <nav className="sb-navigation" aria-label="Workspace">
        <button className={`sb-nav-item ${ws.active === null ? "selected" : ""}`} onClick={() => ws.setActive(null)}>
          <Plus size={17} /> New
        </button>
        <button className="sb-nav-item" onClick={onSearch}>
          <Search size={17} /> Search
        </button>
      </nav>
      <div className="sb-header">
        <span className="sb-title">Projects</span>
        {ws.openingProject && <span className="muted small" role="status">Opening…</span>}
        {desktop && <IconButton label="Add project" onClick={add}><FolderPlus size={15} /></IconButton>}
      </div>
      {!desktop && <AddProjectInput onOpen={ws.openProject} />}
      <div className="scroll">
        {ws.projects.length === 0 && (
          <p className="sb-hint muted small">Open a git repository to start.</p>
        )}
        {projects.map((project) => (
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
  disabled,
  children,
}: {
  label: string;
  onClick: () => void;
  pressed?: boolean;
  disabled?: boolean;
  children: ReactNode;
}) {
  return (
    <button
      type="button"
      className={`icon-btn ${pressed ? "pressed" : ""}`}
      aria-label={label}
      aria-pressed={pressed}
      disabled={disabled}
      title={label}
      onClick={onClick}
    >
      {children}
    </button>
  );
}

function AddProjectInput({ onOpen }: { onOpen: (path: string) => Promise<unknown> }) {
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
  const [building, setBuilding] = useState(false);
  const running = agents.filter((a) => a.status.state === "running").length;
  const open = !collapsed || building;

  return (
    <section className="sb-project project" data-project-path={project.path}>
      <div className={`sb-row ${building ? "has-panel" : ""}`} title={`Project: ${project.path}\nCheckout: ${project.selected_checkout ?? project.path}`}>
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
          <IconButton disabled={ws.openingProject} label={`New chat for ${project.name}`} onClick={() => ws.openTab(`chat:${encodeURIComponent(project.path)}:${encodeURIComponent(project.selected_checkout ?? project.path)}:${++nextChat}`)}>
            <MessageSquare size={13} />
          </IconButton>
          {/* Stream E's new-agent dialog; its button keeps the name "+ Agent". */}
          <span className="sb-new-agent" title="New agent">
            <NewAgentButton repo={project.path} />
          </span>
          <IconButton label="Build" pressed={building} onClick={() => setBuilding((b) => !b)}>
            <Hammer size={13} />
          </IconButton>
          <IconButton label="Remove" onClick={() => void ws.closeProject(project.path)}>
            <X size={14} />
          </IconButton>
        </span>
      </div>
      {building && (
        <BuildForm
          targets={ws.targets}
          onBuild={(folder, o) => ws.build(joinPath(project.path, folder), o)}
          onRun={(folder, o) => ws.run(joinPath(project.path, folder), o)}
          onDone={() => setBuilding(false)}
        />
      )}
      {open && (
        <div className="sb-children">
          <AgentList agents={agents} active={ws.active} onSelect={ws.openTab} />
        </div>
      )}
    </section>
  );
}
