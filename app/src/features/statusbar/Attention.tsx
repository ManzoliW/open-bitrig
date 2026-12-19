// Status bar items for agents that need the user: how many (a click opens
// the first), and a one-time offer to turn on desktop notifications. The
// browser is asked for permission only when the user clicks the offer.

import { Bell, BellOff } from "lucide-react";
import { IconTooltip } from "../../components/ui/icon-tooltip";
import { useWorkspace } from "../../shell/store";
import { needsAttention } from "../agents/attention";
import {
  dismissPrompt,
  requestPermission,
  useNotificationsEnabled,
  usePermission,
  usePromptDismissed,
} from "../agents/desktopNotify";

export function Agents() {
  const { agents, attentionCount, openTab } = useWorkspace();
  if (attentionCount === 0) return null;
  const first = agents.find(needsAttention);
  const text = `${attentionCount} ${attentionCount === 1 ? "agent needs" : "agents need"} you`;
  return (
    <button
      type="button"
      className="status-item status-btn attention-count"
      title={first ? `Show ${first.cmd} · ${first.branch}` : undefined}
      onClick={() => first && openTab(first.id)}
    >
      <Bell size={12} strokeWidth={2.5} aria-hidden="true" />
      {text}
    </button>
  );
}

export function NotificationOffer() {
  const enabled = useNotificationsEnabled();
  const permission = usePermission();
  const dismissed = usePromptDismissed();
  if (!enabled || dismissed || permission !== "default") return null;
  return (
    <span className="status-item notify-offer">
      <button
        type="button"
        className="status-btn"
        title="Get a desktop notification when an agent needs you and this window is not in front"
        onClick={() => void requestPermission()}
      >
        <Bell size={12} aria-hidden="true" /> <span className="status-link">Turn on notifications</span>
      </button>
      <IconTooltip label="Not now (the command palette can turn notifications on or off)"><button
        type="button"
        className="status-btn muted"
        aria-label="Dismiss"
        onClick={dismissPrompt}
      >
        <BellOff size={12} aria-hidden="true" />
      </button></IconTooltip>
    </span>
  );
}
