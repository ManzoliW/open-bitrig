// The top bar: project, folder, scheme (or Gradle module), run target and
// configuration, then Run / Build / Stop and the newest job's status. It
// also owns the command palette and the global shortcuts.

import { Suspense, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { isTauri } from "@tauri-apps/api/core";
import {
  Bot,
  CircleCheck,
  CircleSlash,
  CircleX,
  Folder,
  Hammer,
  LoaderCircle,
  Moon,
  PanelLeft,
  PanelRight,
  Play,
  Plus,
  RefreshCw,
  Search,
  Smartphone,
  Square,
  Sun,
  Users,
  X,
} from "lucide-react";
import { sortedJobs, type JobState } from "../../lib/jobs";
import { DUO_TARGET, joinPath, machinesFor, runTarget, targetAvailable, targetName } from "../../lib/targets";
import { requestFold } from "../preview/duoEvents";
import { BUILD_TAB, THREAD_TAB, useWorkspace } from "../../shell/store";
import type { Command } from "../palette/Palette";
import { Palette } from "../../shell/lazy";
import { notificationsCommand } from "../palette/notifications";
// Packaging (decision 011): desktop-app commands.
import { desktopCommands } from "../desktop/DesktopItems";
import { addProject } from "../sidebar/folders";
import {
  chooseSource,
  isAndroid,
  loadProject,
  loadSelection,
  pickProject,
  projectAgents,
  projectJobs,
  runningJob,
  saveProject,
  saveSelection,
  sourceRoot,
  type Selection,
  type SourcePick,
} from "./selection";
import { foldKeyLabel, isMac, keyLabel, shortcutFor, shortcutLabel } from "./shortcuts";
import { currentTheme, setTheme, themePreference, toggleTheme, type Theme } from "./theme";
import { useSchemes } from "./useSchemes";
import "./toolbar.css";
import { hasOpenModal } from "../../ui/modal";
import { IconTooltip } from "../../components/ui/icon-tooltip";
import { MacSettings } from "../onboarding/MacSettings";

// The saved theme is applied in main.tsx, before the connection screen paints.

const ICON = 15;

export function Toolbar({ paletteOpen, setPaletteOpen, sidebarOpen, previewOpen, onToggleSidebar, onTogglePreview, onNewChat, onNewProject }: {
  paletteOpen: boolean; setPaletteOpen: React.Dispatch<React.SetStateAction<boolean>>; sidebarOpen: boolean; sidebarWidth: number; previewOpen: boolean; onToggleSidebar: () => void; onTogglePreview: () => void; onNewChat: () => void; onNewProject: () => void;
}) {
  const ws = useWorkspace();
  const mac = useMemo(() => isMac(), []);

  // --- The selection, remembered per project ---
  const paths = ws.projects.map((p) => p.path);
  const [wanted, setWanted] = useState(loadProject);
  const project = pickProject(paths, wanted);
  const [edits, setEdits] = useState<Record<string, Selection>>({});
  useEffect(() => {
    const sync = (event: Event) => {
      const path = (event as CustomEvent<string>).detail;
      if (typeof path === "string") setEdits(old => ({ ...old, [path]: loadSelection(path) }));
    };
    window.addEventListener("rig:build-settings-changed", sync);
    return () => window.removeEventListener("rig:build-settings-changed", sync);
  }, []);
  const sel: Selection | null = project ? (edits[project] ?? loadSelection(project)) : null;
  const update = (patch: Partial<Selection>) => {
    if (!project || !sel) return;
    const next = { ...sel, ...patch };
    setEdits((e) => ({ ...e, [project]: next }));
    saveSelection(project, next);
  };
  const syncedTab = useRef<{ id: string | null; done: boolean }>({ id: null, done: false });
  const chooseProject = useCallback((path: string) => {
    syncedTab.current.done = true;
    setWanted(path);
    saveProject(path);
  }, []);

  // An activated chat or agent belongs to a repository. Synchronize once per
  // tab activation, including when agent metadata arrives after the tab; later
  // refreshes must not undo a deliberate choice in Build settings.
  useLayoutEffect(() => {
    if (syncedTab.current.id !== ws.active) syncedTab.current = { id: ws.active, done: false };
    if (!ws.active || syncedTab.current.done || ws.active.startsWith(BUILD_TAB)) return;
    try {
      const repo = ws.active.startsWith("chat:")
        ? decodeURIComponent(ws.active.slice(5).split(":")[0])
        : ws.agents.find(agent => agent.id === ws.active)?.repo;
      if (repo) { chooseProject(repo); syncedTab.current.done = true; }
    } catch { syncedTab.current.done = true; /* Ignore malformed legacy tab identifiers. */ }
  }, [ws.active, ws.agents, chooseProject]);

  // --- Source: the main checkout or an agent's worktree ---
  // By default the worktree of the agent whose tab was shown last, so Run
  // after an agent's fix builds that fix.
  const [lastAgent, setLastAgent] = useState<string | null>(null);
  useEffect(() => {
    if (ws.active && !ws.active.startsWith(BUILD_TAB) && !ws.active.startsWith(THREAD_TAB)) setLastAgent(ws.active);
  }, [ws.active]);
  const [sourcePick, setSourcePick] = useState<SourcePick | null>(null);
  const agents = projectAgents(ws.agents, project);
  const source = chooseSource(ws.agents, project, lastAgent, sourcePick);
  const root = project ? sourceRoot(ws.agents, project, source) : null;

  const target = sel && targetAvailable(sel.target, ws.targets) ? sel.target : "";
  // Asked only when there is a choice; one that is gone is not kept.
  const machines = machinesFor(target, ws.node, ws.nodes);
  const node = sel && machines.length > 1 && machines.some((m) => m.name === sel.node) ? sel.node : "";
  // With no target picked rigd goes by the folder, then prefers a Mac.
  const android =
    isAndroid(target) ||
    (target === "" && !ws.targets.includes("ios-sim") && ws.targets.some(isAndroid));
  // Build is xcodebuild on a Mac; only an Android target rules it out.
  const canBuild = !isAndroid(target);
  const path = root && sel ? joinPath(root, sel.folder) : null;
  const schemes = useSchemes(ws.client, android ? null : path, node, ws.targets.includes("ios-sim"));

  // --- Actions ---
  const [starting, setStarting] = useState<"run" | "build" | null>(null);
  const running = runningJob(ws.jobs, project, ws.agents);
  const newest: JobState | null = projectJobs(ws.jobs, project, ws.agents)[0] ?? null;

  const start = useCallback(
    async (kind: "run" | "build") => {
      if (!path || !sel || starting) return;
      setStarting(kind);
      const options = {
        scheme: sel.scheme,
        destination: "",
        configuration: sel.configuration,
        node,
        // The emulated iPhone Duo is an iOS run on two simulators.
        ...runTarget(target),
      };
      await (kind === "run" ? ws.run(path, options) : ws.build(path, options));
      setStarting(null);
    },
    [path, sel, starting, target, node, ws],
  );
  const run = () => void start("run");
  const build = () => {
    if (canBuild) void start("build");
  };
  const stop = () => {
    if (running) void ws.cancelJob(running.info.id);
  };

  // --- Theme and palette ---
  const [theme, setThemeState] = useState<Theme>(currentTheme);
  const flipTheme = () => setThemeState(toggleTheme());
  useEffect(() => {
    const media = window.matchMedia("(prefers-color-scheme: light)");
    const update = () => setThemeState(currentTheme());
    media.addEventListener("change", update);
    window.addEventListener("rig:theme-changed", update);
    return () => {
      media.removeEventListener("change", update);
      window.removeEventListener("rig:theme-changed", update);
    };
  }, []);
  const palette = paletteOpen;
  const setPalette = setPaletteOpen;

  // Workspace opens the right panel for this, and its Files tab takes the focus.
  const searchFiles = () => { window.dispatchEvent(new Event("rig:search-files")); };

  // Shortcuts, in the capture phase so a terminal does not see Ctrl+K.
  const actions = useRef({ run, build, stop, fold: requestFold, newChat: onNewChat, sidebar: onToggleSidebar, search: searchFiles });
  actions.current = { run, build, stop, fold: requestFold, newChat: onNewChat, sidebar: onToggleSidebar, search: searchFiles };
  const paletteRef = useRef(palette);
  paletteRef.current = palette;
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const inTerminal = e.target instanceof Element && e.target.closest(".xterm") !== null;
      const hit = shortcutFor(e, mac, inTerminal);
      if (!hit) return;
      if (hasOpenModal(true)) { e.preventDefault(); e.stopPropagation(); return; }
      if (e.repeat || (paletteRef.current && hit !== "palette")) return;
      // Tauri's Project menu already owns Cmd/Ctrl+N; let its native
      // accelerator dispatch the action once. Browsers use this handler.
      if (hit === "newChat" && isTauri()) return;
      e.preventDefault();
      e.stopPropagation();
      if (hit === "palette") setPalette((p) => !p);
      else actions.current[hit]();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [mac]);

  // Built only while the palette is open.
  const commands = (): Command[] => {
    const list: Command[] = [];
    list.push({ id: "new", label: "New", icon: <Plus size={14} />, children: [
      { id: "new-chat", label: "New chat", hint: shortcutLabel("newChat", mac), icon: <Plus size={14} />, run: onNewChat },
      { id: "new-project", label: "New project", icon: <Folder size={14} />, run: onNewProject },
    ] });
    list.push({ id: "toggle-sidebar", label: sidebarOpen ? "Hide sidebar" : "Show sidebar", hint: shortcutLabel("sidebar", mac), icon: <PanelLeft size={14} />, run: onToggleSidebar });
    list.push({ id: "toggle-preview", label: previewOpen ? "Hide preview" : "Show preview", icon: <PanelRight size={14} />, run: onTogglePreview });
    if (ws.active) list.push({ id: "search-files", label: "Search files", hint: shortcutLabel("search", mac), icon: <Search size={14} />, run: searchFiles });
    if (project) {
      list.push({ id: "run", label: "Run", hint: keyLabel("r", mac), icon: <Play size={14} />, run });
      if (canBuild)
        list.push({ id: "build", label: "Build", hint: shortcutLabel("build", mac), icon: <Hammer size={14} />, run: build });
    }
    // The preview of an emulated iPhone Duo run listens for this.
    if (sortedJobs(ws.jobs).some((j) => j.info.kind === "run" && j.info.duo))
      list.push({ id: "duo-fold", label: "Fold / Unfold iPhone Duo", hint: foldKeyLabel(mac), icon: <Smartphone size={14} />, run: requestFold });
    if (running)
      list.push({ id: "stop", label: `Stop ${running.info.title}`, hint: keyLabel(".", mac), icon: <Square size={14} />, run: stop });
    for (const p of ws.projects) {
      list.push({
        id: "project:" + p.path,
        label: `Switch to project ${p.name}`,
        hint: "Project",
        icon: <Folder size={14} />,
        run: () => { chooseProject(p.path); window.dispatchEvent(new CustomEvent("rig:show-project", { detail: p.path })); },
      });
    }
    for (const a of ws.agents) {
      list.push({
        id: "agent:" + a.id,
        label: `Open agent ${a.cmd} · ${a.branch}`,
        hint: a.status.state === "running" ? "Agent · running" : "Agent",
        icon: <Bot size={14} />,
        run: () => ws.openTab(a.id),
      });
    }
    for (const j of sortedJobs(ws.jobs).slice(0, 20)) {
      list.push({
        id: "job:" + j.info.id,
        label: `Open ${j.info.kind} ${j.info.title}`,
        hint: statusLabel(j),
        icon: <Hammer size={14} />,
        run: () => ws.openTab(BUILD_TAB + j.info.id),
      });
    }
    if (ws.active) {
      const active = ws.active;
      list.push({ id: "close-tab", label: "Close tab", icon: <X size={14} />, run: () => ws.closeTab(active) });
    }
    list.push({
      id: "add-project",
      label: "Add project…",
      icon: <Plus size={14} />,
      // The folder picker in the desktop app, the path input in a browser.
      run: () => void addProject(ws.openProject),
    });
    if (!android && schemes.list !== null)
      list.push({ id: "schemes", label: "Refresh schemes", icon: <RefreshCw size={14} />, run: schemes.reload });
    list.push({
      id: "theme",
      label: `Toggle theme (${theme === "dark" ? "light" : "dark"})`,
      icon: theme === "dark" ? <Sun size={14} /> : <Moon size={14} />,
      run: flipTheme,
    });
    if (themePreference() !== "system") list.push({
      id: "theme-system", label: "Use system theme", hint: "Appearance", icon: <Smartphone size={14} />,
      run: () => { setTheme("system"); setThemeState(currentTheme()); },
    });
    if (ws.org) list.push({
      id: "organization", label: "Members and machines", hint: ws.org.org, icon: <Users size={14} />,
      run: () => ws.setOrgOpen(true),
    });
    list.push(notificationsCommand());
    // Packaging (decision 011): updates and start at login, desktop app only.
    list.push(...desktopCommands());
    return list;
  };

  const noProject = !project || !sel;
  return (
    <header className={`toolbar ${sidebarOpen ? "sidebar-open" : ""}`} data-tauri-drag-region>
      {mac && isTauri() && <span className="window-controls-space" data-tauri-drag-region aria-hidden="true" />}
      <IconTooltip label={`${sidebarOpen ? "Hide sidebar" : "Show sidebar"} (${shortcutLabel("sidebar", mac)})`}><button className="tb-button tb-icon panel-toggle sidebar-toggle" aria-label={sidebarOpen ? "Hide sidebar" : "Show sidebar"} aria-keyshortcuts={mac ? "Meta+B" : "Control+B"} aria-pressed={sidebarOpen} onClick={onToggleSidebar}><PanelLeft size={17} /></button></IconTooltip>
      {ws.active && <IconTooltip label={`New chat (${shortcutLabel("newChat", mac)})`}><button className="tb-button tb-new" onClick={onNewChat} aria-label="New chat" aria-keyshortcuts={mac ? "Meta+N" : "Control+N"}><Plus size={16} /></button></IconTooltip>}
      <span className="toolbar-title" data-tauri-drag-region>{ws.active ? (project ? ws.projects.find(p => p.path === project)?.name : "OpenBitRig") : "New chat"}</span>

      {ws.active && <details className="tb-configuration">
        <summary title="Build and run settings"><Hammer size={14} /> <span>Build settings</span></summary>
      <div className="tb-popover" role="group" aria-label="What to run">
        <select
          className="tb-select tb-project"
          aria-label="Project"
          title={project ?? "Add a project in the sidebar"}
          value={project ?? ""}
          disabled={ws.projects.length === 0}
          onChange={(e) => chooseProject(e.target.value)}
        >
          {ws.projects.length === 0 && <option value="">No project</option>}
          {ws.projects.map((p) => (
            <option key={p.path} value={p.path}>
              {p.name}
            </option>
          ))}
        </select>
        {agents.length > 0 && project && (
          <select
            className="tb-select tb-source"
            aria-label="Source"
            title={`What Run and Build use: ${root}`}
            value={source}
            onChange={(e) => setSourcePick({ project, agent: e.target.value, context: lastAgent })}
          >
            <option value="">Main checkout</option>
            {agents.map((a) => (
              <option key={a.id} value={a.id}>
                {`${a.cmd} · ${a.branch}`}
              </option>
            ))}
          </select>
        )}
        <FolderField
          key={project ?? ""}
          value={sel?.folder ?? ""}
          disabled={noProject}
          onCommit={(folder) => update({ folder, scheme: "" })}
        />
        {android ? (
          <input
            className="tb-input tb-module"
            aria-label="Module"
            title="The Gradle module to run (automatic: the app module)"
            placeholder="app module"
            value={sel?.scheme ?? ""}
            disabled={noProject}
            spellCheck={false}
            onChange={(e) => update({ scheme: e.target.value })}
          />
        ) : (
          <SchemePicker
            value={sel?.scheme ?? ""}
            schemes={schemes.list?.schemes ?? []}
            error={schemes.error}
            loading={schemes.loading}
            disabled={noProject}
            onChange={(scheme) => update({ scheme })}
            onReload={schemes.reload}
          />
        )}
        <select
          className="tb-select"
          aria-label="Run target"
          title="Where Run installs and launches the app"
          value={target}
          disabled={noProject}
          onChange={(e) => update({ target: e.target.value })}
        >
          <option value="">Automatic target</option>
          {ws.targets.map((t) => (
            <option key={t} value={t}>
              {targetName(t)}
            </option>
          ))}
          {ws.targets.includes("ios-sim") && (
            <option value={DUO_TARGET} title="Two simulators stand in for its cover and inner displays; layout only">
              {targetName(DUO_TARGET)}
            </option>
          )}
        </select>
        {machines.length > 1 && (
          <select
            className="tb-select"
            aria-label="Machine"
            title="The machine that builds and runs the app"
            value={node}
            disabled={noProject}
            onChange={(e) => update({ node: e.target.value })}
          >
            <option value="">Automatic machine</option>
            {machines.map((m) => (
              <option key={m.name} value={m.name}>
                {m.label}
              </option>
            ))}
          </select>
        )}
        <select
          className="tb-select"
          aria-label="Configuration"
          value={sel?.configuration ?? "Debug"}
          disabled={noProject}
          onChange={(e) => update({ configuration: e.target.value === "Release" ? "Release" : "Debug" })}
        >
          <option>Debug</option>
          <option>Release</option>
        </select>
      </div>
      </details>}

      {previewOpen && ws.active && <div className="tb-group" role="group" aria-label="Actions">
        <button
          className="tb-button tb-run"
          aria-label="Run"
          title={`Build, install and launch on the target (${keyLabel("r", mac)})`}
          disabled={noProject || starting !== null}
          onClick={run}
        >
          {starting === "run" ? <LoaderCircle size={ICON} className="tb-spin" /> : <Play size={ICON} />}
          <span>Run</span>
        </button>
        <button
          className="tb-button"
          aria-label="Build"
          title={canBuild ? `Build with Xcode (${shortcutLabel("build", mac)})` : "Android builds as part of Run"}
          disabled={noProject || !canBuild || starting !== null}
          onClick={build}
        >
          {starting === "build" ? <LoaderCircle size={ICON} className="tb-spin" /> : <Hammer size={ICON} />}
          <span>Build</span>
        </button>
        <IconTooltip disabled={!running} label={running ? `Stop ${running.info.title} (${keyLabel(".", mac)})` : "Nothing running in this project"}><button
          className="tb-button tb-stop"
          aria-label="Stop"
          disabled={!running}
          onClick={stop}
        >
          <Square size={ICON - 2} fill="currentColor" />
        </button></IconTooltip>
      </div>}

      {newest && <JobBadge job={newest} onOpen={() => ws.openTab(BUILD_TAB + newest.info.id)} />}

      <span className="spacer" data-tauri-drag-region />

      {ws.active && <IconTooltip label={`Open commands (${shortcutLabel("palette", mac)})`}><button
        className="tb-button tb-palette"
        aria-label="Open palette"
        aria-keyshortcuts={mac ? "Meta+K" : "Control+K"}
        onClick={() => setPalette(true)}
      >
        <Search size={ICON - 1} />
        <kbd>{keyLabel("k", mac)}</kbd>
      </button></IconTooltip>}
      {ws.active && <IconTooltip label={theme === "dark" ? "Switch to the light theme" : "Switch to the dark theme"}><button
        className="tb-button tb-icon"
        aria-label={theme === "dark" ? "Switch to the light theme" : "Switch to the dark theme"}
        onClick={flipTheme}
      >
        {theme === "dark" ? <Sun size={ICON} /> : <Moon size={ICON} />}
      </button></IconTooltip>}
      <MacSettings />
      <div id="preview-header-slot" className="preview-header-slot" role="region" aria-label="Preview controls" aria-controls="preview-pane" inert={!previewOpen} aria-hidden={!previewOpen} />
      <IconTooltip label={previewOpen ? "Hide preview" : "Show preview"}><button className="tb-button tb-icon panel-toggle preview-toggle" aria-label={previewOpen ? "Hide preview" : "Show preview"} aria-pressed={previewOpen} onClick={onTogglePreview}><PanelRight size={17} /></button></IconTooltip>

      {/* Loaded on first open; the shortcut above lives in this chunk. */}
      {palette && (
        <Suspense fallback={null}>
          <Palette open commands={commands()} onClose={() => setPalette(false)} />
        </Suspense>
      )}
    </header>
  );
}

/** The folder inside the project, saved on Enter or when it loses focus. */
function FolderField({
  value,
  disabled,
  onCommit,
}: {
  value: string;
  disabled: boolean;
  onCommit: (folder: string) => void;
}) {
  const [draft, setDraft] = useState(value);
  useEffect(() => setDraft(value), [value]);
  const commit = () => {
    const folder = draft.trim().replace(/^[\\/.]+|[\\/]+$/g, "");
    setDraft(folder);
    if (folder !== value) onCommit(folder);
  };
  return (
    <label className="tb-folder" title="Folder inside the project with the .xcodeproj, Package.swift or gradlew">
      <Folder size={13} aria-hidden="true" />
      <input
        className="tb-input"
        aria-label="Folder"
        placeholder="project root"
        value={draft}
        disabled={disabled}
        spellCheck={false}
        onChange={(e) => setDraft(e.target.value)}
        onBlur={commit}
        onKeyDown={(e) => {
          if (e.key === "Enter") commit();
          if (e.key === "Escape") setDraft(value);
        }}
      />
    </label>
  );
}

function SchemePicker({
  value,
  schemes,
  error,
  loading,
  disabled,
  onChange,
  onReload,
}: {
  value: string;
  schemes: string[];
  error: string | null;
  loading: boolean;
  disabled: boolean;
  onChange: (scheme: string) => void;
  onReload: () => void;
}) {
  // A remembered scheme stays selectable before the list comes back.
  const options = value && !schemes.includes(value) ? [value, ...schemes] : schemes;
  return (
    <span className="tb-scheme">
      <select
        className="tb-select"
        aria-label="Scheme"
        title={error ? `Schemes not listed: ${error}` : "The Xcode scheme to build"}
        value={value}
        disabled={disabled}
        onChange={(e) => onChange(e.target.value)}
      >
        <option value="">Automatic scheme</option>
        {options.map((s) => (
          <option key={s} value={s}>
            {s}
          </option>
        ))}
      </select>
      <IconTooltip disabled={disabled || loading} label={error ? `Schemes not listed: ${error}. Try again` : "List the schemes again"}><button
        className="tb-button tb-icon tb-reload"
        aria-label="List schemes"
        disabled={disabled || loading}
        onClick={onReload}
      >
        <RefreshCw size={12} className={loading ? "tb-spin" : undefined} />
      </button></IconTooltip>
    </span>
  );
}

function statusLabel(job: JobState): string {
  const run = job.info.kind === "run";
  switch (job.info.status) {
    case "running":
      if (job.info.queued) return "Queued";
      return run ? "Running" : "Building";
    case "succeeded":
      return run ? "Exited" : "Succeeded";
    case "failed":
      return "Failed";
    case "cancelled":
      return run ? "Stopped" : "Cancelled";
  }
}

function JobBadge({ job, onOpen }: { job: JobState; onOpen: () => void }) {
  const { status, errors, warnings, title } = job.info;
  const icon =
    status === "running" ? (
      <LoaderCircle size={14} className="tb-spin" />
    ) : status === "succeeded" ? (
      <CircleCheck size={14} />
    ) : status === "failed" ? (
      <CircleX size={14} />
    ) : (
      <CircleSlash size={14} />
    );
  return (
    <button
      className={`tb-status ${status}`}
      title={`${title}: ${statusLabel(job)}. Open its tab`}
      aria-label={`Newest job: ${title}, ${statusLabel(job)}${errors ? `, ${errors} errors` : ""}`}
      onClick={onOpen}
    >
      {icon}
      <span className="tb-status-text">{statusLabel(job)}</span>
      {errors > 0 && <span className="tb-count error">{errors}</span>}
      {warnings > 0 && <span className="tb-count warning">{warnings}</span>}
    </button>
  );
}
