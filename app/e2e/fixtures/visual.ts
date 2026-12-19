const fixtureCalls: { method: string; params?: unknown }[] = [];
const fixtureOs = new URLSearchParams(location.search).get("fixtureOs") ?? "macos";
Object.assign(window, { fixtureCalls });
// Visual-only in-browser RPC fixture. It does not contact rigd or any provider.
class FixtureSocket extends EventTarget {
  binaryType = "arraybuffer";
  constructor(_url: string) { super(); queueMicrotask(() => this.dispatchEvent(new Event("open"))); }
  send(raw: string) {
    const request = JSON.parse(raw);
    fixtureCalls.push(request);
    const results: Record<string, unknown> = {
      auth: { protocol_version: 1 },
      "project.list": [{ name: "OpenBitRig (fixture)", path: "/fixture/open-bitrig", selected_checkout: "/fixture/open-bitrig-feature" }],
      "agent.list": [], "job.list": [],
      "node.info": { name: "fixture", version: "test", protocol_version: 1, os: fixtureOs, arch: "aarch64", uptime_ms: 0, targets: [] },
      "node.list": { paired: [], discovered: [] },
      "codex.start": null, "codex.account": { authenticated: true, auth_mode: "chatgpt" },
      "codex.models": { models: [{ id: "fixture-model", display_name: "Fixture model" }, { id: "fixture-model-b", display_name: "Fixture model B" }], default_model: "fixture-model" },
      "codex.worktree.create": { path: "/fixture/worktree", branch: "fixture", source_checkout: "/fixture/open-bitrig-feature", base_commit: "f01a02b03c" },
      "codex.thread.start": { thread_id: "visual-thread" },
      "codex.turn.start": { turn_id: "visual-turn" }, "codex.turn.cancel": null,
    };
    const respond = (data: unknown) => this.dispatchEvent(new MessageEvent("message", { data: JSON.stringify(data) }));
    queueMicrotask(() => {
      respond({ jsonrpc: "2.0", id: request.id, result: results[request.method] ?? null });
      if (request.method === "codex.turn.start") {
        const params = { thread_id: "visual-thread", turn_id: "visual-turn" };
        setTimeout(() => {
          respond({ jsonrpc: "2.0", method: "codex.event", params: { ...params, kind: "delta", text: "Fixture response: this is a preview of the conversation layout. No agent was started." } });
          respond({ jsonrpc: "2.0", method: "codex.event", params: { ...params, kind: "completed", text: null } });
        }, 200);
      }
    });
  }
  close() { this.dispatchEvent(new CloseEvent("close")); }
}
Object.defineProperty(window, "WebSocket", { value: FixtureSocket });
history.replaceState(null, "", `${location.pathname}#token=fixture-token`);
void import("../../src/main");
