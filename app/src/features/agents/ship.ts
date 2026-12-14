// Shipping an agent's work: commit it, merge it into the main checkout,
// open a pull request, or throw it away. The workspace store exposes these
// as `ws.ship`; each refreshes the agent list after it changes something.

import { useMemo } from "react";
import type { RigClient } from "../../lib/rpc";
import type { AgentCommitResult } from "../../proto/AgentCommitResult";
import type { AgentMergeResult } from "../../proto/AgentMergeResult";
import type { AgentPrResult } from "../../proto/AgentPrResult";
import type { AgentShipInfoResult } from "../../proto/AgentShipInfoResult";

export type ShipActions = {
  /** Branch to merge into, uncommitted files, commits ahead, `gh` present. */
  info: (id: string) => Promise<AgentShipInfoResult>;
  commit: (id: string, message: string) => Promise<AgentCommitResult>;
  merge: (id: string) => Promise<AgentMergeResult>;
  /** Removes the worktree and branch and closes the tab. `kill` stops a running agent first. */
  discard: (id: string, kill: boolean) => Promise<void>;
  pr: (id: string, title?: string) => Promise<AgentPrResult>;
};

export function useShipActions(
  client: RigClient,
  refresh: () => Promise<void>,
  closeTab: (id: string) => void,
): ShipActions {
  return useMemo(
    () => ({
      info: (id) => client.call("agent.ship_info", { id }),
      commit: async (id, message) => {
        const result = await client.call("agent.commit", { id, message });
        void refresh();
        return result;
      },
      merge: async (id) => {
        const result = await client.call("agent.merge", { id });
        void refresh();
        return result;
      },
      discard: async (id, kill) => {
        await client.call("agent.discard", { id, kill });
        closeTab(id);
        await refresh();
      },
      pr: (id, title) => client.call("agent.pr", { id, title: title || undefined }),
    }),
    [client, refresh, closeTab],
  );
}

/** An error's text without the `agent.merge: ` method prefix. */
export function shipError(e: unknown): string {
  const text = e instanceof Error ? e.message : String(e);
  return text.replace(/^agent\.[a-z_]+: /, "");
}

/** One line on what `agent.merge` did. */
export function mergeSummary(result: AgentMergeResult): string {
  switch (result.outcome) {
    case "up_to_date":
      return `${result.into} already has every commit of this branch.`;
    case "fast_forward":
      return `Fast-forwarded ${result.into} to ${result.commit.slice(0, 8)}.`;
    case "merge_commit":
      return `Merged into ${result.into} with merge commit ${result.commit.slice(0, 8)}.`;
    case "conflict": {
      const n = result.paths.length;
      return `Merging into ${result.into} conflicts in ${n} file${n === 1 ? "" : "s"}; the merge was undone and nothing changed:`;
    }
  }
}
