// What a shared thread looks like after its events (decision 025). Pure, so
// a replay and the live stream give the same thread.

import type { ChatApproval } from "../../proto/ChatApproval";
import type { ChatEvent } from "../../proto/ChatEvent";
import type { ChatMember } from "../../proto/ChatMember";
import type { ChatPresence } from "../../proto/ChatPresence";
import type { ChatQueueItem } from "../../proto/ChatQueueItem";
import type { ChatTool } from "../../proto/ChatTool";
import type { ChatTurn } from "../../proto/ChatTurn";
import type { ChatTurnError } from "../../proto/ChatTurnError";

export type ThreadItem =
  | { type: "message"; id: string; author?: ChatMember; text: string }
  | { type: "tool"; id: string; tool: ChatTool }
  | { type: "approval"; id: string; approval: ChatApproval }
  | { type: "ended"; id: string; turn: ChatTurn };

export type ThreadState = {
  /** The last event applied; where the next `chat.open` goes on. */
  seq: number;
  title: string | null;
  items: ThreadItem[];
  queue: ChatQueueItem[];
  paused: boolean;
  running: boolean;
};

export const emptyThread: ThreadState = { seq: 0, title: null, items: [], queue: [], paused: false, running: false };

/**
 * The thread after `events`. Ones it already has are skipped; null when some
 * in between are missing, and the thread has to be opened again.
 */
export function applyEvents(state: ThreadState, events: ChatEvent[]): ThreadState | null {
  const next = { ...state, items: [...state.items] };
  // What changes is nearly always near the end.
  const find = (type: ThreadItem["type"], id: string) => {
    let at = next.items.length - 1;
    while (at >= 0 && (next.items[at].type !== type || next.items[at].id !== id)) at--;
    return at;
  };
  const put = (item: ThreadItem) => {
    const at = find(item.type, item.id);
    if (at < 0) next.items.push(item);
    else next.items[at] = item;
  };
  for (const { seq, body } of events) {
    if (seq <= next.seq) continue;
    if (seq !== next.seq + 1) return null;
    next.seq = seq;
    switch (body.kind) {
      case "message":
        put({ type: "message", id: body.message.id, author: body.message.author, text: body.message.text });
        break;
      case "delta": {
        const old = next.items[find("message", body.message)] as ThreadItem | undefined;
        put({ type: "message", id: body.message, text: (old?.type === "message" ? old.text : "") + body.text });
        break;
      }
      case "tool":
        put({ type: "tool", id: body.tool.id, tool: body.tool });
        break;
      case "approval":
        put({ type: "approval", id: body.approval.id, approval: body.approval });
        break;
      case "queue":
        next.queue = body.items;
        next.paused = body.paused;
        break;
      case "title":
        next.title = body.title;
        break;
      case "turn": {
        const turn = body.turn;
        next.running = turn.state === "running";
        if (next.running) break;
        // Nothing of an ended turn still runs, whatever it last said.
        next.items = next.items.map((item) =>
          item.type === "tool" && item.tool.turn === turn.id && item.tool.status === "running"
            ? { ...item, tool: { ...item.tool, status: "failed" } }
            : item,
        );
        if (turn.state !== "completed") put({ type: "ended", id: turn.id, turn });
        break;
      }
    }
  }
  return next;
}

const failures: Record<ChatTurnError, string> = {
  not_installed: "The agent is not installed on the hub.",
  not_signed_in: "The owner of this thread is not signed in to the agent on the hub.",
  usage_limit: "The owner's plan or API key has no usage left for now.",
  owner_only: "This message was not run: the thread uses its owner's personal subscription.",
  access_removed: "This message was not run: its author or the thread's owner no longer has access to the project.",
  session_lost: "The agent lost its memory of this conversation. The next message starts it anew in the same worktree.",
  provider: "The agent failed. Try again, or check it on the hub.",
};

/** Why a turn did not complete, in a sentence. */
export function endedText(turn: ChatTurn): string {
  switch (turn.state) {
    case "stopped":
      return turn.stopped_by ? `${turn.stopped_by.name} stopped the agent.` : "The agent was stopped.";
    case "interrupted":
      return "The hub restarted while the agent was working. It was not resumed.";
    default:
      return failures[turn.error ?? "provider"];
  }
}

/** "Ann is typing…" for everyone but `me`. */
export function typingText(presence: ChatPresence[], me: string | undefined): string {
  const names = presence.filter((one) => one.typing && one.member.id !== me).map((one) => one.member.name);
  if (names.length === 0) return "";
  if (names.length === 1) return `${names[0]} is typing…`;
  if (names.length === 2) return `${names[0]} and ${names[1]} are typing…`;
  return `${names.length} people are typing…`;
}

/**
 * Text a member decides by, with characters that hide or reorder it spelled
 * out: a command must not look like another one.
 */
export function revealed(text: string): string {
  return text.replace(
    /[\u0000-\u0008\u000b-\u001f\u007f-\u009f\u00ad\u061c\u180e\u200b-\u200f\u2028-\u202e\u2060-\u206f\ufeff]/g,
    (char) => `\\u{${char.charCodeAt(0).toString(16)}}`,
  );
}

export function initials(name: string): string {
  const words = name.trim().split(/\s+/);
  const letters = words.length > 1 ? [words[0], words[words.length - 1]] : words;
  return letters.map((word) => [...word][0] ?? "").join("").toUpperCase() || "?";
}
