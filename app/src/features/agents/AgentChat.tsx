import { useEffect, useId, useRef, useState } from "react";
import type { FormEvent } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { ArrowUp, MessageSquare, Square } from "lucide-react";
import Markdown from "react-markdown";
import { Message as MessageRoot, MessageContent, MessageHeader } from "../../components/ui/message";
import { Bubble, BubbleContent } from "../../components/ui/bubble";
import { InputGroup, InputGroupAddon, InputGroupButton } from "../../components/ui/input-group";
import { IconTooltip } from "../../components/ui/icon-tooltip";
import { PromptInputTextarea } from "../../components/ai-elements/prompt-input";
import { RigClient } from "../../lib/rpc";
import { findConnection } from "../../lib/connection";
import { playFeedback } from "@/lib/feedback";
import type { CodexEventParams } from "../../proto/CodexEventParams";
import { ModelControls, type AvailableModel } from "./ModelControls";
import { ProviderSetup } from "../providers/ProviderSetup";
import { AgentQuestionnaire, type AgentQuestionRequest } from "./AgentQuestionnaire";
import "./chat.css";

type Message = { role: "user" | "assistant" | "notice"; text: string; itemId?: string };
type Connection = "disconnected" | "connecting" | "login" | "ready" | "unavailable";

/** Structured Codex events only; PTY output belongs in the Terminal view. */
export function AgentChat({ repo, checkout, visible, initialDraft = "", initialModel = "", initialEffort = "", initialPlan = false, onClaude, onWorktree }: { repo: string; checkout: string; visible: boolean; initialDraft?: string; initialModel?: string; initialEffort?: string; initialPlan?: boolean; onClaude?: (model: string, draft: string) => void; onWorktree?: (info: { path: string; base_commit: string } | null) => void }) {
  const socket = useRef<RigClient | null>(null);
  const alive = useRef(true);
  const inputId = useId();
  const [connection, setConnection] = useState<Connection>("disconnected");
  const [authMode, setAuthMode] = useState<"ChatGPT" | "API key" | "Unknown">("Unknown");
  const [models, setModels] = useState<AvailableModel[]>([]);
  const [model, setModel] = useState(initialModel);
  const [effort, setEffort] = useState(initialEffort);
  const [plan, setPlan] = useState(initialPlan);
  const [planAvailable, setPlanAvailable] = useState(false);
  const [messages, setMessages] = useState<Message[]>([]);
  const [questions, setQuestions] = useState<{ request: AgentQuestionRequest; threadId: string; turnId: string }[]>([]);
  const question = questions[0] ?? null;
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
      setQuestions([]);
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
    if (event.kind === "user_input" && event.user_input && event.turn_id) {
      const item = { request: event.user_input, threadId: thread.current, turnId: event.turn_id };
      setQuestions(current => current.some(entry => entry.request.request_id === item.request.request_id) ? current : [...current, item]);
      return;
    }
    if (event.kind === "user_input_closed" && event.user_input) {
      setQuestions(current => current.filter(entry => entry.request.request_id !== event.user_input?.request_id));
      return;
    }
    if (["completed", "failed", "interrupted"].includes(event.kind)) {
      setQuestions([]);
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
      const capabilities = await transport.call("codex.capabilities", null).catch(() => null);
      setPlanAvailable(capabilities?.plan === true);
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
      const selectedModel = models.find(item => item.id === model);
      const supportedEfforts = selectedModel?.supported_reasoning_efforts ?? [];
      const defaultEffort = selectedModel?.default_reasoning_effort;
      const requestedEffort = supportedEfforts.includes(effort) ? effort : defaultEffort && supportedEfforts.includes(defaultEffort) ? defaultEffort : undefined;
      const started = await transport.call("codex.turn.start", { thread_id: threadID, text, ...(requestedEffort ? { effort: requestedEffort } : {}), ...(planAvailable ? { plan } : {}) });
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

  const cancel = async (turnId = turn) => {
    const transport = socket.current;
    if (!thread.current || !turnId || cancelling || !transport) return;
    setCancelling(true);
    try { await transport.call("codex.turn.cancel", { thread_id: thread.current, turn_id: turnId }); }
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
        {question && <div className="chat-question"><AgentQuestionnaire key={question.request.request_id} request={question.request} busy={cancelling} onCancel={() => void cancel(question.turnId)} onAnswer={async answers => {
          const transport = socket.current;
          if (!transport || thread.current !== question.threadId || endedTurns.current.has(question.turnId) || (activeTurn.current && activeTurn.current !== question.turnId)) throw new Error("The request is no longer active");
          await transport.call("codex.user_input.respond", { request_id: question.request.request_id, thread_id: question.threadId, turn_id: question.turnId, answers });
          setQuestions(current => current.filter(entry => entry.request.request_id !== question.request.request_id));
        }} /></div>}
        {connection !== "ready" && <div className="chat-connection" role="status">
          <div><strong>{connection === "login" ? "Sign in to Codex" : connection === "unavailable" ? "Couldn't connect to Codex" : connection === "connecting" ? "Connecting to Codex…" : "Connect Codex to start"}</strong><p>{connection === "login" ? "Sign in, then retry the connection." : connection === "unavailable" ? "Check setup and try again." : connection === "connecting" ? "Checking your local installation." : "Uses your existing Codex account and its usage settings."}</p></div>
          {connection === "login" && isTauri() && <button type="button" onClick={() => void login()}>Sign in with ChatGPT</button>}
          <button type="button" disabled={connection === "connecting"} onClick={() => void connect()}>{connection === "disconnected" ? "Connect Codex" : "Retry"}</button>
        </div>}
        {connection === "ready" && <p className="chat-account">Codex · {authMode}{authMode === "API key" && " · API usage is billed separately"}</p>}
        <form onSubmit={event => void send(event)}>
          <InputGroup className="chat-compose">
            <label className="sr-only" htmlFor={inputId}>Message</label>
            <PromptInputTextarea id={inputId} placeholder="Describe what you want to build or change…" value={draft} onChange={event => setDraft(event.target.value)} disabled={working} rows={1} />
            <InputGroupAddon align="inline-end" className="chat-compose-action">
              {working ? <IconTooltip label={cancelling ? "Stopping…" : "Stop"} disabled={cancelling || !turn}><InputGroupButton variant="default" size="icon-sm" className="chat-send" type="button" aria-label={cancelling ? "Stopping…" : "Stop"} onClick={event => { if (!cancelling && turn) { if (event.isTrusted) playFeedback("confirm"); void cancel(); } }} disabled={cancelling || !turn}><Square aria-hidden="true" /></InputGroupButton></IconTooltip> : <IconTooltip label={connection !== "ready" ? "Connect Codex to send" : !model ? "Choose a model to send" : !draft.trim() ? "Write a message to send" : "Send message"} disabled={connection !== "ready" || !model || !draft.trim()}><InputGroupButton variant="default" size="icon-sm" className="chat-send" type="submit" aria-label="Send message" disabled={connection !== "ready" || !model || !draft.trim()} onClick={event => { if (event.isTrusted && connection === "ready" && model && draft.trim()) playFeedback("confirm"); }}><ArrowUp size={16} /></InputGroupButton></IconTooltip>}
            </InputGroupAddon>
          </InputGroup>
          <div className="chat-compose-actions"><ModelControls models={models} model={model} effort={effort} plan={plan} planAvailable={planAvailable} onPlanChange={setPlan} disabled={working} locked={thread.current !== null} allowClaude={!!onClaude} onEffortChange={setEffort} onModelChange={value => { if (value.startsWith("claude:")) onClaude?.(value.slice(7), draft); else { setModel(value); setEffort(""); } }} /><ProviderSetup onRefresh={socket.current && connection !== "ready" && !working ? () => void connect() : undefined} /></div>
        </form>
        <p className="chat-footnote">{onClaude && <>Claude Code opens in a separate terminal. </>}Codex command and file approval requests are declined in this version.</p>
      </div>
    </section>
  );
}
