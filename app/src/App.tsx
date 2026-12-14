import { useCallback, useEffect, useMemo, useState } from "react";
import type { FormEvent } from "react";
import type { AgentInfo } from "./proto/AgentInfo";
import type { NodeInfo } from "./proto/NodeInfo";
import type { NodeListResult } from "./proto/NodeListResult";
import type { Project } from "./proto/Project";
import { RigClient } from "./lib/rpc";
import { findConnection, forgetToken, saveToken } from "./lib/connection";
import { AgentTerminal } from "./AgentTerminal";
import { BuildView, statusText } from "./BuildView";
import { sortedJobs, useJobs, type JobState } from "./lib/jobs";

/** Tabs show agents by id and builds as `build:<job id>`. */
const BUILD_TAB = "build:";

/** The agent list has no change notifications yet; poll it. */
const REFRESH_MS = 2000;

type Phase =
  | { kind: "connecting" }
  | { kind: "need-token"; url: string; error?: string }
  | { kind: "offline"; url: string; error: string }
  | { kind: "ready"; client: RigClient };

export function App() {
  const [phase, setPhase] = useState<Phase>({ kind: "connecting" });

  const connect = useCallback(async (tokenOverride?: string) => {
    setPhase({ kind: "connecting" });
    let url = "";
    try {
      const found = await findConnection();
      url = found.url;
      const token = tokenOverride ?? found.token;
      if (!token) {
        setPhase({ kind: "need-token", url });
        return;
      }
      const client = await RigClient.connect(url, token);
      if (tokenOverride) saveToken(tokenOverride);
      client.onClose((reason) => setPhase({ kind: "offline", url, error: reason }));
      setPhase({ kind: "ready", client });
    } catch (e) {
      const error = e instanceof Error ? e.message : String(e);
      if (/unauthorized/i.test(error)) {
        forgetToken();
        setPhase({ kind: "need-token", url, error: "rigd refused that token." });
      } else {
        setPhase({ kind: "offline", url, error });
      }
    }
  }, []);

  useEffect(() => {
    void connect();
    // A `rig ui` link opened in a tab already showing the UI changes only
    // the fragment, which does not reload the page.
    const onHash = () => {
      if (location.hash.includes("token=")) void connect();
    };
    window.addEventListener("hashchange", onHash);
    return () => window.removeEventListener("hashchange", onHash);
  }, [connect]);

  switch (phase.kind) {
    case "connecting":
      return <Centered>Connecting to rigd…</Centered>;
    case "need-token":
      return <TokenPrompt error={phase.error} onToken={(t) => void connect(t)} />;
    case "offline":
      return (
        <Centered>
          <h2>rigd is not reachable</h2>
          <p className="muted">
            {phase.url}: {phase.error}
          </p>
          <p>
            Start it with <code>rigd</code> in a terminal, then retry.
          </p>
          <button onClick={() => void connect()}>Retry</button>
        </Centered>
      );
    case "ready":
      return <Workspace client={phase.client} />;
  }
}

function Centered({ children }: { children: React.ReactNode }) {
  return <div className="centered">{children}</div>;
}

function TokenPrompt({ error, onToken }: { error?: string; onToken: (t: string) => void }) {
  const [token, setToken] = useState("");
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (token.trim()) onToken(token.trim());
  };
  return (
    <Centered>
      <h2>Connect to rigd</h2>
      <p>
        Run <code>rig ui</code> in a terminal to open this page signed in, or paste the
        token from <code>~/.rig/local-token</code>.
      </p>
      {error && <p className="error">{error}</p>}
      <form onSubmit={submit} className="row">
        <input
          autoFocus
          type="password"
          placeholder="64-character token"
          value={token}
          onChange={(e) => setToken(e.target.value)}
        />
        <button type="submit">Connect</button>
      </form>
    </Centered>
  );
}

function Workspace({ client }: { client: RigClient }) {
  const [node, setNode] = useState<NodeInfo | null>(null);
  const [nodes, setNodes] = useState<NodeListResult | null>(null);
  const [projects, setProjects] = useState<Project[]>([]);
  const [agents, setAgents] = useState<AgentInfo[]>([]);
  const [tabs, setTabs] = useState<string[]>([]);
  const [active, setActive] = useState<string | null>(null);
  const [selectedProject, setSelectedProject] = useState<string | null>(null);
  const [panel, setPanel] = useState<"preview" | "build">("preview");
  const [selectedJobs, setSelectedJobs] = useState<{ preview?: string; build?: string }>({});
  const [error, setError] = useState<string | null>(null);
  const { jobs, load } = useJobs(client);

  const refresh = useCallback(async () => {
    try {
      const [p, a, n, l] = await Promise.all([
        client.call("project.list", null),
        client.call("agent.list", null),
        client.call("node.info", null),
        client.call("node.list", null),
      ]);
      setProjects(p);
      setAgents(a);
      setNode(n);
      setNodes(l);
    } catch {
      // A closed socket switches the whole app to "offline".
    }
  }, [client]);

  useEffect(() => {
    void refresh();
    const timer = setInterval(() => void refresh(), REFRESH_MS);
    return () => clearInterval(timer);
  }, [refresh]);

  const report = (e: unknown) => setError(e instanceof Error ? e.message : String(e));

  const openTab = (id: string) => {
    if (id.startsWith(BUILD_TAB)) {
      const jobId = id.slice(BUILD_TAB.length);
      const kind = jobs[jobId]?.info.kind === "run" ? "preview" : "build";
      setPanel(kind);
      setSelectedJobs((previous) => ({ ...previous, [kind]: jobId }));
      return;
    }
    setTabs((t) => (t.includes(id) ? t : [...t, id]));
    setActive(id);
    const agent = agents.find((item) => item.id === id);
    if (agent) setSelectedProject(agent.repo);
  };
  const closeTab = (id: string) => {
    const rest = tabs.filter((x) => x !== id);
    setTabs(rest);
    if (active === id) {
      const next = rest[rest.length - 1] ?? null;
      setActive(next);
      const nextAgent = agents.find((agent) => agent.id === next);
      if (nextAgent) setSelectedProject(nextAgent.repo);
    }
  };

  const openProject = async (path: string) => {
    try {
      const project = await client.call("project.open", { path });
      setError(null);
      await refresh();
      setSelectedProject(project.path);
      setActive(null);
    } catch (e) {
      report(e);
    }
  };
  const closeProject = async (path: string) => {
    try {
      await client.call("project.close", { path });
      await refresh();
      if (selectedProject === path) setSelectedProject(null);
    } catch (e) {
      report(e);
    }
  };
  const spawn = async (repo: string, cmd: string, branch: string, args: string) => {
    try {
      const agent = await client.call("agent.spawn", {
        cmd,
        repo,
        args: args.trim() ? args.trim().split(/\s+/) : [],
        branch: branch.trim() || undefined,
      });
      setError(null);
      setSelectedProject(agent.repo);
      await refresh();
      openTab(agent.id);
      return true;
    } catch (e) {
      report(e);
      return false;
    }
  };
  const build = async (path: string, options: BuildChoice) => {
    try {
      const job = await client.call("build.start", {
        path,
        scheme: options.scheme.trim() || undefined,
        destination: options.destination || undefined,
        configuration: options.configuration,
      });
      setError(null);
      setPanel("build");
      setSelectedJobs((previous) => ({ ...previous, build: job.id }));
      return true;
    } catch (e) {
      report(e);
      return false;
    }
  };
  const run = async (path: string, options: BuildChoice) => {
    try {
      const job = await client.call("run.start", {
        path,
        scheme: options.scheme.trim() || undefined,
        configuration: options.configuration,
        target: options.target || undefined,
      });
      setError(null);
      setPanel("preview");
      setSelectedJobs((previous) => ({ ...previous, preview: job.id }));
      return true;
    } catch (e) {
      report(e);
      return false;
    }
  };
  const cancelBuild = async (id: string) => {
    try {
      await client.call("run.stop", { job_id: id });
    } catch (e) {
      report(e);
    }
  };
  const stop = async (id: string) => {
    try {
      await client.call("agent.kill", { id });
      await refresh();
    } catch (e) {
      report(e);
    }
  };

  const byId = useMemo(() => new Map(agents.map((a) => [a.id, a])), [agents]);
  const targets = useMemo(() => availableTargets(node, nodes), [node, nodes]);
  const listed = new Set(projects.map((p) => p.path));
  const others = agents.filter((a) => !listed.has(a.repo));
  const currentAgent = active ? byId.get(active) : undefined;
  const projectPath = selectedProject ?? currentAgent?.repo;
  const currentProject = projects.find((project) => project.path === projectPath);
  const panelJobs = sortedJobs(jobs).filter((job) =>
    panel === "preview" ? job.info.kind === "run" : job.info.kind !== "run",
  );
  const selectedJob = selectedJobs[panel] ? jobs[selectedJobs[panel]!] : undefined;

  return (
    <div className="workspace">
      <aside className="sidebar">
        <header className="brand">
          <span className="brand-mark" aria-hidden="true">◈</span>
          <span className="brand-name">{node?.name || "This machine"}</span>
          <span className="brand-subtitle">OpenBitRig</span>
        </header>
        <div className="scroll">
          <AddProject onOpen={openProject} />
          <div className="sidebar-heading">Projects</div>
          {projects.length === 0 && (
            <p className="muted small">Add a git repository to start agents in it.</p>
          )}
          {projects.map((project) => (
            <ProjectSection
              key={project.path}
              project={project}
              agents={agents.filter((a) => a.repo === project.path)}
              targets={targets}
              active={active}
              selected={project.path === projectPath}
              onSelectProject={() => { setSelectedProject(project.path); setActive(null); }}
              onSelect={openTab}
              onSpawn={(cmd, branch, args) => spawn(project.path, cmd, branch, args)}
              onBuild={(folder, options) => build(joinPath(project.path, folder), options)}
              onRun={(folder, options) => run(joinPath(project.path, folder), options)}
              onClose={() => void closeProject(project.path)}
            />
          ))}
          {others.length > 0 && (
            <section className="project">
              <div className="project-head">
                <span className="project-name">Other agents</span>
              </div>
              <AgentList agents={others} active={active} onSelect={openTab} />
            </section>
          )}
        </div>
        <NodePanel node={node} nodes={nodes} />
      </aside>
      <main className="main">
        <header className="workspace-header">
          <div className="workspace-identity">
            <span className="workspace-icon" aria-hidden="true">⌘</span>
            <div>
              <strong>{currentProject?.name ?? (currentAgent ? currentAgent.repo.split(/[\\/]/).filter(Boolean).pop() : null) ?? "Workspace"}</strong>
              <span>{currentAgent ? currentAgent.branch : currentProject ? "Project" : "Choose a project to get started"}</span>
            </div>
          </div>
          <span className="workspace-status"><span className="dot running" /> Connected</span>
        </header>
        {error && (
          <div className="banner error" role="alert">
            <span>{error}</span>
            <button className="link" onClick={() => setError(null)}>
              Dismiss
            </button>
          </div>
        )}
        {tabs.length > 0 && (
          <nav className="tabs">
            {tabs.map((id) => {
              const agent = byId.get(id);
              return (
                <div key={id} className={`tab ${id === active ? "active" : ""}`}>
                  <button className="tab-label" onClick={() => { setActive(id); if (agent) setSelectedProject(agent.repo); }}>
                    <StatusDot agent={agent} />
                    {agent ? `${agent.cmd} · ${agent.branch}` : `agent ${id}`}
                  </button>
                  {agent?.status.state === "running" && (
                    <button
                      className="tab-action"
                      title="Stop the agent's process (the worktree is kept)"
                      onClick={() => void stop(id)}
                    >
                      Stop
                    </button>
                  )}
                  <button
                    className="tab-action"
                    title="Close this tab (the agent keeps running)"
                    onClick={() => closeTab(id)}
                  >
                    ×
                  </button>
                </div>
              );
            })}
          </nav>
        )}
        <div className="terminals">
          {tabs.map((id) => (
            <AgentTerminal
              key={id}
              client={client}
              id={id}
              visible={id === active}
              onExit={() => void refresh()}
            />
          ))}
          {!active && (
            <div className="empty muted">
              <div className="empty-icon" aria-hidden="true">⌘</div>
              <strong>{currentProject ? "Start or select a session" : "Your workspace is ready"}</strong>
              <span>Choose a project and start an agent, or select an existing session.</span>
            </div>
          )}
        </div>
      </main>
      <aside className="inspector" aria-label="Builds and previews">
        <div className="inspector-header">
          <strong>Workspace</strong>
          <div className="inspector-segments" role="group" aria-label="Workspace panel">
            <button type="button" className={panel === "preview" ? "selected" : ""} aria-pressed={panel === "preview"} onClick={() => setPanel("preview")}>Preview</button>
            <button type="button" className={panel === "build" ? "selected" : ""} aria-pressed={panel === "build"} onClick={() => setPanel("build")}>Build</button>
          </div>
        </div>
        <div className="inspector-content">
          <BuildList
            jobs={panelJobs.slice(0, 8)}
            active={selectedJob ? BUILD_TAB + selectedJob.info.id : null}
            label={panel === "preview" ? "Runs" : "Builds"}
            onSelect={(id) => openTab(BUILD_TAB + id)}
          />
          {(["preview", "build"] as const).map((kind) => {
            const id = selectedJobs[kind];
            const job = id ? jobs[id] : undefined;
            return job ? (
              <BuildView
                key={`${kind}:${job.info.id}`}
                client={client}
                job={job}
                visible={kind === panel}
                onCancel={() => void cancelBuild(job.info.id)}
                onLoad={() => void load(job.info.id).catch(report)}
              />
            ) : null;
          })}
          {!selectedJob && (
            <div className="inspector-empty">
              <span className="inspector-empty-icon" aria-hidden="true">{panel === "preview" ? "▣" : "⌁"}</span>
              <strong>{panel === "preview" ? "No preview selected" : "No build selected"}</strong>
              <span>{panelJobs.length ? "Select an item above to see its details." : panel === "preview" ? "Run a project to see its simulator here." : "Start a build from a project to see its output here."}</span>
            </div>
          )}
        </div>
      </aside>
    </div>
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
      <label className="add-project-label" htmlFor="new-project-path">Open project</label>
      <input
        id="new-project-path"
        placeholder="Add project: path to a git repo"
        value={path}
        onChange={(e) => setPath(e.target.value)}
        spellCheck={false}
      />
      <button type="submit" disabled={!path.trim()}>Open</button>
    </form>
  );
}

type SectionProps = {
  project: Project;
  agents: AgentInfo[];
  /** Run targets some node (or this machine) advertises. */
  targets: string[];
  active: string | null;
  selected: boolean;
  onSelectProject: () => void;
  onSelect: (id: string) => void;
  onSpawn: (cmd: string, branch: string, args: string) => Promise<boolean>;
  onBuild: (folder: string, options: BuildChoice) => Promise<boolean>;
  onRun: (folder: string, options: BuildChoice) => Promise<boolean>;
  onClose: () => void;
};

type BuildChoice = {
  scheme: string;
  destination: string;
  configuration: string;
  /** A run target, or "" to let rigd pick. */
  target: string;
};

/** Run targets, in the order rig-proto lists them, with names for people. */
const TARGET_NAMES: [string, string][] = [
  ["ios-sim", "iOS Simulator (Mac)"],
  ["android-emu", "Android emulator (this machine)"],
  ["android-device", "Android device (this machine)"],
];

/** The targets this machine and the connected nodes advertise. */
export function availableTargets(node: NodeInfo | null, nodes: NodeListResult | null): string[] {
  const all = new Set(node?.targets ?? []);
  for (const paired of nodes?.paired ?? []) {
    if (paired.link.state === "connected") paired.link.info.targets.forEach((t) => all.add(t));
  }
  return TARGET_NAMES.map(([target]) => target).filter((target) => all.has(target));
}

function targetName(target: string): string {
  return TARGET_NAMES.find(([t]) => t === target)?.[1] ?? target;
}

/** `folder` (relative, `/` separators) inside `root`, in the root's style. */
function joinPath(root: string, folder: string): string {
  const parts = folder.split(/[\\/]+/).filter(Boolean);
  if (parts.length === 0) return root;
  const sep = root.includes("\\") && !root.includes("/") ? "\\" : "/";
  return [root.replace(/[\\/]+$/, ""), ...parts].join(sep);
}

function ProjectSection({
  project,
  agents,
  targets,
  active,
  selected,
  onSelectProject,
  onSelect,
  onSpawn,
  onBuild,
  onRun,
  onClose,
}: SectionProps) {
  const [form, setForm] = useState(false);
  const [buildForm, setBuildForm] = useState(false);
  const [cmd, setCmd] = useState("claude");
  const [branch, setBranch] = useState("");
  const [args, setArgs] = useState("");
  const [busy, setBusy] = useState(false);

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (!cmd.trim()) return;
    setBusy(true);
    const ok = await onSpawn(cmd.trim(), branch, args);
    setBusy(false);
    if (ok) {
      setForm(false);
      setBranch("");
      setArgs("");
    }
  };

  return (
    <section className={`project ${selected ? "project-selected" : ""}`}>
      <div className="project-head" title={project.path}>
        <button className="project-name project-select" type="button" onClick={onSelectProject}>
          <span aria-hidden="true">⌄</span> {project.name}
        </button>
        <button className="link" onClick={() => setForm((f) => !f)}>
          {form ? "Cancel" : "+ Agent"}
        </button>
        <button className="link" onClick={() => setBuildForm((f) => !f)}>
          {buildForm ? "Cancel" : "Build"}
        </button>
        <button className="link quiet" title="Remove from the list" onClick={onClose}>
          ×
        </button>
      </div>
      {form && (
        <form className="spawn" onSubmit={(e) => void submit(e)}>
          <label>
            Command
            <input value={cmd} onChange={(e) => setCmd(e.target.value)} spellCheck={false} />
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
          <button type="submit" disabled={busy}>
            {busy ? "Starting…" : "Start agent"}
          </button>
        </form>
      )}
      {buildForm && (
        <BuildForm
          targets={targets}
          onBuild={onBuild}
          onRun={onRun}
          onDone={() => setBuildForm(false)}
        />
      )}
      <AgentList agents={agents} active={active} onSelect={onSelect} />
    </section>
  );
}

function BuildForm({
  targets,
  onBuild,
  onRun,
  onDone,
}: {
  targets: string[];
  onBuild: (folder: string, options: BuildChoice) => Promise<boolean>;
  onRun: (folder: string, options: BuildChoice) => Promise<boolean>;
  onDone: () => void;
}) {
  const [folder, setFolder] = useState("");
  const [scheme, setScheme] = useState("");
  const [destination, setDestination] = useState("");
  const [configuration, setConfiguration] = useState("Debug");
  const [target, setTarget] = useState("");
  const [busy, setBusy] = useState(false);
  // Android picks a Gradle module, not a scheme, and has no Mac build.
  const android = target.startsWith("android-") && targets.includes(target);
  const start = async (action: typeof onBuild) => {
    setBusy(true);
    const ok = await action(folder, {
      scheme,
      destination: android ? "" : destination,
      configuration,
      target: targets.includes(target) ? target : "",
    });
    setBusy(false);
    if (ok) onDone();
  };
  const submit = (e: FormEvent) => {
    e.preventDefault();
    void start(onBuild);
  };
  return (
    <form className="spawn" onSubmit={(e) => void submit(e)}>
      <label>
        Folder
        <input
          value={folder}
          placeholder="with the .xcodeproj or gradlew, e.g. examples/HelloRig"
          onChange={(e) => setFolder(e.target.value)}
          spellCheck={false}
        />
      </label>
      <label>
        {android ? "Module" : "Scheme"}
        <input
          value={scheme}
          placeholder={android ? "automatic (the app module)" : "automatic"}
          onChange={(e) => setScheme(e.target.value)}
          spellCheck={false}
        />
      </label>
      {!android && (
        <label>
          Destination
          <select value={destination} onChange={(e) => setDestination(e.target.value)}>
            <option value="">Automatic</option>
            <option value="ios">iOS Simulator</option>
            <option value="macos">macOS</option>
          </select>
        </label>
      )}
      <label>
        Configuration
        <select value={configuration} onChange={(e) => setConfiguration(e.target.value)}>
          <option>Debug</option>
          <option>Release</option>
        </select>
      </label>
      <label>
        Target
        <select value={target} onChange={(e) => setTarget(e.target.value)}>
          <option value="">Automatic</option>
          {targets.map((t) => (
            <option key={t} value={t}>
              {targetName(t)}
            </option>
          ))}
        </select>
      </label>
      <div className="form-actions">
        {!android && (
          <button type="submit" disabled={busy}>
            {busy ? "Starting…" : "Build on the Mac"}
          </button>
        )}
        <button
          type="button"
          disabled={busy}
          title="Build for the target (an iOS simulator or an Android emulator), install and launch, and show its screen"
          onClick={() => void start(onRun)}
        >
          Run
        </button>
      </div>
    </form>
  );
}

function BuildList({
  jobs,
  active,
  onSelect,
  label,
}: {
  jobs: JobState[];
  active: string | null;
  onSelect: (id: string) => void;
  label: string;
}) {
  if (jobs.length === 0) return null;
  return (
    <section className="project">
      <div className="project-head">
        <span className="project-name">{label}</span>
      </div>
      <ul className="agents">
        {jobs.map((job) => (
          <li key={job.info.id}>
            <button
              className={`agent ${active === BUILD_TAB + job.info.id ? "active" : ""}`}
              onClick={() => onSelect(job.info.id)}
              title={job.info.project}
            >
              <JobDot job={job} />
              <span className="agent-branch">{job.info.title}</span>
              <span className="muted small">
                {statusText(job.info.status, job.info.kind)}
                {job.info.errors > 0 && ` · ${job.info.errors} ✕`}
              </span>
            </button>
          </li>
        ))}
      </ul>
    </section>
  );
}

function JobDot({ job }: { job?: JobState }) {
  const status = job?.info.status ?? "cancelled";
  return <span className={`dot job-${status}`} title={statusText(status, job?.info.kind)} />;
}

function AgentList({
  agents,
  active,
  onSelect,
}: {
  agents: AgentInfo[];
  active: string | null;
  onSelect: (id: string) => void;
}) {
  return (
    <ul className="agents">
      {agents.map((agent) => (
        <li key={agent.id}>
          <button
            className={`agent ${agent.id === active ? "active" : ""}`}
            onClick={() => onSelect(agent.id)}
            title={agent.worktree}
          >
            <StatusDot agent={agent} />
            <span className="agent-branch">{agent.branch}</span>
            <span className="muted small">
              {agent.cmd} #{agent.id}
            </span>
          </button>
        </li>
      ))}
    </ul>
  );
}

function StatusDot({ agent }: { agent?: AgentInfo }) {
  const running = agent?.status.state === "running";
  const label = !agent
    ? "unknown"
    : agent.status.state === "running"
      ? "running"
      : agent.status.code === null
        ? "killed"
        : `exited ${agent.status.code}`;
  return <span className={`dot ${running ? "running" : "exited"}`} title={label} />;
}

function NodePanel({ node, nodes }: { node: NodeInfo | null; nodes: NodeListResult | null }) {
  const unpaired = nodes?.discovered.filter((d) => !d.paired) ?? [];
  return (
    <footer className="nodes">
      <div className="node">
        <div className="node-title">
          <span className="dot running" />
          {node ? node.name : "…"}
          <span className="muted small"> this machine</span>
        </div>
        {node && (
          <div className="muted small">
            {node.os}/{node.arch} · rigd {node.version} · up {formatUptime(node.uptime_ms)}
          </div>
        )}
        {node && node.targets.length > 0 && (
          <div className="muted small">Runs: {node.targets.map(targetName).join(", ")}</div>
        )}
      </div>
      {nodes?.paired.map((paired) => {
        const link = paired.link;
        return (
          <div className="node" key={paired.name} title={`fingerprint ${paired.fingerprint}`}>
            <div className="node-title">
              <span className={`dot ${link.state === "connected" ? "running" : "exited"}`} />
              {paired.name}
              <span className="muted small"> build node</span>
            </div>
            <div className="muted small">
              {link.state === "connected"
                ? `${link.info.os}/${link.info.arch} · ${paired.host}`
                : link.state === "connecting"
                  ? "connecting…"
                  : `offline: ${link.error}`}
            </div>
            {link.state === "connected" && link.info.targets.length > 0 && (
              <div className="muted small">
                Runs: {link.info.targets.map(targetName).join(", ")}
              </div>
            )}
          </div>
        );
      })}
      {nodes && nodes.paired.length === 0 && (
        <div className="node">
          <div className="node-title">
            <span className="dot exited" />
            Mac build node
          </div>
          <div className="muted small">
            None paired. Run <code>rig pair</code> on the Mac, then <code>rig node add</code> here.
          </div>
        </div>
      )}
      {unpaired.map((found) => (
        <div className="node muted small" key={found.name}>
          Found on the network: {found.name} ({found.host})
        </div>
      ))}
    </footer>
  );
}

export function formatUptime(ms: number): string {
  const s = Math.floor(ms / 1000);
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m}m`;
  const h = Math.floor(m / 60);
  if (h < 24) return `${h}h ${m % 60}m`;
  return `${Math.floor(h / 24)}d ${h % 24}h`;
}
