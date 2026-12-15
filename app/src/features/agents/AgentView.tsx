// An agent's tab: its terminal, or the changes it made in its worktree.
// The terminal stays mounted while Changes is shown, so nothing is lost.

import { Suspense, useState } from "react";
import { FileDiff, SquareTerminal } from "lucide-react";
import type { RigClient } from "../../lib/rpc";
import type { AgentInfo } from "../../proto/AgentInfo";
import { useNow } from "./AgentList";
import { since, stateLabel } from "./diff";
import { AgentTerminal, ChangesView } from "../../shell/lazy";
import "./agents.css";

type Mode = "terminal" | "changes";

type Props = {
  client: RigClient;
  id: string;
  agent?: AgentInfo;
  visible: boolean;
  onExit: () => void;
};

export function AgentView({ client, id, agent, visible, onExit }: Props) {
  const [mode, setMode] = useState<Mode>("terminal");
  const now = useNow(15_000);
  const age = since(agent?.started_ms, now);
  return (
    <div className="agent-view agent-ui" style={{ display: visible ? "flex" : "none" }}>
      <div className="agent-bar">
        <div className="segmented" role="group" aria-label="Agent view">
          <button
            aria-pressed={mode === "terminal"}
            className={mode === "terminal" ? "on" : ""}
            onClick={() => setMode("terminal")}
          >
            <SquareTerminal size={14} /> Terminal
          </button>
          <button
            aria-pressed={mode === "changes"}
            className={mode === "changes" ? "on" : ""}
            onClick={() => setMode("changes")}
          >
            <FileDiff size={14} /> Changes
          </button>
        </div>
        {agent && (
          <span className="agent-bar-info muted" title={agent.worktree}>
            {agent.branch} · {stateLabel(agent)}
            {age && ` · started ${age === "now" ? "just now" : `${age} ago`}`}
          </span>
        )}
      </div>
      <div className="agent-body">
        {/* Both are absolutely placed in .agent-body, so an empty fallback
            shifts nothing; nor does it look like a terminal to type into. */}
        <Suspense fallback={null}>
          <AgentTerminal
            client={client}
            id={id}
            visible={visible && mode === "terminal"}
            onExit={onExit}
          />
        </Suspense>
        {mode === "changes" && (
          <Suspense fallback={null}>
            <ChangesView client={client} id={id} agent={agent} visible={visible} />
          </Suspense>
        )}
      </div>
    </div>
  );
}
