// Applying rigd's pushed changes to the shared lists. Pure, for tests.

import type { AgentInfo } from "../proto/AgentInfo";

/** `agent.changed`: adds or replaces `agent` in `list`, keeping the order. */
export function upsertAgent(list: AgentInfo[], agent: AgentInfo): AgentInfo[] {
  const at = list.findIndex((a) => a.id === agent.id);
  if (at < 0) return [...list, agent];
  const next = list.slice();
  next[at] = agent;
  return next;
}

/**
 * A reply's copy of `agent` (from `agent.spawn`): added if the list lacks
 * it, never replacing one, since a notification that overtook the reply
 * holds newer state.
 */
export function addAgent(list: AgentInfo[], agent: AgentInfo): AgentInfo[] {
  return list.some((a) => a.id === agent.id) ? list : [...list, agent];
}

/** `agent.removed`. */
export function removeAgent(list: AgentInfo[], id: string): AgentInfo[] {
  return list.filter((a) => a.id !== id);
}
