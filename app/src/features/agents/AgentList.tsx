// Agents listed in the sidebar, with a status dot.

import type { AgentInfo } from "../../proto/AgentInfo";

export function AgentList({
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

export function StatusDot({ agent }: { agent?: AgentInfo }) {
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
