// Which agents need the user, as rigd reports it (`AgentInfo.attention`),
// and what the window does about it: the count in the title, which agents
// get a desktop notification, which get marked seen. Pure, so it is tested
// without a browser; `useAttention.ts` wires it to the page.

import type { AgentInfo } from "../../proto/AgentInfo";
import type { AgentAttention } from "../../proto/AgentAttention";

export function needsAttention(agent: AgentInfo | undefined): boolean {
  return !!agent && agent.attention !== undefined && agent.attention !== "none";
}

export function attentionCount(agents: AgentInfo[]): number {
  return agents.filter(needsAttention).length;
}

/** `(2) rig` while two agents need the user, else `rig`. */
export function titleWithCount(base: string, count: number): string {
  return count > 0 ? `(${count}) ${base}` : base;
}

export function attentionLabel(attention: AgentAttention | undefined): string {
  switch (attention) {
    case "waiting":
      return "Needs you";
    case "done":
      return "Finished";
    case "failed":
      return "Failed";
    default:
      return "";
  }
}

/** What the user is looking at: the window's focus and the agent tab shown. */
export type View = { focused: boolean; visibleAgent: string | null };

/** Whether the user can see agent `id` right now. */
export function isWatched(id: string, view: View): boolean {
  return view.focused && view.visibleAgent === id;
}

/**
 * Agents that started needing the user since `before` (attention by id),
 * and are not being watched: the ones to notify about. An agent whose
 * attention only changes kind (waiting, then done) counts again.
 */
export function newlyNeedingAttention(
  before: ReadonlyMap<string, AgentAttention>,
  agents: AgentInfo[],
  view: View,
): AgentInfo[] {
  return agents.filter(
    (a) =>
      needsAttention(a) &&
      before.get(a.id) !== a.attention &&
      !isWatched(a.id, view),
  );
}

/** Attention by agent id, to compare the next list against. */
export function attentionMap(agents: AgentInfo[]): Map<string, AgentAttention> {
  return new Map(agents.map((a) => [a.id, a.attention ?? "none"]));
}

/** Agents with attention the user is now looking at: mark them seen. */
export function seenNow(agents: AgentInfo[], view: View): AgentInfo[] {
  return agents.filter((a) => needsAttention(a) && isWatched(a.id, view));
}

/** Title and body of the desktop notification for `agent`. */
export function notificationText(agent: AgentInfo): { title: string; body: string } {
  const who = `${agent.cmd} · ${agent.branch}`;
  switch (agent.attention) {
    case "done":
      return { title: `${who} finished`, body: "The agent's process exited." };
    case "failed": {
      const code = agent.status.state === "exited" ? agent.status.code : null;
      return {
        title: `${who} failed`,
        body: code === null ? "The agent's process ended." : `The agent's process exited with code ${code}.`,
      };
    }
    default:
      return {
        title: `${who} needs you`,
        body: agent.attention_message || "The agent is waiting for your input.",
      };
  }
}
