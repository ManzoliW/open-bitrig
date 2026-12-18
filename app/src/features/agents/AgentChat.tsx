import { useEffect, useId, useRef, useState } from "react";
import type { FormEvent } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { ArrowUp, ChevronDown, MessageSquare } from "lucide-react";
import Markdown from "react-markdown";
import { Message as MessageRoot, MessageContent, MessageHeader } from "../../components/ui/message";
import { Bubble, BubbleContent } from "../../components/ui/bubble";
import { InputGroup, InputGroupAddon, InputGroupButton } from "../../components/ui/input-group";
import { IconTooltip } from "../../components/ui/icon-tooltip";
import { PromptInputTextarea } from "../../components/ai-elements/prompt-input";
import { RigClient } from "../../lib/rpc";
import { findConnection } from "../../lib/connection";
import type { CodexEventParams } from "../../proto/CodexEventParams";
import "./chat.css";

type Model = { id: string; display_name: string };
type Message = { role: "user" | "assistant" | "notice"; text: string; itemId?: string };
type Connection = "disconnected" | "connecting" | "login" | "ready" | "unavailable";

/** Structured Codex events only; PTY output belongs in the Terminal view. */
export function AgentChat({ repo, checkout, visible, initialDraft = "", initialModel = "", onClaude, onWorktree }: { repo: string; checkout: string; visible: boolean; initialDraft?: string; initialModel?: string; onClaude?: (model: string, draft: string) => void; onWorktree?: (info: { path: string; base_commit: string } | null) => void }) {
  const socket = useRef<RigClient | null>(null);
  const alive = useRef(true);
  const inputId = useId();
  const [connection, setConnection] = useState<Connection>("disconnected");
  const [authMode, setAuthMode] = useState<"ChatGPT" | "API key" | "Unknown">("Unknown");
  const [models, setModels] = useState<Model[]>([]);
  const [model, setModel] = useState(initialModel);
  const [messages, setMessages] = useState<Message[]>([]);
  const [draft, setDraft] = useState(initialDraft);
  const [working, setWorking] = useState(false);
  const thread = useRef<string | null>(null);
  const worktree = useRef<string | null>(null);
  const [worktreeInfo, setWorktreeInfo] = useState<{ path: string; branch: string; source_checkout: string; base_commit: string } | null>(null);
  const worktreeCallback = useRef(onWorktree);
  worktreeCallback.current = onWorktree;
  useEffect(() => { worktreeCallback.current?.(worktreeInfo); }, [worktreeInfo]);
  const [turn, setTurn] = useState<string | null>(null);
  const activeTurn = useRef<string | null>(null);
  const endedTurns = useRef(new Set<string>());
  const [cancelling, setCancelling] = useState(false);
  const bottom = useRef<HTMLDivElement>(null);

  const onEvent = useRef<(event: CodexEventParams) => void>(() => {});
  onEvent.current = event => {
    if (event.kind === "login_completed") { setConnection("disconnected"); return; }
    if (event.kind === "login_failed") { setConnection("login"); return; }
    if (event.kind === "disconnected") {
      thread.current = null;
      activeTurn.current = null;
      setTurn(null);
      setWorking(false);
      setCancelling(false);
      setConnection("unavailable");
      setMessages(previous => [...previous, { role: "notice", text: "Codex disconnected. Reconnect to continue in a new conversation." }]);
      return;
    }
    if (!thread.current || event.thread_id !== thread.current) return;
    if (event.turn_id && (endedTurns.current.has(event.turn_id) || (activeTurn.current && activeTurn.current !== event.turn_id))) return;
    if (["completed", "failed", "interrupted"].includes(event.kind)) {
      if (event.turn_id) endedTurns.current.add(event.turn_id);
      activeTurn.current = null;
      setTurn(null);
    }
    if (event.kind === "delta" && event.text) {
      const delta = event.text;
      setMessages(previous => {
        const next = [...previous];
        const last = next[next.length - 1];
        if (last?.role === "assistant" && last.itemId === event.item_id) next[next.length - 1] = { ...last, text: last.text + delta };
        else next.push({ role: "assistant", text: delta, itemId: event.item_id });
        return next;
      });
    } else if (event.kind === "approval_required") {
      setMessages(previous => [...previous, { role: "notice", text: "The agent requested approval. This version cannot approve actions; the request was declined." }]);
    } else if (event.kind === "unsupported_request") {
      setMessages(previous => [...previous, { role: "notice", text: "The agent requested an action this version cannot handle." }]);
    } else if (event.kind === "failed") {
      setMessages(previous => [...previous, { role: "notice", text: "The turn failed. Check the agent configuration and try again." }]);
      setWorking(false);
      setCancelling(false);
    } else if (event.kind === "interrupted") {
      setMessages(previous => [...previous, { role: "notice", text: "The agent stopped this turn." }]);
      setWorking(false);
      setCancelling(false);
    } else if (event.kind === "completed") { setWorking(false); setCancelling(false); }
  };

  useEffect(() => () => { alive.current = false; socket.current?.close(); socket.current = null; }, []);

  useEffect(() => { if (visible) bottom.current?.scrollIntoView({ block: "end" }); }, [messages, visible]);

  const connect = async () => {
    setConnection("connecting");
    try {
      let transport = socket.current;
      if (!transport) {
        const found = await findConnection();
        if (!found.token) throw new Error("No local connection");
        transport = await RigClient.connect(found.url, found.token);
        if (!alive.current) { transport.close(); return; }
        socket.current = transport;
        transport.on("codex.event", event => onEvent.current(event));
        transport.onClose(() => {
          if (!alive.current) return;
          socket.current = null;
          thread.current = null;
          worktree.current = null;
          onEvent.current({ kind: "disconnected", thread_id: null, turn_id: null, text: null });
        });
      }
      await transport.call("codex.start", null);
      const account = await transport.call("codex.account", null);
      if (!account.authenticated) { setConnection("login"); return; }
      const mode = account.auth_mode?.toLowerCase() ?? "";
      setAuthMode(mode.includes("key") ? "API key" : mode.includes("chatgpt") ? "ChatGPT" : "Unknown");
      const available = await transport.call("codex.models", null);
      setModels(available.models);
      if (initialModel && !available.models.some(item => item.id === initialModel)) setMessages(previous => [...previous, { role: "notice", text: "The selected model is no longer available. Choose another model." }]);
      setModel(current => {
        if (current && available.models.some(item => item.id === current)) return current;
        if (current) return "";
        return available.models.some(item => item.id === available.default_model) ? available.default_model! : available.models[0]?.id ?? "";
      });
      setConnection("ready");
    } catch { setConnection("unavailable"); }
  };

  const login = async () => {
    const transport = socket.current;
    if (!isTauri() || !transport) return;
    setConnection("connecting");
    try {
      const result = await transport.call("codex.login.start", null);
      await invoke("open_codex_login", { url: result.auth_url });
      setConnection("login");
    } catch { setConnection("login"); }
  };

  const send = async (event: FormEvent) => {
    event.preventDefault();
    const text = draft.trim();
    const originalDraft = draft;
    const transport = socket.current;
    if (!text || !model || working || connection !== "ready" || !transport) return;
    setDraft("");
    const pendingMessage: Message = { role: "user", text };
    setMessages(previous => [...previous, pendingMessage]);
    setWorking(true);
    activeTurn.current = null;
    setTurn(null);
    let stage: "worktree" | "thread" | "turn" = "worktree";
    try {
      if (!thread.current) {
        if (!worktree.current) {
          const created = await transport.call("codex.worktree.create", { repo, checkout });
          worktree.current = created.path;
          setWorktreeInfo(created);
        }
        stage = "thread";
        thread.current = (await transport.call("codex.thread.start", { cwd: worktree.current, model })).thread_id;
      }
      stage = "turn";
      const threadID = thread.current;
      const started = await transport.call("codex.turn.start", { thread_id: threadID, text });
      if (thread.current === threadID && !endedTurns.current.has(started.turn_id)) { activeTurn.current = started.turn_id; setTurn(started.turn_id); }
    } catch {
      // Only fixed, stage-specific text is shown: provider and transport errors
      // can contain credentials, paths or user content. A failed turn RPC may
      // have reached Codex before its response was lost, so avoid claiming it
      // was not sent and warn before a possible duplicate retry.
      const notice = stage === "worktree"
        ? "Could not prepare the worktree. Your message was not sent. Check access to the selected project and try again."
        : stage === "thread"
          ? "Could not start the Codex conversation. Your message was not sent. Check the connection and try again."
          : "Could not confirm whether Codex received the message. Your draft was restored; check the conversation before retrying.";
      setDraft(current => current || originalDraft);
      setMessages(previous => [
        ...(stage === "turn" ? previous : previous.filter(message => message !== pendingMessage)),
        { role: "notice", text: notice },
      ]);
      setWorking(false);
    }
  };

  const cancel = async () => {
    const transport = socket.current;
    if (!thread.current || !turn || cancelling || !transport) return;
    setCancelling(true);
    try { await transport.call("codex.turn.cancel", { thread_id: thread.current, turn_id: turn }); }
    catch {
      setCancelling(false);
      setMessages(previous => [...previous, { role: "notice", text: "Could not stop the turn. It may still be running." }]);
    }
  };

  return (
    <section className="agent-chat" aria-label="Agent chat" style={{ display: visible ? "flex" : "none" }}>
      <div className="chat-history" aria-live="polite" aria-label="Conversation">
        {messages.length === 0 && <div className="chat-empty"><MessageSquare size={22} aria-hidden="true" /><h2>Start a conversation</h2><p>Describe what you would like to build or change in this project.</p></div>}
        {messages.map((message, index) => message.role === "notice" ? (
          <article className="chat-message chat-notice" key={index}><span>Notice</span><div>{message.text}</div></article>
        ) : (
          <MessageRoot className={`chat-message chat-${message.role}`} align={message.role === "user" ? "end" : "start"} key={index}>
            <MessageContent>
              <MessageHeader>{message.role === "user" ? "You" : "Codex"}</MessageHeader>
              {message.role === "user" ? (
                <Bubble align="end" variant="muted"><BubbleContent>{message.text}</BubbleContent></Bubble>
              ) : (
                <div className="chat-markdown"><Markdown skipHtml disallowedElements={["img"]} components={{ a: ({ href, children }) => {
                  // Model output is untrusted; accept only credential-free HTTP(S) links.
                  try {
                    const url = new URL(href ?? "");
                    if ((url.protocol === "https:" || url.protocol === "http:") && !url.username && !url.password) {
                      return <a href={url.href} target="_blank" rel="noopener noreferrer">{children}</a>;
                    }
                  } catch { /* Show text without making it a link. */ }
                  return <span>{children}</span>;
                } }}>{message.text}</Markdown></div>
              )}
            </MessageContent>
          </MessageRoot>
        ))}
        {working && <div className="chat-working" role="status">Working…</div>}
        <div ref={bottom} />
      </div>
      <div className="chat-controls">
        {!worktreeInfo && <p className="chat-source">This conversation starts from the project's last commit. Uncommitted and new untracked files are not included.</p>}
        <details className="chat-details">
          <summary>Project copy details</summary>
          <p>Source: <span>{worktreeInfo?.source_checkout ?? checkout}</span></p>
          {worktreeInfo && <p>Base commit: <span>{worktreeInfo.base_commit}</span><br />Branch: <strong>{worktreeInfo.branch}</strong><br />Location: <span>{worktreeInfo.path}</span><br />Closing or reloading this tab removes the conversation from view. The project copy and its changes remain at this location.</p>}
        </details>
        {connection !== "ready" && <div className="chat-connection" role="status">
          <div><strong>{connection === "login" ? "Sign in to Codex" : connection === "unavailable" ? "Couldn't connect to Codex" : connection === "connecting" ? "Connecting to Codex…" : "Connect Codex to start"}</strong><p>{connection === "login" ? "Sign in, then retry the connection." : connection === "unavailable" ? "Make sure Codex is installed and try again." : connection === "connecting" ? "Checking your local installation." : "Uses your existing Codex account and its usage settings."}</p></div>
          {connection === "login" && isTauri() && <button type="button" onClick={() => void login()}>Sign in with ChatGPT</button>}
          <button type="button" disabled={connection === "connecting"} onClick={() => void connect()}>{connection === "disconnected" ? "Connect Codex" : "Retry"}</button>
        </div>}
        {connection === "ready" && <p className="chat-account">Codex · {authMode}{authMode === "API key" && " · API usage is billed separately"}</p>}
        <form onSubmit={event => void send(event)}>
          <InputGroup className="chat-compose">
            <label className="sr-only" htmlFor={inputId}>Message</label>
            <PromptInputTextarea id={inputId} placeholder="Describe what you want to build or change…" value={draft} onChange={event => setDraft(event.target.value)} disabled={working} rows={3} />
            <InputGroupAddon align="block-end" className="chat-compose-actions">
              <label className="chat-model"><span className="sr-only">Model</span><select value={model} onChange={event => { const value = event.target.value; if (value.startsWith("claude:")) onClaude?.(value.slice(7), draft); else setModel(value); }} disabled={working || (!onClaude && (connection !== "ready" || models.length === 0 || thread.current !== null))}><optgroup label="Codex">{(!model || models.length === 0) && <option value="">{models.length === 0 ? "Connect Codex to load models" : "Choose a model"}</option>}{models.map(item => <option key={item.id} value={item.id} disabled={thread.current !== null}>{item.display_name}</option>)}</optgroup>{onClaude && <optgroup label="Claude Code · opens terminal"><option value="claude:default">Default</option><option value="claude:sonnet">Sonnet</option><option value="claude:opus">Opus</option><option value="claude:haiku">Haiku</option></optgroup>}</select><ChevronDown size={13} aria-hidden="true" /></label>
              {working ? <InputGroupButton type="button" onClick={() => void cancel()} disabled={cancelling || !turn}>{cancelling ? "Stopping…" : "Stop"}</InputGroupButton> : <IconTooltip label={connection !== "ready" ? "Connect Codex to send" : !model ? "Choose a model to send" : !draft.trim() ? "Write a message to send" : "Send message"} disabled={connection !== "ready" || !model || !draft.trim()}><InputGroupButton variant="default" size="icon-sm" className="chat-send" type="submit" aria-label="Send message" disabled={connection !== "ready" || !model || !draft.trim()}><ArrowUp size={16} /></InputGroupButton></IconTooltip>}
            </InputGroupAddon>
          </InputGroup>
        </form>
        <p className="chat-footnote">{onClaude && <>Claude Code opens in a separate terminal. </>}Codex requests for approval are declined in this version.</p>
      </div>
    </section>
  );
}
