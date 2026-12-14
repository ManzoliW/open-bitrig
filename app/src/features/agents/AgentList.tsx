// Agents listed in the sidebar: status icon, branch, command and age.

import { CircleCheck, CircleDot, CircleStop, CircleX, type LucideIcon } from "lucide-react";
import type { AgentInfo } from "../../proto/AgentInfo";
import { agentState, since, stateLabel, type AgentState } from "./diff";
import "./agents.css";

export function AgentList({
  agents,
  active,
  onSelect,
}: {
  agents: AgentInfo[];
  active: string | null;
  onSelect: (id: string) => void;
}) {
  const now = Date.now();
  return (
    <ul className="agents">
      {agents.map((agent) => {
        const age = since(agent.started_ms, now);
        const state = agentState(agent);
        return (
          <li key={agent.id}>
            <button
              className={`agent ${agent.id === active ? "active" : ""}`}
              onClick={() => onSelect(agent.id)}
              title={`${agent.worktree}\n${stateLabel(agent)}`}
            >
              <StatusDot agent={agent} />
              <span className="agent-text">
                <span className="agent-branch">{agent.branch}</span>
                <span className="agent-meta">
                  <span className={`agent-state ${state}`}>{stateLabel(agent)}</span>
                  {" · "}
                  {agent.cmd} #{agent.id}
                  {age && (
                    <span title={new Date(agent.started_ms!).toLocaleString()}>
                      {" · "}
                      {age === "now" ? "just now" : `${age} ago`}
                    </span>
                  )}
                </span>
              </span>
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
