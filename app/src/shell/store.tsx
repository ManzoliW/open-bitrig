// The workspace's shared state and actions. Every feature reads it with
// `useWorkspace()`; only this file talks to rigd for the shared lists.
//
// Feature work: add new state or actions here as small, separate additions
// (one block per feature, marked with a comment) so parallel branches merge.

import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import type { ReactNode } from "react";
import { toast } from "sonner";

import type { AgentInfo } from "../proto/AgentInfo";
import type { AgentSpawnParams } from "../proto/AgentSpawnParams";
import type { NodeInfo } from "../proto/NodeInfo";
import type { NodeListResult } from "../proto/NodeListResult";
import type { OrgInfo } from "../proto/OrgInfo";
import type { Project } from "../proto/Project";
import { RpcCallError, type RigClient } from "../lib/rpc";
import { useJobs, type Jobs } from "../lib/jobs";
import { availableTargets } from "../lib/targets";
import { toBase64, utf8 } from "../lib/bytes"; // fix loop (stream A)
import { pasteAndSubmit } from "../features/fix/fix"; // fix loop (stream A)
import { useShipActions, type ShipActions } from "../features/agents/ship"; // ship (stream B)
import { useAttention } from "../features/agents/useAttention"; // attention (stream C)
import { useSharedThreads, type SharedThreads } from "../features/chat/threads";
import { addAgent, removeAgent, upsertAgent } from "./lists"; // push (stream D)

const visibleErrors = new Map<string, string | number>();

function notifyError(message: string) {
  // Polling can report the same failure repeatedly. Keep one notification
  // until it is dismissed, while allowing different errors to remain visible.
  if (visibleErrors.has(message)) return;
  const id = toast.error(<span role="alert">{message}</span>, {
    duration: Infinity,
    onDismiss: () => { if (visibleErrors.get(message) === id) visibleErrors.delete(message); },
  });
  visibleErrors.set(message, id);
}

/** Clear notifications when a workspace disconnects, so reconnect can report anew. */
export function clearErrorNotifications() {
  for (const id of visibleErrors.values()) toast.dismiss(id);
  visibleErrors.clear();
}

/** Tabs show agents by id and builds as `build:<job id>`. */
export const BUILD_TAB = "build:";
/** Shared threads of a hub are `thread:<thread id>`. */
export const THREAD_TAB = "thread:";

/**
 * rigd pushes every change to the shared lists (`agent.changed`,
 * `agent.removed`, `project.changed`, `node.changed`), so they are fetched
 * once and then kept up to date from those. This slow refresh is only a
 * safety net: for notifications a client that fell far behind lost, and
 * for the rare `node.info` change (its run targets).
 */
const SAFETY_REFRESH_MS = 30_000;

/** JSON-RPC's code; rigd gives it for methods the caller may not use too. */
const METHOD_NOT_FOUND = -32601;


export type BuildChoice = {
  scheme: string;
  destination: string;
  configuration: string;
  /** A run target, or "" to let rigd pick. */
  target: string;
  /** A device rig emulates (`iphone-duo`), or "" / left out for none. */
  device?: string;
  /** The machine to do it, or "" / left out to let rigd pick the only one that can. */
  node?: string;
};

export type Workspace = {
  client: RigClient;
  node: NodeInfo | null;
  /** When this machine's rigd started (ms since the epoch), from `node.info`. */
  nodeStartedAt: number | null;
  nodes: NodeListResult | null;
  projects: Project[];
  openingProject: boolean;
  agents: AgentInfo[];
  jobs: Jobs;
  /** Run targets this machine or a connected node offers. */
  targets: string[];
  tabs: string[];
  active: string | null;
  error: string | null;
  /** Agents that need the user (`attention` not `none`). */
  attentionCount: number;

  /** Fetches every shared list again; rarely needed, rigd pushes changes. */
  refresh: () => Promise<void>;
  report: (e: unknown) => void;
  clearError: () => void;
  openTab: (id: string) => void;
  closeTab: (id: string) => void;
  setActive: (id: string | null) => void;
  loadJob: (id: string) => Promise<void>;
  openProject: (path: string) => Promise<Project | null>;
  closeProject: (path: string) => Promise<void>;
  spawn: (repo: string, cmd: string, branch: string, args: string) => Promise<boolean>;
  stopAgent: (id: string) => Promise<void>;
  /** `path` is the folder with the Xcode project or gradlew. */
  build: (path: string, options: BuildChoice) => Promise<boolean>;
  run: (path: string, options: BuildChoice) => Promise<boolean>;
  cancelJob: (id: string) => Promise<void>;

  // --- agents (stream E) ---
  /** Starts an agent with exact arguments and opens its tab; null on error. */
  spawnAgent: (params: AgentSpawnParams) => Promise<AgentInfo | null>;

  // --- ship (stream B) ---
  /** Commit, merge, PR or discard an agent's work (features/agents/ship.ts). */
  ship: ShipActions;

  // --- onboarding (stream D) ---
  /** The pair-a-Mac dialog: open with a host filled in, or "" for none. */
  pairing: string | null;
  openPairing: (host?: string) => void;
  closePairing: () => void;
  /** Pairs with a node (`node.add`); returns an error message, or null when paired. */
  pairNode: (host: string, code: string, port?: number) => Promise<string | null>;
  /** Forgets a paired node (`node.remove`). */
  removeNode: (name: string) => Promise<void>;

  // --- organization (decision 025) ---
  /** The organization this rigd serves or joined; null outside of one. */
  org: OrgInfo | null;
  /** Grows with every `org.changed`: fetch members and machines again. */
  orgRevision: number;
  orgOpen: boolean;
  setOrgOpen: (open: boolean) => void;

  // --- fix loop (stream A) ---
  /** Types `text` into agent `id` as one bracketed paste plus Enter, then shows its tab. */
  sendToAgent: (id: string, text: string) => Promise<boolean>;
} & SharedThreads;

const Context = createContext<Workspace | null>(null);

export function useWorkspace(): Workspace {
  const ws = useContext(Context);
  if (!ws) throw new Error("useWorkspace outside WorkspaceProvider");
  return ws;
}

export function WorkspaceProvider({ client, children }: { client: RigClient; children: ReactNode }) {
  const mounted = useRef(true);
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, []);
  const [node, setNode] = useState<NodeInfo | null>(null);
  const [nodeStartedAt, setNodeStartedAt] = useState<number | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [nodes, setNodes] = useState<NodeListResult | null>(null);
  const [projects, setProjects] = useState<Project[]>([]);
  const [openingProjects, setOpeningProjects] = useState(0);
  const projectRevision = useRef(0);
  const [agents, setAgents] = useState<AgentInfo[]>([]);
  const [tabs, setTabs] = useState<string[]>([]);
  const [active, setActive] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const { jobs, load } = useJobs(client);
  const [pairing, setPairing] = useState<string | null>(null); // onboarding (stream D)

  const [org, setOrg] = useState<OrgInfo | null>(null); // organization
  const [orgRevision, setOrgRevision] = useState(0);
  const [orgOpen, setOrgOpen] = useState(false);
  const refreshOrg = useCallback(async () => {
    // An older rigd has no such method, and a hub may have no organization.
    const info = await client.call("org.info", null).catch(() => null);
    setOrg(info?.org ? info : null);
    setOrgRevision((n) => n + 1);
  }, [client]);

  const refresh = useCallback(async () => {
    const revision = projectRevision.current;
    try {
      const [p, a, n, l] = await Promise.all([
        client.call("project.list", null),
        // Agents of a hub belong to its own user; members do not see them.
        client.call("agent.list", null).catch((e: unknown) => {
          if (e instanceof RpcCallError && e.code === METHOD_NOT_FOUND) return [];
          throw e;
        }),
        client.call("node.info", null),
        client.call("node.list", null),
      ]);
      if (revision === projectRevision.current) setProjects(p);
      setAgents(a);
      setNode(n);
      setNodeStartedAt(Date.now() - n.uptime_ms);
      setNodes(l);
      setLoaded(true);
    } catch {
      // A closed socket switches the whole app to "offline".
    }
  }, [client]);

  // Listen first, then fetch: every notification carries whole, current
  // state, so one that crosses the fetch's reply is applied either way.
  useEffect(() => {
    const offs = [
      client.on("agent.changed", (agent) => setAgents((list) => upsertAgent(list, agent))),
      client.on("agent.removed", ({ id }) => setAgents((list) => removeAgent(list, id))),
      client.on("project.changed", ({ projects }) => { projectRevision.current++; setProjects(projects); }),
      client.on("node.changed", (list) => setNodes(list)),
      client.on("org.changed", () => void refreshOrg()),
    ];
    void refresh();
    void refreshOrg();
    const timer = setInterval(() => void refresh(), SAFETY_REFRESH_MS);
    return () => {
      clearInterval(timer);
      offs.forEach((off) => off());
    };
  }, [client, refresh, refreshOrg]);

  const report = useCallback(
    (e: unknown) => {
      if (!mounted.current) return;
      const message = e instanceof Error ? e.message : String(e);
      setError(message);
      notifyError(message);
    },
    [],
  );

  const openTab = useCallback((id: string) => {
    setTabs((t) => (t.includes(id) ? t : [...t, id]));
    setActive(id);
  }, []);
  const closeTab = useCallback((id: string) => {
    setTabs((t) => {
      const rest = t.filter((x) => x !== id);
      setActive((a) => (a === id ? (rest[rest.length - 1] ?? null) : a));
      return rest;
    });
  }, []);

  const targets = useMemo(() => availableTargets(node, nodes), [node, nodes]);
  const shared = useSharedThreads(client, orgRevision);
  const ship = useShipActions(client, refresh, closeTab); // ship (stream B)
  // attention (stream C): title count, desktop notifications, agent.seen.
  const visibleAgent = active && !active.startsWith(BUILD_TAB) ? active : null;
  const attentionCount = useAttention({ client, agents, loaded, visibleAgent, openTab });

  const ws: Workspace = {
    client,
    node,
    nodeStartedAt,
    nodes,
    projects,
    openingProject: openingProjects > 0,
    agents,
    jobs,
    targets,
    tabs,
    active,
    error,
    attentionCount,
    refresh,
    report,
    clearError: () => setError(null),
    openTab,
    closeTab,
    setActive,
    loadJob: load,
    openProject: async (path) => {
      setOpeningProjects((count) => count + 1);
      try {
        const project = await client.call("project.open", { path });
        setError(null);
        // project.changed follows; show it now all the same.
        projectRevision.current++;
        setProjects((list) => (list.some((p) => p.path === project.path) ? list.map((p) => p.path === project.path ? project : p) : [...list, project]));
        return project;
      } catch (e) {
        report(e);
        return null;
      } finally {
        setOpeningProjects((count) => count - 1);
      }
    },
    closeProject: async (path) => {
      try {
        await client.call("project.close", { path });
        projectRevision.current++;
        setProjects((list) => list.filter((p) => p.path !== path));
      } catch (e) {
        report(e);
      }
    },
    spawn: async (repo, cmd, branch, args) => {
      try {
        const agent = await client.call("agent.spawn", {
          cmd,
          repo,
          args: args.trim() ? args.trim().split(/\s+/) : [],
          branch: branch.trim() || undefined,
        });
        setError(null);
        setAgents((list) => addAgent(list, agent));
        openTab(agent.id);
        return true;
      } catch (e) {
        report(e);
        return false;
      }
    },
    stopAgent: async (id) => {
      try {
        // agent.changed reports the exit.
        await client.call("agent.kill", { id });
      } catch (e) {
        report(e);
      }
    },
    build: async (path, options) => {
      try {
        const job = await client.call("build.start", {
          path,
          node: options.node || undefined,
          scheme: options.scheme.trim() || undefined,
          destination: options.destination || undefined,
          configuration: options.configuration,
        });
        setError(null);
        openTab(BUILD_TAB + job.id);
        return true;
      } catch (e) {
        report(e);
        return false;
      }
    },
    run: async (path, options) => {
      try {
        const job = await client.call("run.start", {
          path,
          node: options.node || undefined,
          scheme: options.scheme.trim() || undefined,
          configuration: options.configuration,
          target: options.target || undefined,
          device: options.device || undefined,
        });
        setError(null);
        openTab(BUILD_TAB + job.id);
        return true;
      } catch (e) {
        report(e);
        return false;
      }
    },
    cancelJob: async (id) => {
      try {
        await client.call("run.stop", { job_id: id });
      } catch (e) {
        report(e);
      }
    },

    // --- agents (stream E) ---
    spawnAgent: async (params) => {
      try {
        const agent = await client.call("agent.spawn", params);
        setError(null);
        // agent.changed brings it too; show it now without waiting.
        setAgents((list) => addAgent(list, agent));
        openTab(agent.id);
        return agent;
      } catch (e) {
        report(e);
        return null;
      }
    },

    // --- shared chat ---
    ...shared,

    // --- ship (stream B) ---
    ship,

    // --- onboarding (stream D) ---
    pairing,
    openPairing: (host) => setPairing(host ?? ""),
    closePairing: () => setPairing(null),
    pairNode: async (host, code, port) => {
      try {
        await client.call("node.add", { host, code, port });
        await refresh();
        return null;
      } catch (e) {
        return e instanceof Error ? e.message : String(e);
      }
    },
    removeNode: async (name) => {
      try {
        await client.call("node.remove", { name });
        await refresh();
      } catch (e) {
        report(e);
      }
    },

    // --- organization (decision 025) ---
    org,
    orgRevision,
    orgOpen,
    setOrgOpen,

    // --- fix loop (stream A) ---
    sendToAgent: async (id, text) => {
      try {
        await client.call("agent.input", { id, data: toBase64(utf8(pasteAndSubmit(text))) });
        setError(null);
        openTab(id);
        return true;
      } catch (e) {
        report(e);
        return false;
      }
    },
  };

  return <Context.Provider value={ws}>{children}</Context.Provider>;
}
