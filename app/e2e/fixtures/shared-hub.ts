// A hub with one shared thread, in memory: what crates/rig-chat does, as far
// as the UI can tell. Several pages can connect to the same one, each as its
// own member.
import type { Page, WebSocketRoute } from "@playwright/test";
import type { ChatApproval } from "../../src/proto/ChatApproval";
import type { ChatEvent } from "../../src/proto/ChatEvent";
import type { ChatEventBody } from "../../src/proto/ChatEventBody";
import type { ChatLogin } from "../../src/proto/ChatLogin";
import type { ChatLoginState } from "../../src/proto/ChatLoginState";
import type { ChatMember } from "../../src/proto/ChatMember";
import type { ChatPresence } from "../../src/proto/ChatPresence";
import type { ChatQueueItem } from "../../src/proto/ChatQueueItem";
import type { ChatThread } from "../../src/proto/ChatThread";

type Line = { socket: WebSocketRoute; member: ChatMember; open: boolean; typing: boolean; signingIn?: string; typed?: string };
class Refusal extends Error { constructor(message: string, readonly code = -32003) { super(message); } }

export const ann: ChatMember = { id: "ann", name: "Ann Lee" };
export const bea: ChatMember = { id: "bea", name: "Bea Cruz" };

export class SharedHub {
  readonly calls: { member: string; method: string; params: any }[] = [];
  readonly events: ChatEvent[] = [];
  /** Whether new connections are taken. */
  up = true;
  login: ChatLogin = "api_key";
  /** Drop the connection instead of answering the next `chat.send`. */
  loseNextReply = false;
  gone = false;
  /** Each member's own sign-ins. */
  readonly logins = new Map<string, ChatLoginState[]>();
  private threads: ChatThread[] = [];
  private lines: Line[] = [];
  private queue: ChatQueueItem[] = [];
  private paused = false;
  private turn: string | null = null;
  private sent = new Map<string, string>();
  private approvals = new Map<string, ChatApproval>();
  private ids = 0;

  constructor(owner: ChatMember | null = ann) {
    if (owner) this.create(owner, { project: "/fixture/demo", provider: "codex", title: "Fix the login screen" });
  }

  async connect(page: Page, member: ChatMember) {
    await page.routeWebSocket("**/rpc", (socket) => {
      if (!this.up) { void socket.close(); return; }
      const line: Line = { socket, member, open: false, typing: false };
      this.lines.push(line);
      socket.onClose(() => this.leave(line));
      socket.onMessage((raw) => {
        const { id, method, params } = JSON.parse(String(raw));
        this.calls.push({ member: member.id, method, params });
        if (method === "chat.send" && this.loseNextReply) {
          this.loseNextReply = false;
          this.call(line, method, params);
          this.drop(line);
          return;
        }
        let reply: object;
        try {
          reply = { result: this.call(line, method, params) ?? null };
        } catch (e) {
          if (!(e instanceof Refusal)) throw e;
          reply = { error: { code: e.code, message: e.message } };
        }
        socket.send(JSON.stringify({ jsonrpc: "2.0", id, ...reply }));
      });
    });
  }

  /** Cuts the thread's own connections, as a network change does; the workspace's stay. */
  cut(member: ChatMember) {
    for (const line of this.lines.filter((one) => one.open && one.member.id === member.id)) this.drop(line);
  }

  /** Cuts every connection of `member`, or only the workspace's own. */
  cutMain(member: ChatMember) {
    for (const line of this.lines.filter((one) => !one.open && one.member.id === member.id)) this.drop(line);
  }

  append(...bodies: ChatEventBody[]) {
    const events = bodies.map((body) => ({ seq: this.events.push({ seq: this.events.length + 1, at_ms: 0, body }), at_ms: 0, body }));
    for (const line of this.lines) if (line.open) this.push(line, { events });
  }

  say(text: string) {
    this.append({ kind: "message", message: { id: `a${++this.ids}`, turn: this.turn!, text } });
  }

  stream(message: string, text: string) {
    this.append({ kind: "delta", turn: this.turn!, message, text });
  }

  tool(id: string, title: string, status: "running" | "done" | "failed", output?: string) {
    this.append({ kind: "tool", tool: { id, turn: this.turn!, name: "Shell", title, status, output } });
  }

  /** `only` is the one member who may allow it. */
  ask(detail: string, only?: ChatMember) {
    const approval: ChatApproval = { id: `q${++this.ids}`, turn: this.turn!, title: "Run a command", detail, state: "pending", only };
    this.approvals.set(approval.id, approval);
    this.append({ kind: "approval", approval });
  }

  /** Ends the turn; the next message starts only after a completed one. */
  end(state: "completed" | "stopped" | "failed" | "interrupted" = "completed", by?: ChatMember) {
    this.append({ kind: "turn", turn: { id: this.turn!, state, stopped_by: by, error: state === "failed" ? "usage_limit" : undefined } });
    this.turn = null;
    this.paused = state !== "completed" && this.queue.length > 0;
    if (this.paused) this.tellQueue();
    this.next();
  }

  private next() {
    if (this.turn || this.paused || this.queue.length === 0) return;
    const item = this.queue.shift()!;
    this.tellQueue();
    this.start(item);
  }

  private start(item: ChatQueueItem) {
    this.turn = item.id;
    this.append(
      { kind: "message", message: { id: item.id, turn: item.id, author: item.author, text: item.text } },
      { kind: "turn", turn: { id: item.id, state: "running" } },
    );
  }

  private tellQueue() { this.append({ kind: "queue", items: structuredClone(this.queue), paused: this.paused }); }

  private create(owner: ChatMember, params: any): ChatThread {
    const id = `t${this.threads.length + 1}`;
    const thread: ChatThread = {
      id, project: params.project, title: params.title ?? "", owner, provider: params.provider, model: params.model,
      worktree: `/fixture/trees/${id}`, branch: `rig/chat-${id}`, created_ms: 0, updated_ms: 0, last_seq: 0, running: false, waiting_approvals: 0,
    };
    this.threads.push(thread);
    return thread;
  }

  private info(thread: ChatThread): ChatThread {
    const waiting = [...this.approvals.values()].filter((one) => one.state === "pending").length;
    return { ...thread, last_seq: this.events.length, running: this.turn !== null, waiting_approvals: waiting };
  }

  private loginsOf(member: ChatMember): ChatLoginState[] {
    if (!this.logins.has(member.id)) this.logins.set(member.id, [{ provider: "codex", installed: true, login: "none" }, { provider: "claude", installed: true, login: "none" }]);
    return this.logins.get(member.id)!;
  }

  private setLogin(line: Line, provider: string, login: ChatLogin) {
    this.loginsOf(line.member).find((one) => one.provider === provider)!.login = login;
  }

  private tell(line: Line, method: string, params: object) {
    setTimeout(() => line.socket.send(JSON.stringify({ jsonrpc: "2.0", method, params })));
  }

  private call(line: Line, method: string, params: any): unknown {
    const { member } = line;
    switch (method) {
      case "auth": return { protocol_version: 1 };
      case "project.list": return [{ name: "demo", path: "/fixture/demo", selected_checkout: "/fixture/demo" }];
      case "agent.list": case "job.list": return [];
      case "node.list": return { paired: [], discovered: [] };
      case "node.info": return { name: "hub", version: "test", protocol_version: 1, os: "linux", arch: "x86_64", uptime_ms: 0, targets: [] };
      case "chat.list": return this.threads.map((thread) => this.info(thread));
      case "chat.projects": return [{ name: "demo", path: "/fixture/demo" }];
      case "chat.login.list": return this.loginsOf(member);
      case "chat.login.key": this.setLogin(line, params.provider, "api_key"); return null;
      case "chat.login.clear": this.setLogin(line, params.provider, "none"); return null;
      case "chat.login.start":
        line.signingIn = params.provider;
        this.tell(line, "chat.login.output", { provider: params.provider, data: Buffer.from("Open https://login.example/device?user=1 and paste the code: ").toString("base64") });
        return null;
      case "chat.login.input": {
        line.typed = (line.typed ?? "") + Buffer.from(params.data, "base64").toString();
        if (!line.typed.endsWith("\r")) return null;
        this.setLogin(line, line.signingIn!, "subscription");
        this.tell(line, "chat.login.done", { provider: line.signingIn, login: "subscription" });
        return null;
      }
      case "chat.login.cancel": this.tell(line, "chat.login.done", { provider: line.signingIn, login: "none" }); return null;
      case "chat.create": return this.create(member, params);
    }
    if (!method.startsWith("chat.")) return null;
    const thread = this.threads.find((one) => one.id === params.thread);
    if (!thread || this.gone) throw new Refusal("no such thread", -32002);
    switch (method) {
      case "chat.open": {
        const after = params.after_seq > this.events.length ? 0 : params.after_seq;
        line.open = true;
        // After the answer, as over the wire.
        setTimeout(() => {
          this.push(line, { events: this.events.slice(after) });
          this.tellPresence();
        });
        return { thread: this.info(thread), you: member, login: this.login, can_send: this.login !== "subscription" || member.id === thread.owner.id, after_seq: after };
      }
      case "chat.send": {
        const known = this.sent.get(params.key);
        if (known) return { id: known, queued: false };
        const item = { id: `m${++this.ids}`, author: member, text: params.text };
        this.sent.set(params.key, item.id);
        const queued = this.turn !== null || this.queue.length > 0;
        if (queued) { this.queue.push(item); this.tellQueue(); } else this.start(item);
        return { id: item.id, queued };
      }
      case "chat.queue.edit": case "chat.queue.cancel": {
        const at = this.queue.findIndex((one) => one.id === params.id);
        if (at < 0) throw new Refusal("that message is no longer waiting");
        if (this.queue[at].author.id !== member.id) throw new Refusal("only its author can change a message");
        if (method === "chat.queue.edit") this.queue[at].text = params.text; else this.queue.splice(at, 1);
        this.tellQueue();
        return null;
      }
      case "chat.queue.resume": this.paused = false; this.tellQueue(); this.next(); return null;
      case "chat.stop": this.end("stopped", member); return null;
      case "chat.approve": {
        const approval = this.approvals.get(params.approval)!;
        const won = approval.state === "pending";
        if (won) {
          Object.assign(approval, { state: params.allow ? "allowed" : "denied", by: member });
          this.append({ kind: "approval", approval: { ...approval } });
        }
        return { approval, won };
      }
      case "chat.presence": line.typing = params.typing; this.tellPresence(); return null;
    }
    return null;
  }

  private push(line: Line, params: { events: ChatEvent[]; presence?: ChatPresence[] }) {
    line.socket.send(JSON.stringify({ jsonrpc: "2.0", method: "chat.event", params: { thread: this.threads[0].id, ...params } }));
  }

  private tellPresence() {
    const people = new Map<string, ChatPresence>();
    for (const { member, open, typing } of this.lines) {
      if (open) people.set(member.id, { member, typing: typing || (people.get(member.id)?.typing ?? false) });
    }
    for (const line of this.lines) if (line.open) this.push(line, { events: [], presence: [...people.values()] });
  }

  private drop(line: Line) {
    this.leave(line);
    void line.socket.close();
  }

  private leave(line: Line) {
    this.lines = this.lines.filter((one) => one !== line);
    if (line.open) this.tellPresence();
  }
}
