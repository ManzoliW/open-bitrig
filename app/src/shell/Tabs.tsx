// The centre: a tab per open agent terminal or build, and their contents.
// Every open tab stays mounted so terminals keep their state.

import { useMemo, type ReactNode } from "react";
import { AgentView } from "../features/agents/AgentView";
import { AgentChat } from "../features/agents/AgentChat";
import { AttentionBadge, StatusDot } from "../features/agents/AgentList";
import { BuildView } from "../features/build/BuildView";
import { JobDot } from "../features/build/BuildList";
import { BUILD_TAB, useWorkspace } from "./store";

const chatParts = (id: string) => id.slice(5).split(":").map(decodeURIComponent);
const chatRepo = (id: string) => chatParts(id)[0];

export function Tabs({ home, initialDrafts = {}, initialModels = {}, onClaude }: { home?: ReactNode; initialDrafts?: Record<string, string>; initialModels?: Record<string, string>; onClaude?: (repo: string, checkout: string, model: string, draft: string) => void }) {
  const ws = useWorkspace();
  const { tabs, active, jobs } = ws;
  const byId = useMemo(() => new Map(ws.agents.map((a) => [a.id, a])), [ws.agents]);

  return (
    <>
      {tabs.length > 0 && (
        <nav className="tabs">
          {tabs.map((id) => {
            if (id.startsWith("chat:")) {
              const repo = chatRepo(id);
              const project = ws.projects.find(item => item.path === repo);
              return <div key={id} className={`tab ${id === active ? "active" : ""}`}>
                <button className="tab-label" onClick={() => ws.setActive(id)}>Chat · {project?.name ?? repo}</button>
                <button className="tab-action" title="Close this tab" onClick={() => ws.closeTab(id)}>×</button>
              </div>;
            }
            if (id.startsWith(BUILD_TAB)) {
              const job = jobs[id.slice(BUILD_TAB.length)];
              return (
                <div key={id} className={`tab ${id === active ? "active" : ""}`}>
                  <button className="tab-label" onClick={() => ws.setActive(id)}>
                    <JobDot job={job} />
                    {job ? `${job.info.kind} · ${job.info.title}` : "job"}
                  </button>
                  <button className="tab-action" title="Close this tab" onClick={() => ws.closeTab(id)}>
                    ×
                  </button>
                </div>
              );
            }
            const agent = byId.get(id);
            return (
              <div key={id} className={`tab ${id === active ? "active" : ""}`}>
                <button className="tab-label" onClick={() => ws.setActive(id)}>
                  <StatusDot agent={agent} />
                  {agent ? `${agent.cmd} · ${agent.branch}` : `agent ${id}`}
                  <AttentionBadge agent={agent} />
                </button>
                {agent?.status.state === "running" && (
                  <button
                    className="tab-action"
                    title="Stop the agent's process (the worktree is kept)"
                    onClick={() => void ws.stopAgent(id)}
                  >
                    Stop
                  </button>
                )}
                <button
                  className="tab-action"
                  title="Close this tab (the agent keeps running)"
                  onClick={() => ws.closeTab(id)}
                >
                  ×
                </button>
              </div>
            );
          })}
        </nav>
      )}
      <div className="terminals">
        {tabs.filter(id => id.startsWith("chat:")).map(id => <AgentChat key={id} repo={chatRepo(id)} checkout={chatParts(id)[1]} visible={id === active} initialDraft={initialDrafts[id]} initialModel={initialModels[id]} onClaude={onClaude ? (model, draft) => onClaude(chatRepo(id), chatParts(id)[1], model, draft) : undefined} />)}
        {tabs.map((id) => {
          if (!id.startsWith(BUILD_TAB)) return null;
          const job = jobs[id.slice(BUILD_TAB.length)];
          return job ? (
            <BuildView
              key={id}
              job={job}
              visible={id === active}
              onCancel={() => void ws.cancelJob(job.info.id)}
              onLoad={() => void ws.loadJob(job.info.id).catch(ws.report)}
            />
          ) : null;
        })}
        {tabs
          .filter((id) => !id.startsWith(BUILD_TAB) && !id.startsWith("chat:"))
          .map((id) => (
            <AgentView
              key={id}
              client={ws.client}
              id={id}
              agent={byId.get(id)}
              visible={id === active}
              onExit={() => void ws.refresh()}
            />
          ))}
        <div className="home-layer" style={{ display: active ? "none" : "flex" }}>
          {home ?? <div className="empty muted">Start a conversation to begin.</div>}
        </div>
      </div>
    </>
  );
}
