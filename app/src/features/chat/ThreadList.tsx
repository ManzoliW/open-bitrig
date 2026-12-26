import { useState } from "react";
import { KeyRound, MessagesSquare, Plus } from "lucide-react";
import { useWorkspace, THREAD_TAB } from "../../shell/store";
import { IconButton } from "../sidebar/Sidebar";
import { NewThreadDialog } from "./NewThreadDialog";
import "./thread-list.css";

/** The hub's shared threads in the sidebar; nothing when there is no hub. */
export function ThreadList() {
  const ws = useWorkspace();
  const [creating, setCreating] = useState(false);
  if (ws.threads === null) return null;
  return (
    <section className="sb-threads" aria-label="Shared chats">
      <div className="sb-header">
        <span className="sb-title">Shared chats</span>
        <IconButton label="Your agent sign-ins" onClick={() => ws.signIn("codex")}><KeyRound size={14} /></IconButton>
        <IconButton label="New shared chat" onClick={() => setCreating(true)}><Plus size={15} /></IconButton>
      </div>
      {ws.threads.length === 0 && <p className="sb-hint muted small">Start a chat your whole team can join.</p>}
      {ws.threads.map((thread) => {
        const state = thread.waiting_approvals > 0 ? "Needs an answer" : thread.running ? "Working" : null;
        return (
          <button
            key={thread.id}
            type="button"
            className={`sb-thread${ws.active === THREAD_TAB + thread.id ? " selected" : ""}`}
            title={`${thread.project}\nStarted by ${thread.owner.name}`}
            onClick={() => ws.openTab(THREAD_TAB + thread.id)}
          >
            <MessagesSquare size={14} aria-hidden="true" />
            <span className="sb-thread-title">{thread.title || "New shared chat"}</span>
            {state && <span className={`sb-thread-state${thread.waiting_approvals > 0 ? " asks" : ""}`}>{state}</span>}
          </button>
        );
      })}
      {creating && <NewThreadDialog onClose={() => setCreating(false)} />}
    </section>
  );
}
