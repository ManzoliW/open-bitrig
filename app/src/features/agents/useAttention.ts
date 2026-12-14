// Wires agent attention to the page: the count in the window title,
// desktop notifications for agents that start needing the user while not
// watched, and `agent.seen` for an agent that is watched (its tab shown in
// a focused window).

import { useEffect, useRef, useState } from "react";
import type { RigClient } from "../../lib/rpc";
import type { AgentInfo } from "../../proto/AgentInfo";
import type { AgentAttention } from "../../proto/AgentAttention";
import {
  attentionCount,
  attentionMap,
  newlyNeedingAttention,
  notificationText,
  seenNow,
  titleWithCount,
  type View,
} from "./attention";
import { checkPermission, notificationsEnabled, showNotification } from "./desktopNotify";

const TITLE = "rig";

/** Whether this window has the keyboard focus and is not hidden. */
export function useWindowFocus(): boolean {
  const read = () => document.visibilityState === "visible" && document.hasFocus();
  const [focused, setFocused] = useState(read);
  useEffect(() => {
    const update = () => setFocused(read());
    window.addEventListener("focus", update);
    window.addEventListener("blur", update);
    document.addEventListener("visibilitychange", update);
    return () => {
      window.removeEventListener("focus", update);
      window.removeEventListener("blur", update);
      document.removeEventListener("visibilitychange", update);
    };
  }, []);
  return focused;
}

export function useAttention({
  client,
  agents,
  loaded,
  visibleAgent,
  openTab,
}: {
  client: RigClient;
  agents: AgentInfo[];
  /** The first `agent.list` is in: attention before it is not news. */
  loaded: boolean;
  visibleAgent: string | null;
  openTab: (id: string) => void;
}) {
  const focused = useWindowFocus();
  const view: View = { focused, visibleAgent };
  const before = useRef<Map<string, AgentAttention> | null>(null);
  const openRef = useRef(openTab);
  openRef.current = openTab;

  useEffect(() => {
    void checkPermission();
  }, []);

  const count = attentionCount(agents);
  useEffect(() => {
    document.title = titleWithCount(TITLE, count);
  }, [count]);
  useEffect(() => () => void (document.title = TITLE), []);

  // Watched agents are seen. rigd pushes the cleared state back.
  useEffect(() => {
    for (const agent of seenNow(agents, view)) {
      client.call("agent.seen", { id: agent.id }).catch(() => {});
    }
  }, [client, agents, focused, visibleAgent]);

  useEffect(() => {
    if (!loaded) return;
    const previous = before.current;
    before.current = attentionMap(agents);
    if (previous === null || !notificationsEnabled()) return;
    for (const agent of newlyNeedingAttention(previous, agents, view)) {
      const { title, body } = notificationText(agent);
      void showNotification(title, body, `rig-agent-${agent.id}`, () => openRef.current(agent.id));
    }
    // Only a new list is news; focus changes alone notify nobody.
  }, [loaded, agents]);

  return count;
}
