// A thread several members share with one agent: who wrote what, who is
// here, what waits, and what the agent asks (decision 025).

import { memo, useEffect, useId, useRef, useState } from "react";
import type { FormEvent, KeyboardEvent } from "react";
import { ArrowUp, Check, ListPlus, MessagesSquare, Pencil, Play, Square, Trash2, X } from "lucide-react";
import { Badge } from "../../components/ui/badge";
import { Bubble, BubbleContent } from "../../components/ui/bubble";
import { Button } from "../../components/ui/button";
import { IconTooltip } from "../../components/ui/icon-tooltip";
import { InputGroup, InputGroupAddon, InputGroupButton } from "../../components/ui/input-group";
import { Message, MessageContent, MessageHeader } from "../../components/ui/message";
import { Spinner } from "../../components/ui/spinner";
import { Textarea } from "../../components/ui/textarea";
import { PromptInputTextarea } from "../../components/ai-elements/prompt-input";
import type { ChatApproval } from "../../proto/ChatApproval";
import type { ChatPresence } from "../../proto/ChatPresence";
import type { ChatQueueItem } from "../../proto/ChatQueueItem";
import { ChatMarkdown } from "../agents/ChatMarkdown";
import { providerNames } from "./providers";
import { endedText, initials, revealed, typingText, type ThreadItem } from "./thread";
import { useWorkspace } from "../../shell/store";
import { useThread } from "./useThread";
import "../agents/chat.css";
import "./shared-chat.css";

/** Closer to the end than this, the view follows new text. */
const FOLLOW_PX = 80;

export function SharedThread({ id, visible }: { id: string; visible: boolean }) {
  const { thread, info, presence, link, error, outbox, run, send, typing, clearError } = useThread(id);
  const { signIn } = useWorkspace();
  const inputId = useId();
  const [draft, setDraft] = useState("");
  const [stopping, setStopping] = useState(false);
  const history = useRef<HTMLDivElement>(null);
  const follow = useRef(true);
  const me = info?.you.id;
  const live = link === "live";
  const canSend = info?.can_send !== false && link !== "closed";
  const pending = thread.items.filter((item) => item.type === "approval" && item.approval.state === "pending");

  useEffect(() => { if (!thread.running) setStopping(false); }, [thread.running]);
  useEffect(() => {
    const element = history.current;
    if (visible && follow.current && element) element.scrollTop = element.scrollHeight;
  }, [thread, outbox, visible]);

  const submit = (event?: FormEvent) => {
    event?.preventDefault();
    const text = draft.trim();
    if (!text || !canSend) return;
    follow.current = true;
    setDraft("");
    typing(false);
    send(text, (refused) => setDraft((now) => now || refused));
  };
  const onKey = (event: KeyboardEvent) => {
    if (event.key !== "Enter" || event.shiftKey || event.nativeEvent.isComposing) return;
    event.preventDefault();
    submit();
  };
  const stop = async () => {
    setStopping(true);
    if (!(await run((client) => client.call("chat.stop", { thread: id })))) setStopping(false);
  };

  const title = thread.title || info?.thread.title || "New shared chat";
  const typists = live ? typingText(presence, me) : "";
  const waits = thread.running || thread.queue.length > 0;
  const sendLabel = waits ? "Add to queue" : "Send message";
  const ownerOnly = info?.login === "subscription" && info.thread.owner.id !== me;

  return (
    <section className="agent-chat shared-chat" aria-label="Shared chat" style={{ display: visible ? "flex" : "none" }}>
      <header className="shared-bar">
        <div className="shared-title">
          <h2>{title}</h2>
          {info && <p title={info.thread.worktree}>{providerNames[info.thread.provider]}{info.thread.model && ` · ${info.thread.model}`} · started by {info.thread.owner.name} · {info.thread.branch}</p>}
        </div>
        <People presence={presence} me={me} />
      </header>
      <div
        className="chat-history"
        ref={history}
        aria-live="polite"
        aria-label="Conversation"
        onScroll={({ currentTarget: at }) => { follow.current = at.scrollHeight - at.scrollTop - at.clientHeight < FOLLOW_PX; }}
      >
        {live && thread.items.length === 0 && outbox.length === 0 && (
          <div className="chat-empty"><MessagesSquare size={22} aria-hidden="true" /><h2>Start a conversation</h2><p>Everyone with access to this project can read along, add messages and answer the agent's requests.</p></div>
        )}
        {thread.items.map((item) => <Item key={`${item.type}:${item.id}`} item={item} me={me} />)}
        {outbox.map((message) => (
          <Message key={message.key} className="chat-message chat-user shared-sending" align="end">
            <MessageContent>
              <MessageHeader>{live ? "Sending…" : "Will be sent when reconnected"}</MessageHeader>
              <Bubble align="end" variant="muted"><BubbleContent>{message.text}</BubbleContent></Bubble>
            </MessageContent>
          </Message>
        ))}
        {thread.running && live && pending.length === 0 && <div className="chat-working" role="status">Working…</div>}
      </div>
      <div className="chat-controls">
        {link !== "live" && (
          <div className="chat-connection" role="status">
            <div>
              <strong>{link === "closed" ? "This thread is not available" : link === "connecting" ? "Opening the thread…" : "Connection lost. Reconnecting…"}</strong>
              {link === "closed" && <p>It was removed, or you no longer have access to its project.</p>}
              {link === "reconnecting" && <p>The agent keeps working. You will see everything you missed.</p>}
            </div>
            {link !== "closed" && <Spinner aria-hidden="true" />}
          </div>
        )}
        {pending.map((item) => item.type === "approval" && (
          <ApprovalCard
            key={item.id}
            approval={item.approval}
            me={me}
            disabled={!live}
            onAnswer={(allow) => run((client) => client.call("chat.approve", { thread: id, approval: item.id, allow }))}
          />
        ))}
        {thread.queue.length > 0 && (
          <section className="shared-queue" aria-label="Queue">
            <div className="shared-queue-head">
              <span>{thread.queue.length === 1 ? "1 message waiting" : `${thread.queue.length} messages waiting`}{thread.paused && " · paused"}</span>
              {thread.paused && <Button variant="outline" size="xs" type="button" disabled={!live} onClick={() => void run((client) => client.call("chat.queue.resume", { thread: id }))}><Play aria-hidden="true" /> Run queue</Button>}
            </div>
            <ol>
              {thread.queue.map((item) => (
                <Waiting
                  key={item.id}
                  item={item}
                  mine={item.author.id === me}
                  disabled={!live}
                  onEdit={(text) => run((client) => client.call("chat.queue.edit", { thread: id, id: item.id, text }))}
                  onCancel={() => run((client) => client.call("chat.queue.cancel", { thread: id, id: item.id }))}
                />
              ))}
            </ol>
          </section>
        )}
        {error && <div className="shared-error" role="alert"><span>{error}</span><IconTooltip label="Dismiss"><Button variant="ghost" size="icon-xs" type="button" aria-label="Dismiss" onClick={clearError}><X aria-hidden="true" /></Button></IconTooltip></div>}
        <p className="shared-typing" role="status" aria-label="Typing">{typists}</p>
        <form onSubmit={submit}>
          <InputGroup className="chat-compose">
            <label className="sr-only" htmlFor={inputId}>Message</label>
            <PromptInputTextarea
              id={inputId}
              rows={1}
              value={draft}
              disabled={!canSend}
              placeholder={canSend ? "Message everyone here and the agent…" : "You can read this thread"}
              onChange={(event) => { setDraft(event.target.value); typing(event.target.value.trim() !== ""); }}
              onBlur={() => typing(false)}
              onKeyDown={onKey}
            />
            <InputGroupAddon align="inline-end" className="chat-compose-action">
              {thread.running && <IconTooltip label={stopping ? "Stopping…" : "Stop the agent"} disabled={!live || stopping || !canSend}><InputGroupButton variant="outline" size="icon-sm" className="shared-stop" type="button" aria-label={stopping ? "Stopping…" : "Stop"} disabled={!live || stopping || !canSend} onClick={() => void stop()}><Square aria-hidden="true" /></InputGroupButton></IconTooltip>}
              <IconTooltip label={draft.trim() ? sendLabel : "Write a message to send"} disabled={!canSend || !draft.trim()}><InputGroupButton variant="default" size="icon-sm" className="chat-send" type="submit" aria-label={sendLabel} disabled={!canSend || !draft.trim()}>{waits ? <ListPlus size={16} aria-hidden="true" /> : <ArrowUp size={16} aria-hidden="true" />}</InputGroupButton></IconTooltip>
            </InputGroupAddon>
          </InputGroup>
        </form>
        {info && <p className="chat-footnote">{ownerOnly
          ? `This thread runs on ${info.thread.owner.name}'s personal subscription, so only they can send messages.`
          : info.login === "none"
            ? `${info.thread.owner.id === me ? "You are" : `${info.thread.owner.name} is`} not signed in to ${providerNames[info.thread.provider]} on this hub yet.`
            : info.login === "subscription"
              ? "Runs on your personal subscription. Others can read along; only you can send messages."
              : `Runs on ${info.thread.owner.id === me ? "your" : `${info.thread.owner.name}'s`} API key.`}
          {info.thread.owner.id === me && <> <button type="button" className="shared-sign-in" onClick={() => signIn(info.thread.provider)}>{info.login === "none" ? "Sign in" : "Change"}</button></>}</p>}
      </div>
    </section>
  );
}

function People({ presence, me }: { presence: ChatPresence[]; me?: string }) {
  if (presence.length === 0) return null;
  return (
    <ul className="shared-people" aria-label="Here now">
      {presence.map(({ member, typing }) => {
        const name = member.id === me ? `${member.name} (you)` : member.name;
        return (
          <li key={member.id}>
            <IconTooltip label={name}><span className={`shared-face${typing ? " typing" : ""}`} role="img" aria-label={name} tabIndex={0}>{initials(member.name)}</span></IconTooltip>
          </li>
        );
      })}
    </ul>
  );
}

/** Memoised: while the agent writes, only its last message changes. */
const Item = memo(function Item({ item, me }: { item: ThreadItem; me?: string }) {
  switch (item.type) {
    case "message": {
      const mine = item.author !== undefined && item.author.id === me;
      return (
        <Message className={`chat-message ${mine ? "chat-user" : item.author ? "shared-member" : "chat-assistant"}`} align={mine ? "end" : "start"}>
          <MessageContent>
            <MessageHeader>{item.author ? (mine ? `${item.author.name} (you)` : item.author.name) : "Agent"}</MessageHeader>
            {item.author
              ? <Bubble align={mine ? "end" : "start"} variant="muted"><BubbleContent>{item.text}</BubbleContent></Bubble>
              : <ChatMarkdown text={item.text} />}
          </MessageContent>
        </Message>
      );
    }
    case "tool": {
      const { tool } = item;
      const state = tool.status === "running" ? <Spinner aria-label="Running" /> : tool.status === "done" ? <Check aria-label="Done" /> : <X aria-label="Failed" />;
      const line = <><span className={`shared-tool-state ${tool.status}`}>{state}</span><span className="shared-tool-name">{tool.name}</span><code>{tool.title}</code></>;
      return tool.output
        ? <details className="chat-message shared-tool"><summary>{line}</summary><pre>{tool.output}</pre></details>
        : <div className="chat-message shared-tool"><div className="shared-tool-line">{line}</div></div>;
    }
    case "approval": {
      const { approval } = item;
      // An open one is above the composer, where it can be answered.
      if (approval.state === "pending") return null;
      const outcome = approval.state === "expired" ? "Nobody answered" : `${approval.by?.name ?? "Someone"} ${approval.state === "allowed" ? "allowed" : "denied"}`;
      return <div className="chat-message shared-answer"><Badge variant="outline">{outcome}</Badge><code>{revealed(approval.detail)}</code></div>;
    }
    case "ended":
      return <article className="chat-message chat-notice"><span>Notice</span><div>{endedText(item.turn)}</div></article>;
  }
});

function ApprovalCard({ approval, me, disabled, onAnswer }: { approval: ChatApproval; me?: string; disabled: boolean; onAnswer: (allow: boolean) => Promise<boolean> }) {
  const [sent, setSent] = useState(false);
  const { only } = approval;
  const mayAllow = !only || only.id === me;
  const answer = async (allow: boolean) => {
    setSent(true);
    if (!(await onAnswer(allow))) setSent(false);
  };
  return (
    <div className="chat-question">
      <section className="flex flex-col gap-3 rounded-lg border bg-card p-4 text-card-foreground" aria-label={`Approval: ${approval.title}`}>
        <div>
          <p className="text-sm font-medium">The agent asks for approval: {approval.title}</p>
          {approval.reason && <p className="text-xs text-muted-foreground">Its reason: {approval.reason}</p>}
          <p className="text-xs text-muted-foreground">{!only ? "The first answer from anyone here counts." : mayAllow ? "This uses your access, so only you can allow it." : `This uses ${only.name}'s access, so only they can allow it. Anyone can deny it.`}</p>
        </div>
        <pre className="shared-detail" tabIndex={0}>{revealed(approval.detail)}</pre>
        <div className="flex justify-end gap-2">
          <Button type="button" variant="ghost" size="sm" disabled={disabled || sent} onClick={() => void answer(false)}>Deny</Button>
          <Button type="button" size="sm" disabled={disabled || sent || !mayAllow} onClick={() => void answer(true)}>Allow once</Button>
        </div>
      </section>
    </div>
  );
}

function Waiting({ item, mine, disabled, onEdit, onCancel }: { item: ChatQueueItem; mine: boolean; disabled: boolean; onEdit: (text: string) => Promise<boolean>; onCancel: () => Promise<boolean> }) {
  const [text, setText] = useState<string | null>(null);
  const save = async (event: FormEvent) => {
    event.preventDefault();
    if (text?.trim() && await onEdit(text.trim())) setText(null);
  };
  if (text !== null) {
    return (
      <li>
        <form className="shared-queue-edit" onSubmit={(event) => void save(event)}>
          <Textarea autoFocus aria-label="Edit waiting message" rows={2} value={text} onChange={(event) => setText(event.target.value)} onKeyDown={(event) => { if (event.key === "Escape") { event.stopPropagation(); setText(null); } }} />
          <div className="flex justify-end gap-2">
            <Button type="button" variant="ghost" size="xs" onClick={() => setText(null)}>Discard changes</Button>
            <Button type="submit" size="xs" disabled={disabled || !text.trim()}>Save</Button>
          </div>
        </form>
      </li>
    );
  }
  return (
    <li>
      <strong>{item.author.name}</strong>
      <span className="shared-queue-text">{item.text}</span>
      {mine && (
        <span className="shared-queue-actions">
          <IconTooltip label="Edit" disabled={disabled}><Button type="button" variant="ghost" size="icon-xs" aria-label="Edit waiting message" disabled={disabled} onClick={() => setText(item.text)}><Pencil aria-hidden="true" /></Button></IconTooltip>
          <IconTooltip label="Remove from queue" disabled={disabled}><Button type="button" variant="ghost" size="icon-xs" aria-label="Remove from queue" disabled={disabled} onClick={() => void onCancel()}><Trash2 aria-hidden="true" /></Button></IconTooltip>
        </span>
      )}
    </li>
  );
}
