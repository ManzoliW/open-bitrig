// The workspace layout:
//
//   ┌ Toolbar ──────────────────────────────────────────┐
//   ├ Sidebar │ Tabs (agents, builds)     │ Preview      ┤
//   │         ├ BottomDrawer ─────────────┤              │
//   └ StatusBar ────────────────────────────────────────┘
//
// Each region is one feature folder under src/features. This file only
// arranges them.

import { Suspense, useEffect, useRef, useState } from "react";
import { animate, motion, useMotionTemplate, useMotionValue, useReducedMotion } from "motion/react";
import { isTauri } from "@tauri-apps/api/core";
import type { RigClient } from "../lib/rpc";
import { Splitter, usePaneSize } from "../ui/Splitter";
import { Toolbar } from "../features/toolbar/Toolbar";
import { Sidebar } from "../features/sidebar/Sidebar";
import { PreviewPane } from "../features/preview/PreviewPane";
import { BottomDrawer } from "../features/drawer/BottomDrawer";
import { StatusBar } from "../features/statusbar/StatusBar";
import { Home } from "../features/home/Home";
import { ProjectDialog } from "../features/projects/ProjectDialog";
import { addProject } from "../features/sidebar/folders";
import { NewAgentDialog } from "./lazy";
import type { Project } from "../proto/Project";
import { WorkspaceProvider, useWorkspace } from "./store";
import { Tabs } from "./Tabs";
import { preloadWhenIdle } from "./lazy";

export function Workspace({ client }: { client: RigClient }) {
  return (
    <WorkspaceProvider client={client}>
      <Layout />
    </WorkspaceProvider>
  );
}

function Layout() {
  const ws = useWorkspace();
  const wsRef = useRef(ws);
  wsRef.current = ws;
  const [sidebarOpen, setSidebarOpen] = useStoredPanel("rig.panel.sidebar");
  const [previewOpen, setPreviewOpen] = useStoredPanel("rig.panel.preview");
  const [paletteOpen, setPaletteOpen] = useState(false);
  useEffect(() => {
    const showProject = () => setSidebarOpen(true);
    window.addEventListener("rig:show-project", showProject);
    return () => window.removeEventListener("rig:show-project", showProject);
  }, []);
  const [dialog, setDialog] = useState<"create" | "clone" | null>(null);
  const [pendingDraft, setPendingDraft] = useState("");
  const [pendingModel, setPendingModel] = useState("");
  const [models, setModels] = useState<Record<string, string>>({});
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const [claudeSource, setClaudeSource] = useState<{ repo: string; checkout: string; model: string; draft: string } | null>(null);
  useEffect(preloadWhenIdle, []);
  useEffect(() => {
    const mac = isTauri() && /Macintosh|Mac OS X/.test(navigator.userAgent);
    document.documentElement.classList.toggle("macos-window", mac);
    return () => document.documentElement.classList.remove("macos-window");
  }, []);
  useEffect(() => {
    if (!isTauri()) return;
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void import("@tauri-apps/api/event").then(({ listen }) => listen<string>("rig://menu", ({ payload }) => {
      if (payload === "new-chat") wsRef.current.setActive(null);
      else if (payload === "new-project") { setPendingDraft(""); setPendingModel(""); setDialog("create"); }
      else if (payload === "clone-github") { setPendingDraft(""); setPendingModel(""); setDialog("clone"); }
      else if (payload === "open-project") void addProject(wsRef.current.openProject).catch(wsRef.current.report);
    })).then((off) => { if (disposed) off(); else unlisten = off; }).catch(wsRef.current.report);
    return () => { disposed = true; unlisten?.(); };
  }, []);
  const openChat = (project: Project, draft = "", model = "") => {
    if (model.startsWith("claude:")) { setClaudeSource({ repo: project.path, checkout: project.selected_checkout ?? project.path, model: model.slice(7), draft }); return; }
    const id = `chat:${encodeURIComponent(project.path)}:${encodeURIComponent(project.selected_checkout ?? project.path)}:${crypto.randomUUID()}`;
    setDrafts(old => ({ ...old, [id]: draft }));
    setModels(old => ({ ...old, [id]: model }));
    ws.openTab(id);
  };
  const create = (draft: string, model: string) => {
    if (!isTauri()) { ws.report(new Error("Creating a project is available in the desktop app.")); return; }
    setPendingDraft(draft);
    setPendingModel(model);
    setDialog("create");
  };
  const [sidebar, setSidebar] = usePaneSize({ id: "sidebar", initial: 260, min: 180, max: 480 });
  const [preview, setPreview] = usePaneSize({ id: "preview", initial: 340, min: 220, max: 720 });
  const [sidebarWidth, sidebarVisible] = usePanelWidth(sidebarOpen, sidebar);
  const [previewWidth, previewVisible] = usePanelWidth(previewOpen, preview);
  const sidebarWidthCss = useMotionTemplate`${sidebarWidth}px`;
  const previewWidthCss = useMotionTemplate`${previewWidth}px`;
  return (
    <motion.div className={`workspace ${sidebarOpen ? "workspace-sidebar-open" : ""} ${previewOpen ? "workspace-preview-open" : ""} ${ws.active ? "workspace-has-status" : ""}`} style={{ "--sidebar-width": sidebarWidthCss, "--preview-width": previewWidthCss } as React.CSSProperties}>
      <Toolbar paletteOpen={paletteOpen} setPaletteOpen={setPaletteOpen} sidebarOpen={sidebarOpen} sidebarWidth={sidebar} previewOpen={previewOpen} onToggleSidebar={() => setSidebarOpen(!sidebarOpen)} onTogglePreview={() => setPreviewOpen(!previewOpen)} onNewChat={() => ws.setActive(null)} onNewProject={() => create("", "")} />
      <div className="workspace-body">
        <motion.div className="workspace-side-panel" style={{ width: sidebarWidth, flex: "none", overflow: "hidden", visibility: sidebarVisible ? "visible" : "hidden" }} aria-hidden={!sidebarOpen} inert={!sidebarOpen}>
          <div className="pane" style={{ width: sidebar, height: "100%" }}>
          <Sidebar onSearch={() => setPaletteOpen(true)} />
          </div>
        </motion.div>
        {sidebarOpen && <Splitter axis="x" side={-1} size={sidebar} onSize={setSidebar} label="Resize the sidebar" />}
        <main className="main">
          {ws.error && (
            <div className="banner error" role="alert">
              <span>{ws.error}</span>
              <button className="link" onClick={ws.clearError}>
                Dismiss
              </button>
            </div>
          )}
          <Tabs initialDrafts={drafts} initialModels={models} onClaude={(repo, checkout, model, draft) => setClaudeSource({ repo, checkout, model, draft })} home={<Home projects={ws.projects} busy={ws.openingProject} onStart={(path, draft, model) => { const project = ws.projects.find(p => p.path === path); if (project) openChat(project, draft, model); }} onCreate={create} />} />
          <div style={{ display: ws.active ? "contents" : "none" }}><BottomDrawer /></div>
        </main>
        {previewOpen && <Splitter axis="x" side={1} size={preview} onSize={setPreview} label="Resize the preview" />}
        <motion.div className="workspace-side-panel" style={{ width: previewWidth, flex: "none", overflow: "hidden", visibility: previewVisible ? "visible" : "hidden" }} aria-hidden={!previewOpen} inert={!previewOpen}>
          <div className="pane" style={{ width: preview, height: "100%" }}>
          <PreviewPane />
          </div>
        </motion.div>
      </div>
      {ws.active && <StatusBar />}
      {dialog && <ProjectDialog mode={dialog} onClose={() => setDialog(null)} onCreated={async path => { const project = await ws.openProject(path); if (!project) throw new Error(`Project created at ${path}, but could not be opened. Use Project → Open Project to retry.`); openChat(project, pendingDraft, pendingModel); }} />}
      {claudeSource && <Suspense fallback={null}><NewAgentDialog repo={claudeSource.repo} initialCheckout={claudeSource.checkout} initialProvider="claude" initialClaudeModel={claudeSource.model} initialPrompt={claudeSource.draft} onClose={() => setClaudeSource(null)} /></Suspense>}
    </motion.div>
  );
}

// Resizing is immediate; only opening and closing the panel is animated.
function usePanelWidth(open: boolean, width: number) {
  const value = useMotionValue(open ? width : 0);
  const reduced = useReducedMotion();
  const [visible, setVisible] = useState(open);
  const previousOpen = useRef(open);
  useEffect(() => {
    const changed = previousOpen.current !== open;
    previousOpen.current = open;
    if (open) setVisible(true);
    if (!changed || reduced) { value.set(open ? width : 0); setVisible(open); return; }
    let cancelled = false;
    const controls = animate(value, open ? width : 0, { duration: 0.22, ease: [0.22, 1, 0.36, 1] });
    void controls.then(() => { if (!cancelled && !open) setVisible(false); });
    return () => { cancelled = true; controls.stop(); };
  }, [open, width, reduced, value]);
  return [value, open || visible] as const;
}

function useStoredPanel(key: string): [boolean, (value: boolean) => void] {
  const [open, setOpen] = useState(() => { try { return localStorage.getItem(key) === "open"; } catch { return false; } });
  const update = (value: boolean) => { setOpen(value); try { localStorage.setItem(key, value ? "open" : "closed"); } catch { /* private browsing */ } };
  return [open, update];
}
