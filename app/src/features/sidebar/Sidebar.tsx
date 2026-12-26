// Projects, their agents, and recent builds.

import { Suspense, useEffect, useRef, useState } from "react";
import type { FormEvent, ReactNode } from "react";
import { ChevronRight, FolderGit2, FolderPlus, GitBranch, Laptop, MoreHorizontal, Plus, Search } from "lucide-react";
import type { AgentInfo } from "../../proto/AgentInfo";
import type { Project } from "../../proto/Project";
import { sortedJobs } from "../../lib/jobs";
import { BUILD_TAB, useWorkspace } from "../../shell/store";
import { AgentList } from "../agents/AgentList";
import { ProjectSettings } from "../projects/ProjectSettings";
import { NewAgentDialog } from "../../shell/lazy";
import { IconTooltip } from "../../components/ui/icon-tooltip";
import { ThreadList } from "../chat/ThreadList";
import { BuildList } from "../build/BuildList";
import { ADD_PROJECT_INPUT, addProject, inDesktopApp, readCollapsed, writeCollapsed } from "./folders";
import "./sidebar.css";

export function Sidebar({ onSearch, onNew }: { onSearch: () => void; onNew: (projectPath?: string) => void }) {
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
        <button className={`sb-nav-item ${ws.active === null ? "selected" : ""}`} onClick={() => onNew()}>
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
            onNew={() => onNew(project.path)}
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
        <ThreadList />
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
    <IconTooltip label={label} disabled={disabled}><button
      type="button"
      className={`icon-btn ${pressed ? "pressed" : ""}`}
      aria-label={label}
      aria-pressed={pressed}
      disabled={disabled}
      onClick={onClick}
    >
      {children}
    </button></IconTooltip>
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
  onNew,
}: {
  project: Project;
  agents: AgentInfo[];
  collapsed: boolean;
  onToggle: () => void;
  onNew: () => void;
}) {
  const ws = useWorkspace();
  const [settings, setSettings] = useState(false);
  const [advancedAgent, setAdvancedAgent] = useState(false);
  const running = agents.filter((a) => a.status.state === "running").length;
  const open = !collapsed;

  return (
    <section className="sb-project project" data-project-path={project.path}>
      <div className="sb-row" title={`Project: ${project.path}\nCheckout: ${project.selected_checkout ?? project.path}`}>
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
          <IconButton disabled={ws.openingProject} label={`New chat for ${project.name}`} onClick={onNew}>
            <Plus size={15} />
          </IconButton>
          <IconButton label={`Settings for ${project.name}`} onClick={() => setSettings(true)}>
            <MoreHorizontal size={16} />
          </IconButton>
        </span>
      </div>
      {settings && <ProjectSettings project={project} onClose={() => setSettings(false)} onAdvancedAgent={() => { setSettings(false); setAdvancedAgent(true); }} />}
      {advancedAgent && <Suspense fallback={null}><NewAgentDialog repo={project.path} onClose={() => setAdvancedAgent(false)} /></Suspense>}
      {open && (
        <div className="sb-children">
          <AgentList agents={agents} active={ws.active} onSelect={ws.openTab} />
        </div>
      )}
    </section>
  );
}
