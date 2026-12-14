import { describe, expect, it } from "vitest";
import type { AgentInfo } from "../../proto/AgentInfo";
import {
  attentionCount,
  attentionMap,
  newlyNeedingAttention,
  notificationText,
  seenNow,
  titleWithCount,
} from "./attention";
import { addAgent, removeAgent, upsertAgent } from "../../shell/lists";

const agent = (id: string, extra: Partial<AgentInfo> = {}): AgentInfo => ({
  id,
  cmd: "claude",
  args: [],
  branch: `rig/claude-${id}`,
  worktree: `C:\\rig\\worktrees\\${id}`,
  repo: "C:\\src\\app",
  status: { state: "running" },
  attention: "none",
  ...extra,
});

describe("window title", () => {
  it("counts agents that need the user", () => {
    const agents = [
      agent("1", { attention: "waiting" }),
      agent("2"),
      agent("3", { attention: "done", status: { state: "exited", code: 0 } }),
    ];
    expect(attentionCount(agents)).toBe(2);
    expect(titleWithCount("rig", 2)).toBe("(2) rig");
    expect(titleWithCount("rig", 0)).toBe("rig");
  });
});

describe("which notifications to send", () => {
  const away = { focused: false, visibleAgent: "1" };
  const watching1 = { focused: true, visibleAgent: "1" };

  it("notifies about agents that start needing the user", () => {
    const before = attentionMap([agent("1"), agent("2")]);
    const now = [agent("1", { attention: "waiting" }), agent("2")];
    expect(newlyNeedingAttention(before, now, away).map((a) => a.id)).toEqual(["1"]);
  });

  it("does not notify about the agent being watched", () => {
    const before = attentionMap([agent("1"), agent("2")]);
    const now = [agent("1", { attention: "waiting" }), agent("2", { attention: "waiting" })];
    expect(newlyNeedingAttention(before, now, watching1).map((a) => a.id)).toEqual(["2"]);
  });

  it("notifies once per change, again when the kind changes", () => {
    const waiting = [agent("1", { attention: "waiting" })];
    expect(newlyNeedingAttention(attentionMap(waiting), waiting, away)).toEqual([]);
    const done = [agent("1", { attention: "done", status: { state: "exited", code: 0 } })];
    expect(newlyNeedingAttention(attentionMap(waiting), done, away)).toHaveLength(1);
    // Cleared: nothing to say.
    expect(newlyNeedingAttention(attentionMap(waiting), [agent("1")], away)).toEqual([]);
  });

  it("notifies about a new agent that already needs the user", () => {
    expect(newlyNeedingAttention(new Map(), [agent("4", { attention: "failed" })], away)).toHaveLength(1);
  });

  it("marks the watched agent seen, only in a focused window", () => {
    const agents = [agent("1", { attention: "waiting" }), agent("2", { attention: "waiting" })];
    expect(seenNow(agents, watching1).map((a) => a.id)).toEqual(["1"]);
    expect(seenNow(agents, away)).toEqual([]);
    expect(seenNow([agent("1")], watching1)).toEqual([]);
  });

  it("says what the agent wants", () => {
    expect(notificationText(agent("1", { attention: "waiting", attention_message: "Approve Bash?" }))).toEqual({
      title: "claude · rig/claude-1 needs you",
      body: "Approve Bash?",
    });
    expect(notificationText(agent("1", { attention: "waiting" })).body).toMatch(/waiting/);
    expect(
      notificationText(agent("1", { attention: "failed", status: { state: "exited", code: 2 } })).body,
    ).toMatch(/code 2/);
    expect(notificationText(agent("1", { attention: "done" })).title).toMatch(/finished$/);
  });
});

describe("applying pushed agent changes", () => {
  it("replaces in place, adds new ones at the end, removes", () => {
    const list = [agent("1"), agent("2")];
    const changed = upsertAgent(list, agent("1", { attention: "waiting" }));
    expect(changed.map((a) => [a.id, a.attention])).toEqual([
      ["1", "waiting"],
      ["2", "none"],
    ]);
    expect(upsertAgent(list, agent("3")).map((a) => a.id)).toEqual(["1", "2", "3"]);
    expect(removeAgent(list, "1").map((a) => a.id)).toEqual(["2"]);
  });

  it("never lets a reply's older copy replace a pushed one", () => {
    const pushed = [agent("1", { attention: "waiting" })];
    expect(addAgent(pushed, agent("1"))).toBe(pushed);
    expect(addAgent([], agent("1"))).toHaveLength(1);
  });
});
