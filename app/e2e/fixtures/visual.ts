const fixtureCalls: { method: string; params?: unknown }[] = [];
const fixtureExtraModels = Math.min(40, Math.max(0, Number(new URLSearchParams(location.search).get("fixtureExtraModels")) || 0));
const fixtureOs = new URLSearchParams(location.search).get("fixtureOs") ?? "macos";
const fixtureNoDefault = new URLSearchParams(location.search).has("fixtureNoDefault");
const fixtureResponsive = new URLSearchParams(location.search).has("fixtureResponsive");
let fixtureTurn = 0;
Object.assign(window, { fixtureCalls });
// Visual-only in-browser RPC fixture. It does not contact rigd or any provider.
class FixtureSocket extends EventTarget {
  binaryType = "arraybuffer";
  constructor(_url: string) { super(); queueMicrotask(() => this.dispatchEvent(new Event("open"))); }
  send(raw: string) {
    const request = JSON.parse(raw);
    const turnId = request.method === "codex.turn.start" && fixtureResponsive ? `visual-turn-${++fixtureTurn}` : "visual-turn";
    fixtureCalls.push(request);
    const results: Record<string, unknown> = {
      auth: { protocol_version: 1 },
      "project.list": [{ name: "OpenBitRig (fixture)", path: "/fixture/open-bitrig", selected_checkout: "/fixture/open-bitrig-feature" }],
      "agent.list": [], "job.list": [],
      "node.info": { name: "fixture", version: "test", protocol_version: 1, os: fixtureOs, arch: "aarch64", uptime_ms: 0, targets: [] },
      "node.list": { paired: [], discovered: [] },
      "provider.detect": { codex: true, claude: false },
      "codex.capabilities": { plan: true },
      "codex.start": null, "codex.account": { authenticated: true, auth_mode: "chatgpt" },
      "codex.models": { models: [{ id: "fixture-model", display_name: "Fixture model" }, { id: "fixture-model-b", display_name: "Fixture model B", supported_reasoning_efforts: ["low", "high"], default_reasoning_effort: "low" }, ...Array.from({ length: fixtureExtraModels }, (_, index) => ({ id: `extra-model-${index + 1}`, display_name: `Extra model ${String(index + 1).padStart(2, "0")}` }))], default_model: fixtureNoDefault ? null : "fixture-model" },
      "codex.worktree.create": { path: "/fixture/worktree", branch: "fixture", source_checkout: "/fixture/open-bitrig-feature", base_commit: "f01a02b03c" },
      "codex.thread.start": { thread_id: "visual-thread" },
      "codex.turn.start": { turn_id: turnId }, "codex.turn.cancel": null,
      ...(fixtureResponsive ? {
        "worktree.diff": { base: "fixture-base", truncated: false, files: [{ path: "README.md", status: "modified", additions: 1, deletions: 1, binary: false }], patch: "diff --git a/README.md b/README.md\n--- a/README.md\n+++ b/README.md\n@@ -1,2 +1,2 @@\n # Example app\n-Previous version\n+Responsive workspace fixture\n" },
        "worktree.list": { entries: [{ name: "README.md", path: "README.md", is_dir: false }] },
        "worktree.read": { path: "README.md", content: "# Example app\nResponsive workspace fixture\n" },
      } : {}),
    };
    const respond = (data: unknown) => this.dispatchEvent(new MessageEvent("message", { data: JSON.stringify(data) }));
    queueMicrotask(() => {
      respond({ jsonrpc: "2.0", id: request.id, result: results[request.method] ?? null });
      if (request.method === "codex.turn.start") {
        const params = { thread_id: "visual-thread", turn_id: turnId };
        setTimeout(() => {
          if (request.params?.text === "Ask fixture") {
            for (const [request_id, header, is_secret] of [["q1", "First answer", false], ["q2", "Private answer", true]] as const) {
              respond({ jsonrpc: "2.0", method: "codex.event", params: { ...params, kind: "user_input", text: null, user_input: { request_id, questions: [{ id: request_id, header, question: `Please provide ${header}`, options: [], is_other: true, is_secret }] } } });
            }
            return;
          }
          respond({ jsonrpc: "2.0", method: "codex.event", params: { ...params, kind: "delta", text: "Fixture response: this is a preview of the conversation layout. No agent was started." } });
          respond({ jsonrpc: "2.0", method: "codex.event", params: { ...params, kind: "completed", text: null } });
        }, 200);
      }
      if (request.method === "codex.user_input.respond") {
        const params = { thread_id: "visual-thread", turn_id: "visual-turn" };
        respond({ jsonrpc: "2.0", method: "codex.event", params: { ...params, kind: "user_input_closed", text: null, user_input: { request_id: request.params.request_id, questions: [] } } });
        if (request.params.request_id === "q2") respond({ jsonrpc: "2.0", method: "codex.event", params: { ...params, kind: "completed", text: null } });
      }
    });
  }
  close() { this.dispatchEvent(new CloseEvent("close")); }
}
Object.defineProperty(window, "WebSocket", { value: FixtureSocket });
history.replaceState(null, "", `${location.pathname}#token=fixture-token`);
void import("../../src/main");
