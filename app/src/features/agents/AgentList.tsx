// Agents listed in the sidebar: status icon, branch, command and age, and a
// bell when the agent needs the user.

import { useEffect, useState } from "react";
import { Bell, CircleCheck, CircleDot, CircleStop, CircleX, type LucideIcon } from "lucide-react";
import type { AgentInfo } from "../../proto/AgentInfo";
import { attentionLabel, needsAttention } from "./attention";
import { agentState, since, stateLabel, type AgentState } from "./diff";
import "./agents.css";

/** The current time, updated every `ms`: ages stay right without polling rigd. */
export function useNow(ms: number): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), ms);
    return () => clearInterval(timer);
  }, [ms]);
  return now;
}

export function AgentList({
  agents,
  active,
  onSelect,
}: {
  agents: AgentInfo[];
  active: string | null;
  onSelect: (id: string) => void;
}) {
  const now = useNow(15_000);
  return (
    <ul className="agents">
      {agents.map((agent) => {
        const age = since(agent.started_ms, now);
        const attention = attentionLabel(agent.attention);
        return (
          <li key={agent.id}>
            <button
              className={`agent ${agent.id === active ? "active" : ""} ${needsAttention(agent) ? "attention" : ""}`}
              onClick={() => onSelect(agent.id)}
              title={[
                `${agent.cmd} #${agent.id} · ${stateLabel(agent)}`,
                attention && `${attention}${agent.attention_message ? `: ${agent.attention_message}` : ""}`,
                agent.started_ms ? `Started ${new Date(agent.started_ms).toLocaleString()}` : "",
                agent.worktree,
              ]
                .filter(Boolean)
                .join("\n")}
            >
              <StatusDot agent={agent} />
              <span className="agent-text">
                <span className="agent-branch">{agent.branch}</span>
                <span className="agent-meta">
                  {agent.cmd}
                  {age && ` · ${age === "now" ? "now" : age}`}
                </span>
              </span>
              <AttentionBadge agent={agent} />
            </button>
          </li>
        );
      })}
    </ul>
  );
}

const ICONS: Record<AgentState, LucideIcon> = {
  running: CircleDot,
  exited: CircleCheck,
  failed: CircleX,
  killed: CircleStop,
  unknown: CircleDot,
};

/**
 * The agent's state as an icon. Keeps the `dot running` / `dot exited`
 * classes so the state is easy to find in tests.
 */
export function StatusDot({ agent }: { agent?: AgentInfo }) {
  const state = agentState(agent);
  const Icon = ICONS[state];
  const running = state === "running";
  return (
    <Icon
      className={`dot agent-status ${running ? "running" : "exited"} ${state}`}
      size={14}
      strokeWidth={2.25}
      aria-label={stateLabel(agent)}
    >
      <title>{stateLabel(agent)}</title>
    </Icon>
  );
}

/**
 * A bell when the agent needs the user (`attention` from rigd), apart from
 * the status icon: a running agent can be waiting, an exited one finished.
 */
export function AttentionBadge({ agent }: { agent?: AgentInfo }) {
  if (!agent || !needsAttention(agent)) return null;
  const label = attentionLabel(agent.attention);
  const text = agent.attention_message ? `${label}: ${agent.attention_message}` : label;
  return (
    <span className={`attention-badge ${agent.attention}`} role="img" aria-label={text} title={text}>
      <Bell size={12} strokeWidth={2.5} aria-hidden="true" />
    </span>
  );
}
