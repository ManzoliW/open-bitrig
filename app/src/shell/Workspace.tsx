// The workspace layout:
//
//   ┌ Toolbar ──────────────────────────────────────────┐
//   ├ Sidebar │ Tabs (agents, builds)     │ Preview      ┤
//   │         ├ BottomDrawer ─────────────┤              │
//   └ StatusBar ────────────────────────────────────────┘
//
// Each region is one feature folder under src/features. This file only
// arranges them.

import { Suspense, useEffect, useLayoutEffect, useRef, useState } from "react";
import { ArrowLeft } from "lucide-react";
import { animate, motion, useMotionTemplate, useMotionValue, useReducedMotion } from "motion/react";
import { isTauri } from "@tauri-apps/api/core";
import type { RigClient } from "../lib/rpc";
import { Splitter, usePaneSize } from "../ui/Splitter";
import { hasOpenModal } from "../ui/modal";
import { Toolbar } from "../features/toolbar/Toolbar";
import { Sidebar } from "../features/sidebar/Sidebar";
import { PreviewPane } from "../features/preview/PreviewPane";
import { BottomDrawer } from "../features/drawer/BottomDrawer";
import { StatusBar } from "../features/statusbar/StatusBar";
import { Home } from "../features/home/Home";
import { SetupGate, useMacSetup } from "../features/onboarding/SetupGate";
import { ProjectDialog } from "../features/projects/ProjectDialog";
import { addProject } from "../features/sidebar/folders";
import { ChatLoginDialog, NewAgentDialog, OrgDialog } from "./lazy";
import type { Project } from "../proto/Project";
import { clearErrorNotifications, THREAD_TAB, WorkspaceProvider, useWorkspace } from "./store";
import { Tabs } from "./Tabs";
import { preloadWhenIdle } from "./lazy";
import { Toaster } from "../components/ui/sonner";

/** `onChatOpen` hears whether a shared chat has a tab; those outlive `client`. */
export function Workspace({ client, onChatOpen }: { client: RigClient; onChatOpen?: (open: boolean) => void }) {
  return (
    <WorkspaceProvider client={client}>
      <ChatTabs onOpen={onChatOpen} />
      <SetupGate><Layout /></SetupGate>
    </WorkspaceProvider>
  );
}

function ChatTabs({ onOpen }: { onOpen?: (open: boolean) => void }) {
  const open = useWorkspace().tabs.some((id) => id.startsWith(THREAD_TAB));
  useEffect(() => {
    onOpen?.(open);
    return () => onOpen?.(false);
  }, [open, onOpen]);
  return null;
}

function Layout() {
  useEffect(() => () => clearErrorNotifications(), []);
  const ws = useWorkspace();
  const defaultModel = useMacSetup()?.agent === "claude" ? "claude:default" : "";
  const wsRef = useRef(ws);
  const returnToChatRef = useRef<() => void>(() => {});
  wsRef.current = ws;
  const [sidebarPreference, setSidebarPreference] = useStoredPanel("rig.panel.sidebar");
  const [previewPreference, setPreviewPreference] = useStoredPanel("rig.panel.preview");
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [projectSelection, setProjectSelection] = useState({ path: "", request: 0 });
  const newChat = (path = "") => { setProjectSelection(old => ({ path, request: old.request + 1 })); ws.setActive(null); };
  const [dialog, setDialog] = useState<"create" | "clone" | null>(null);
  const [pendingDraft, setPendingDraft] = useState("");
  const [pendingModel, setPendingModel] = useState("");
  const [pendingEffort, setPendingEffort] = useState("");
  const [pendingPlan, setPendingPlan] = useState(false);
  const [plans, setPlans] = useState<Record<string, boolean>>({});
  const [efforts, setEfforts] = useState<Record<string, string>>({});
  const [models, setModels] = useState<Record<string, string>>({});
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const [chatWorktrees, setChatWorktrees] = useState<Record<string, { path: string; base_commit: string }>>({});
  useEffect(() => {
    setChatWorktrees(old => {
      const entries = Object.entries(old).filter(([id]) => ws.tabs.includes(id));
      return entries.length === Object.keys(old).length ? old : Object.fromEntries(entries);
    });
  }, [ws.tabs]);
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
      if (hasOpenModal()) return;
      if (payload === "new-chat") { returnToChatRef.current(); setProjectSelection(old => ({ path: "", request: old.request + 1 })); wsRef.current.setActive(null); }
      else if (payload === "new-project" || payload === "clone-github") {
        setPendingDraft("");
        setPendingModel(defaultModel);
        setPendingEffort("");
        setPendingPlan(false);
        setDialog(payload === "new-project" ? "create" : "clone");
      }
      else if (payload === "open-project") void addProject(wsRef.current.openProject).catch(wsRef.current.report);
    })).then((off) => { if (disposed) off(); else unlisten = off; }).catch(wsRef.current.report);
    return () => { disposed = true; unlisten?.(); };
  }, [defaultModel]);
  const openChat = (project: Project, draft = "", model = "", effort = "", plan = false) => {
    if (model.startsWith("claude:")) { setClaudeSource({ repo: project.path, checkout: project.selected_checkout ?? project.path, model: model.slice(7), draft }); return; }
    const id = `chat:${encodeURIComponent(project.path)}:${encodeURIComponent(project.selected_checkout ?? project.path)}:${crypto.randomUUID()}`;
    setDrafts(old => ({ ...old, [id]: draft }));
    setModels(old => ({ ...old, [id]: model }));
    setEfforts(old => ({ ...old, [id]: effort }));
    setPlans(old => ({ ...old, [id]: plan }));
    ws.openTab(id);
  };
  const create = (draft: string, model: string, effort = "", plan = false) => {
    if (!isTauri()) { ws.report(new Error("Creating a project is available in the desktop app.")); return; }
    setPendingDraft(draft);
    setPendingModel(model);
    setPendingEffort(effort);
    setPendingPlan(plan);
    setDialog("create");
  };
  const [sidebar, setSidebar] = usePaneSize({ id: "sidebar", initial: 260, min: 180, max: 480 });
  const [preview, setPreview] = usePaneSize({ id: "preview", initial: 340, min: 220, max: 720 });
  const workspaceRef = useRef<HTMLDivElement>(null);
  const [availableWidth, setAvailableWidth] = useState(() => window.innerWidth);
  const measuredWidth = useRef(window.innerWidth);
  const pendingPanelFocus = useRef<{ panel: "sidebar" | "preview"; element: Element } | null>(null);
  useLayoutEffect(() => {
    const element = workspaceRef.current;
    if (!element) return;
    const update = () => {
      const width = element.clientWidth;
      if (width === measuredWidth.current) return;
      measuredWidth.current = width;
      const active = document.activeElement;
      const panel = active?.closest('.workspace-side-panel--sidebar, .splitter-x[data-side="-1"]') ? "sidebar" : active?.closest('.workspace-side-panel--preview, #preview-header-slot, .splitter-x[data-side="1"]') ? "preview" : null;
      pendingPanelFocus.current = panel && active ? { panel, element: active } : null;
      setAvailableWidth(width);
    };
    update();
    const observer = new ResizeObserver(update);
    observer.observe(element);
    return () => observer.disconnect();
  }, []);
  type Panel = "sidebar" | "preview";
  const [mediumPanel, setMediumPanel] = useState<Panel | null>(() => previewPreference ? "preview" : sidebarPreference ? "sidebar" : null);
  const [compactPanel, setCompactPanel] = useState<Panel | null>(null);
  const [forcedCompact, setForcedCompact] = useState(false);
  const lastPanel = useRef<Panel>(previewPreference ? "preview" : "sidebar");
  const opener = useRef<HTMLElement | null>(null);
  const explicitCompact = useRef(false);
  // The composer needs room for the editor and its controls alongside a pane.
  const chatMinimum = 520;
  const space = 32;
  const wide = availableWidth >= chatMinimum + space + sidebar + preview;
  const mode = wide ? "wide" : availableWidth >= chatMinimum + space + 180 && !forcedCompact ? "medium" : "compact";
  const previousMode = useRef(mode);
  useLayoutEffect(() => {
    const previous = previousMode.current;
    previousMode.current = mode;
    if (previous === mode) return;
    if (mode === "medium" && previous === "wide") {
      let choice: Panel | null = sidebarPreference && previewPreference ? lastPanel.current : sidebarPreference ? "sidebar" : previewPreference ? "preview" : null;
      if (choice === "preview" && availableWidth < chatMinimum + space + 220) choice = sidebarPreference ? "sidebar" : null;
      setMediumPanel(choice);
    }
    if (mode === "compact" && previous !== "compact") {
      if (!explicitCompact.current) setCompactPanel(null);
      explicitCompact.current = false;
    }
  }, [mode, sidebarPreference, previewPreference, availableWidth]);
  useLayoutEffect(() => {
    if (mode === "medium" && mediumPanel === "preview" && availableWidth < chatMinimum + space + 220) setMediumPanel(sidebarPreference ? "sidebar" : null);
    if (forcedCompact && availableWidth >= chatMinimum + space + 220) setForcedCompact(false);
  }, [mode, mediumPanel, availableWidth, forcedCompact, sidebarPreference]);
  const sidebarOpen = mode === "wide" ? sidebarPreference : mode === "medium" ? mediumPanel === "sidebar" : compactPanel === "sidebar";
  const previewOpen = mode === "wide" ? previewPreference : mode === "medium" ? mediumPanel === "preview" : compactPanel === "preview";
  const visiblePanels = useRef({ sidebar: sidebarOpen, preview: previewOpen });
  visiblePanels.current = { sidebar: sidebarOpen, preview: previewOpen };
  useLayoutEffect(() => {
    const pending = pendingPanelFocus.current;
    if (!pending) return;
    const frame = requestAnimationFrame(() => {
      if (pendingPanelFocus.current !== pending) return;
      pendingPanelFocus.current = null;
      if (visiblePanels.current[pending.panel] || !document.hasFocus()) return;
      if (document.activeElement !== pending.element && document.activeElement !== document.body) return;
      const main = workspaceRef.current?.querySelector<HTMLElement>("main.main");
      const input = Array.from(main?.querySelectorAll<HTMLElement>("textarea:not(:disabled)") ?? []).find(node => node.getClientRects().length > 0 && !node.closest("[inert]"));
      (input ?? main)?.focus({ preventScroll: true });
    });
    return () => cancelAnimationFrame(frame);
  }, [availableWidth]);
  const returnToChat = () => {
    setCompactPanel(null);
    if (forcedCompact) { setForcedCompact(false); setMediumPanel(null); }
    const target = opener.current;
    requestAnimationFrame(() => { if (target?.isConnected) target.focus(); });
  };
  returnToChatRef.current = returnToChat;
  const togglePanel = (panel: Panel, forceOpen = false) => {
    const currentlyOpen = panel === "sidebar" ? sidebarOpen : previewOpen;
    if (mode === "wide") {
      if (panel === "sidebar") setSidebarPreference(forceOpen || !currentlyOpen);
      else setPreviewPreference(forceOpen || !currentlyOpen);
    } else if (mode === "medium") {
      const next = forceOpen || !currentlyOpen ? panel : null;
      if (next) {
        opener.current = document.querySelector<HTMLElement>(panel === "sidebar" ? ".sidebar-toggle" : ".preview-toggle");
        if (availableWidth < chatMinimum + space + (panel === "preview" ? 220 : 180)) { explicitCompact.current = true; setForcedCompact(true); setCompactPanel(panel); }
      }
      setMediumPanel(next);
    } else if (forceOpen || !currentlyOpen) {
      opener.current = document.querySelector<HTMLElement>(panel === "sidebar" ? ".sidebar-toggle" : ".preview-toggle");
      setCompactPanel(panel);
      setMediumPanel(panel);
      if (forcedCompact && panel === "sidebar" && availableWidth >= chatMinimum + space + 180) setForcedCompact(false);
    } else returnToChat();
    if (forceOpen || !currentlyOpen) lastPanel.current = panel;
  };
  const toggleRef = useRef(togglePanel);
  toggleRef.current = togglePanel;
  useEffect(() => {
    const showProject = () => toggleRef.current("sidebar", true);
    const showFiles = () => toggleRef.current("preview", true);
    window.addEventListener("rig:show-project", showProject);
    window.addEventListener("rig:search-files", showFiles);
    return () => { window.removeEventListener("rig:show-project", showProject); window.removeEventListener("rig:search-files", showFiles); };
  }, []);
  useEffect(() => {
    if (mode !== "compact" || !compactPanel) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented || hasOpenModal()) return;
      event.preventDefault();
      returnToChat();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [mode, compactPanel]);
  const usableSidebar = mode === "medium" ? Math.min(sidebar, Math.max(180, availableWidth - chatMinimum - space)) : sidebar;
  const usablePreview = mode === "medium" ? Math.min(preview, Math.max(220, availableWidth - chatMinimum - space)) : preview;
  // The toolbar drops labels by the room beside the panels, not the window.
  const chatWidth = availableWidth - (sidebarOpen ? usableSidebar : 0) - (previewOpen ? usablePreview : 0);
  const chatRoom = mode === "compact" ? undefined : chatWidth < 640 ? "narrow" : chatWidth < 740 ? "snug" : undefined;
  const [sidebarWidth, sidebarVisible] = usePanelWidth(sidebarOpen, usableSidebar, mode !== "wide");
  const [previewWidth, previewVisible] = usePanelWidth(previewOpen, usablePreview, mode !== "wide");
  const sidebarWidthCss = useMotionTemplate`${sidebarWidth}px`;
  const previewWidthCss = useMotionTemplate`${previewWidth}px`;
  return (
    <motion.div ref={workspaceRef} data-workspace-mode={mode} data-chat-room={chatRoom} data-compact-view={compactPanel ?? "chat"} onPointerDownCapture={event => { if (!(event.target instanceof Element)) return; if (event.target.closest('#preview-header-slot, .splitter-x[data-side="1"]')) lastPanel.current = "preview"; else if (event.target.closest('.splitter-x[data-side="-1"]')) lastPanel.current = "sidebar"; }} onFocusCapture={event => { if (!(event.target instanceof Element)) return; if (event.target.closest('#preview-header-slot, .splitter-x[data-side="1"]')) lastPanel.current = "preview"; else if (event.target.closest('.splitter-x[data-side="-1"]')) lastPanel.current = "sidebar"; }} className={`workspace ${sidebarOpen ? "workspace-sidebar-open" : ""} ${previewOpen ? "workspace-preview-open" : ""} ${ws.active ? "workspace-has-status" : ""}`} style={{ "--sidebar-width": sidebarWidthCss, "--preview-width": previewWidthCss } as React.CSSProperties}>
      <Toolbar paletteOpen={paletteOpen} setPaletteOpen={setPaletteOpen} sidebarOpen={sidebarOpen} sidebarWidth={sidebar} previewOpen={previewOpen} onToggleSidebar={() => togglePanel("sidebar")} onTogglePreview={() => togglePanel("preview")} onNewChat={() => { if (mode === "compact") returnToChat(); newChat(); }} onNewProject={() => create("", defaultModel)} />
      <div className="workspace-body">
        {mode === "compact" && compactPanel && <button type="button" className="workspace-back-to-chat" aria-label="Back to chat" onClick={returnToChat}><ArrowLeft size={16} aria-hidden="true" /> Back to chat</button>}
        <motion.div className="workspace-side-panel workspace-side-panel--sidebar" style={{ width: sidebarWidth, flex: "none", overflow: "hidden", visibility: sidebarVisible ? "visible" : "hidden" }} aria-hidden={!sidebarOpen} inert={!sidebarOpen} onPointerDownCapture={() => { lastPanel.current = "sidebar"; }} onFocusCapture={() => { lastPanel.current = "sidebar"; }}>
          <div className="pane" style={{ width: mode === "compact" ? "100%" : usableSidebar, height: "100%" }}>
          <Sidebar onSearch={() => setPaletteOpen(true)} onNew={path => { if (mode === "compact") returnToChat(); newChat(path); }} />
          </div>
        </motion.div>
        {sidebarOpen && mode !== "compact" && <Splitter axis="x" side={-1} size={usableSidebar} onSize={value => setSidebar(Math.min(value, availableWidth - chatMinimum - space - (previewOpen ? usablePreview : 0)))} label="Resize the sidebar" />}
        <main className="main" tabIndex={-1} aria-hidden={mode === "compact" && !!compactPanel} inert={mode === "compact" && !!compactPanel}>
          <Tabs initialDrafts={drafts} initialModels={models} initialEfforts={efforts} initialPlans={plans} onWorktree={(id, info) => { if (info) setChatWorktrees(old => ({ ...old, [id]: info })); }} onClaude={(repo, checkout, model, draft) => setClaudeSource({ repo, checkout, model, draft })} home={<Home projects={ws.projects} projectSelection={projectSelection} busy={ws.openingProject} onStart={(path, draft, model, effort, plan) => { const project = ws.projects.find(p => p.path === path); if (project) openChat(project, draft, model, effort, plan); }} onCreate={create} />} />
          <div style={{ display: ws.active ? "contents" : "none" }}><BottomDrawer /></div>
        </main>
        {previewOpen && mode !== "compact" && <Splitter axis="x" side={1} size={usablePreview} onSize={value => setPreview(Math.min(value, availableWidth - chatMinimum - space - (sidebarOpen ? usableSidebar : 0)))} label="Resize the preview" />}
        <motion.div className="workspace-side-panel workspace-side-panel--preview" style={{ width: previewWidth, flex: "none", overflow: "hidden", visibility: previewVisible ? "visible" : "hidden" }} aria-hidden={!previewOpen} inert={!previewOpen} onPointerDownCapture={() => { lastPanel.current = "preview"; }} onFocusCapture={() => { lastPanel.current = "preview"; }}>
          <div className="pane" style={{ width: mode === "compact" ? "100%" : usablePreview, height: "100%" }}>
          <PreviewPane chatId={ws.active?.startsWith("chat:") ? ws.active : null} worktree={ws.active ? chatWorktrees[ws.active]?.path ?? null : null} />
          </div>
        </motion.div>
      </div>
      {ws.active && <StatusBar />}
      {ws.orgOpen && <Suspense fallback={null}><OrgDialog /></Suspense>}
      {ws.signingIn && <Suspense fallback={null}><ChatLoginDialog provider={ws.signingIn} onClose={() => ws.signIn(null)} /></Suspense>}
      <Toaster />
      {dialog && <ProjectDialog mode={dialog} onClose={() => setDialog(null)} onCreated={async path => { const project = await ws.openProject(path); if (!project) throw new Error(`Project created at ${path}, but could not be opened. Use Project → Open Project to retry.`); openChat(project, pendingDraft, pendingModel, pendingEffort, pendingPlan); }} />}
      {claudeSource && <Suspense fallback={null}><NewAgentDialog repo={claudeSource.repo} initialCheckout={claudeSource.checkout} initialProvider="claude" initialClaudeModel={claudeSource.model} initialPrompt={claudeSource.draft} onClose={() => setClaudeSource(null)} /></Suspense>}
    </motion.div>
  );
}

// Resizing is immediate; only opening and closing the panel is animated.
function usePanelWidth(open: boolean, width: number, instant = false) {
  const value = useMotionValue(open ? width : 0);
  const reduced = useReducedMotion();
  const [visible, setVisible] = useState(open);
  const previousOpen = useRef(open);
  useLayoutEffect(() => {
    const changed = previousOpen.current !== open;
    previousOpen.current = open;
    if (open) setVisible(true);
    if (!changed || reduced || instant) { value.set(open ? width : 0); setVisible(open); return; }
    let cancelled = false;
    const controls = animate(value, open ? width : 0, { duration: 0.22, ease: [0.22, 1, 0.36, 1] });
    void controls.then(() => { if (!cancelled && !open) setVisible(false); });
    return () => { cancelled = true; controls.stop(); };
  }, [open, width, reduced, instant, value]);
  return [value, open || visible] as const;
}

function useStoredPanel(key: string): [boolean, (value: boolean) => void] {
  const [open, setOpen] = useState(() => { try { return localStorage.getItem(key) === "open"; } catch { return false; } });
  const update = (value: boolean) => { setOpen(value); try { localStorage.setItem(key, value ? "open" : "closed"); } catch { /* private browsing */ } };
  return [open, update];
}
