import { chooseProject } from "./project-picker";
// The entire RPC peer is in memory: no rigd, agent, account, or network provider.
import { expect, test } from "@playwright/test";
import { chooseModel } from "./model-controls";
import { createServer, type ViteDevServer } from "vite";

if (process.env.RIG_TEST_CHROMIUM) test.use({ launchOptions: { executablePath: process.env.RIG_TEST_CHROMIUM } });

let server: ViteDevServer;
let base: string;
test.beforeAll(async () => {
  server = await createServer({ root: process.cwd(), server: { port: 0, host: "127.0.0.1" } });
  await server.listen();
  const address = server.httpServer!.address();
  if (!address || typeof address === "string") throw new Error("No fixture server");
  base = `http://127.0.0.1:${address.port}`;
});

test("provider failures do not reveal backend errors", async ({ page }) => {
  await page.routeWebSocket("**/rpc", socket => socket.onMessage(raw => {
    const request = JSON.parse(String(raw));
    if (request.method === "codex.start") {
      socket.send(JSON.stringify({ jsonrpc: "2.0", id: request.id, error: { code: -32000, message: "fixture-private-token" } }));
      return;
    }
    const results: Record<string, unknown> = {
      auth: { protocol_version: 1 }, "project.list": [{ name: "demo", path: "/fixture/demo" }],
      "agent.list": [], "job.list": [], "node.info": { name: "fixture", version: "test", protocol_version: 1, os: "macos", arch: "aarch64", uptime_ms: 0, targets: [] },
      "node.list": { paired: [], discovered: [] },
    };
    socket.send(JSON.stringify({ jsonrpc: "2.0", id: request.id, result: results[request.method] ?? null }));
  }));
  await page.goto(`${base}/#token=fixture-token`);
  await page.getByRole("button", { name: "Show sidebar" }).click();
  await page.locator(".sb-row", { has: page.locator(".project-name", { hasText: "demo" }) }).hover();
  await page.getByRole("button", { name: "New chat for demo" }).click();
  await page.getByRole("button", { name: "Continue" }).click();
  await page.getByRole("button", { name: "Connect Codex", exact: true }).click();
  await expect(page.getByText("Couldn't connect to Codex", { exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: "Retry" })).toBeVisible();
  await expect(page.locator("body")).not.toContainText("fixture-private-token");
});

test("selecting Claude Sonnet opens its terminal setup without starting an agent", async ({ page }) => {
  const calls: string[] = [];
  // Exercise the copy action without touching the system clipboard.
  await page.addInitScript(() => {
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: {
      writeText: async (text: string) => { (window as Window & { copiedDraft?: string }).copiedDraft = text; },
    } });
  });
  await page.routeWebSocket("**/rpc", socket => socket.onMessage(raw => {
    const request = JSON.parse(String(raw));
    calls.push(request.method);
    const results: Record<string, unknown> = {
      auth: { protocol_version: 1 },
      "project.list": [{ name: "demo", path: "/fixture/demo", selected_checkout: "/fixture/demo-feature" }],
      "agent.list": [], "job.list": [],
      "node.info": { name: "fixture", version: "test", protocol_version: 1, os: "macos", arch: "aarch64", uptime_ms: 0, targets: [] },
      "node.list": { paired: [], discovered: [] },
    };
    socket.send(JSON.stringify({ jsonrpc: "2.0", id: request.id, result: results[request.method] ?? null }));
  }));
  await page.goto(`${base}/#token=fixture-token`);
  const draft = "Improve the project";
  await page.getByLabel("Describe what you want to build").fill(draft);
  await chooseProject(page, "/fixture/demo");
  await page.getByRole("button", { name: "Continue" }).click();
  const chat = page.locator(".agent-chat:visible");
  await expect(chat.getByLabel("Message", { exact: true })).toHaveValue(draft);
  await chooseModel(page, chat, "Claude Sonnet");
  const dialog = page.getByRole("dialog", { name: "Continue with Claude Code" });
  await expect(dialog).toBeVisible();
  await expect(dialog.getByLabel("Model")).toHaveValue("sonnet");
  await expect(dialog.getByLabel("Your draft")).toHaveValue(draft);
  await expect(dialog.getByText("It will not be sent automatically.", { exact: false })).toBeVisible();
  await expect(dialog.getByRole("button", { name: "Open terminal" })).toBeVisible();
  await dialog.getByRole("button", { name: "Copy draft" }).click();
  await expect(dialog.getByRole("status")).toHaveText("Copied");
  expect(await page.evaluate(() => (window as Window & { copiedDraft?: string }).copiedDraft)).toBe(draft);
  await page.evaluate(() => Object.defineProperty(navigator, "clipboard", { configurable: true, value: undefined }));
  await dialog.getByRole("button", { name: "Copy draft" }).click();
  await expect(dialog.getByRole("status")).toHaveText("Select the draft above and copy it manually.");
  expect(calls).not.toContain("agent.spawn");
  expect(calls).not.toContain("codex.thread.start");
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(chat.getByLabel("Message", { exact: true })).toHaveValue(draft);
  expect(calls).not.toContain("agent.spawn");
  expect(calls).not.toContain("codex.thread.start");
});

test("streamed Markdown renders safely while user text stays literal", async ({ page }) => {
  let finishResponse: (() => void) | undefined;
  await page.routeWebSocket("**/rpc", socket => socket.onMessage(raw => {
    const request = JSON.parse(String(raw));
    const reply = (result: unknown) => socket.send(JSON.stringify({ jsonrpc: "2.0", id: request.id, result }));
    const event = (kind: string, text: string | null = null) => socket.send(JSON.stringify({ jsonrpc: "2.0", method: "codex.event", params: { kind, text, thread_id: "markdown-thread", turn_id: "markdown-turn" } }));
    const results: Record<string, unknown> = {
      auth: { protocol_version: 1 },
      "project.list": [{ name: "demo", path: "/fixture/demo" }],
      "agent.list": [], "job.list": [],
      "node.info": { name: "fixture", version: "test", protocol_version: 1, os: "macos", arch: "aarch64", uptime_ms: 0, targets: [] },
      "node.list": { paired: [], discovered: [] },
      "codex.start": null, "codex.account": { authenticated: true, auth_mode: "chatgpt" },
      "codex.models": { models: [{ id: "fixture", display_name: "Fixture" }], default_model: "fixture" },
      "codex.worktree.create": { path: "/fixture/tree", branch: "rig/fixture", source_checkout: "/fixture/demo", base_commit: "abc" },
      "codex.thread.start": { thread_id: "markdown-thread" },
    };
    if (request.method === "codex.turn.start") {
      event("delta", "Hello **bold");
      finishResponse = () => {
        event("delta", "** and [docs](https://example.org/docs) [unsafe](javascript:alert(1))\n\n- Item\n\n```js\nconst value = 1;\n```\n\n<img src=x onerror=alert(1)>");
        event("completed");
      };
      reply({ turn_id: "markdown-turn" });
    } else reply(results[request.method] ?? null);
  }));
  await page.goto(`${base}/#token=fixture-token`);
  await chooseProject(page, "/fixture/demo");
  await page.getByRole("button", { name: "Continue" }).click();
  await page.getByRole("button", { name: "Connect Codex", exact: true }).click();
  await page.getByLabel("Message", { exact: true }).fill("**literal user text**");
  await page.getByRole("button", { name: "Send message" }).click();
  await expect(page.locator(".chat-assistant")).toContainText("Hello **bold");
  expect(finishResponse).toBeDefined();
  finishResponse!();
  const response = page.locator(".chat-assistant");
  await expect(response.locator("strong")).toHaveText("bold");
  await response.locator("strong").dblclick();
  expect((await page.evaluate(() => getSelection()?.toString()))?.trim()).toBe("bold");
  await expect(response.getByRole("link", { name: "docs" })).toHaveAttribute("href", "https://example.org/docs");
  await expect(response.getByText("unsafe")).toBeVisible();
  await expect(response.getByRole("link", { name: "unsafe" })).toHaveCount(0);
  await expect(response.locator("li")).toHaveText("Item");
  await expect(response.locator("pre code")).toHaveText("const value = 1;\n");
  await expect(response.locator("img, script")).toHaveCount(0);
  await expect(page.locator(".chat-user")).toContainText("**literal user text**");
  await expect(page.locator(".chat-user strong")).toHaveCount(0);
});

test("Codex deltas are grouped by item into separate assistant messages", async ({ page }) => {
  await page.routeWebSocket("**/rpc", socket => socket.onMessage(raw => {
    const request = JSON.parse(String(raw));
    const reply = (result: unknown) => socket.send(JSON.stringify({ jsonrpc: "2.0", id: request.id, result }));
    const delta = (item_id: string, text: string) => socket.send(JSON.stringify({ jsonrpc: "2.0", method: "codex.event", params: { kind: "delta", thread_id: "item-thread", turn_id: "item-turn", item_id, text } }));
    const results: Record<string, unknown> = {
      auth: { protocol_version: 1 },
      "project.list": [{ name: "demo", path: "/fixture/demo" }],
      "agent.list": [], "job.list": [],
      "node.info": { name: "fixture", version: "test", protocol_version: 1, os: "macos", arch: "aarch64", uptime_ms: 0, targets: [] },
      "node.list": { paired: [], discovered: [] },
      "codex.start": null, "codex.account": { authenticated: true, auth_mode: "chatgpt" },
      "codex.models": { models: [{ id: "fixture", display_name: "Fixture" }], default_model: "fixture" },
      "codex.worktree.create": { path: "/fixture/tree", branch: "rig/fixture", source_checkout: "/fixture/demo", base_commit: "abc" },
      "codex.thread.start": { thread_id: "item-thread" },
    };
    if (request.method === "codex.turn.start") {
      delta("item-1", "First ");
      delta("item-1", "message");
      delta("item-2", "Second ");
      delta("item-2", "message");
      socket.send(JSON.stringify({ jsonrpc: "2.0", method: "codex.event", params: { kind: "completed", thread_id: "item-thread", turn_id: "item-turn", text: null } }));
      reply({ turn_id: "item-turn" });
    } else reply(results[request.method] ?? null);
  }));
  await page.goto(`${base}/#token=fixture-token`);
  await chooseProject(page, "/fixture/demo");
  await page.getByRole("button", { name: "Continue" }).click();
  await page.getByRole("button", { name: "Connect Codex", exact: true }).click();
  await page.getByLabel("Message", { exact: true }).fill("Inspect this project");
  await page.getByRole("button", { name: "Send message" }).click();
  const responses = page.locator(".chat-assistant .chat-markdown");
  await expect(responses).toHaveCount(2);
  await expect(responses.nth(0)).toHaveText("First message");
  await expect(responses.nth(1)).toHaveText("Second message");
});
test.afterAll(async () => { await server?.close(); });

test("reopening a project waits for its selected checkout and keeps existing tabs", async ({ page }) => {
  const main = { name: "demo", path: "/fixture/demo", selected_checkout: "/fixture/demo" };
  const linked = { ...main, selected_checkout: "/fixture/linked" };
  let completeOpen: (() => void) | undefined;
  let completeRefresh: (() => void) | undefined;
  await page.routeWebSocket("**/rpc", socket => socket.onMessage(raw => {
    const request = JSON.parse(String(raw));
    const reply = (result: unknown) => socket.send(JSON.stringify({ jsonrpc: "2.0", id: request.id, result }));
    switch (request.method) {
      case "auth": reply({ protocol_version: 1 }); break;
      case "project.list":
        reply([main]);
        socket.send(JSON.stringify({ jsonrpc: "2.0", method: "project.changed", params: { projects: [main] } }));
        break;
      case "agent.list": case "job.list": reply([]); break;
      case "node.info": completeRefresh = () => reply({ name: "fixture", version: "test", protocol_version: 1, os: "macos", arch: "aarch64", uptime_ms: 0, targets: [] }); break;
      case "node.list": reply({ paired: [], discovered: [] }); break;
      case "project.open":
        expect(request.params.path).toBe("/fixture/linked");
        completeOpen = () => {
          socket.send(JSON.stringify({ jsonrpc: "2.0", method: "project.changed", params: { projects: [linked] } }));
          reply(linked);
        };
        break;
      default: reply(null);
    }
  }));
  await page.goto(`${base}/#token=fixture-token`);
  await page.getByRole("button", { name: "Show sidebar" }).click();
  const createChat = page.getByRole("button", { name: "New chat for demo" });
  await page.locator(".sb-row", { has: page.locator(".project-name", { hasText: "demo" }) }).hover();
  await createChat.click();
  await page.getByRole("button", { name: "Continue" }).click();
  await page.locator(".agent-chat:visible summary").click();
  await expect(page.locator(".agent-chat:visible .chat-details")).toContainText("/fixture/demo");
  await page.getByLabel("Add project: path to a git repo").fill("/fixture/linked");
  await page.getByLabel("Add project: path to a git repo").press("Enter");
  await expect(createChat).toBeDisabled();
  await expect(page.getByRole("status", { name: "" }).filter({ hasText: "Opening…" })).toBeVisible();
  expect(completeOpen).toBeDefined();
  completeOpen!();
  await expect(createChat).toBeEnabled();
  expect(completeRefresh).toBeDefined();
  completeRefresh!(); // Completes an older project.list after the new selection.
  await expect(page.getByRole("button", { name: "fixture this machine" })).toBeVisible();
  await page.locator(".sb-row", { has: page.locator(".project-name", { hasText: "demo" }) }).hover();
  await createChat.click();
  await page.getByRole("button", { name: "Continue" }).click();
  const tabs = page.getByRole("button", { name: "Chat · demo" });
  await expect(tabs).toHaveCount(2);
  await page.locator(".agent-chat:visible summary").click();
  await expect(page.locator(".agent-chat:visible .chat-details")).toContainText("/fixture/linked");
  await tabs.first().click();
  await expect(page.locator(".agent-chat:visible .chat-details")).toContainText("/fixture/demo");
});

test("project chat uses explicit connection and structured fixture events", async ({ page }) => {
  const calls: { method: string; params: any }[] = [];
  let first = true;
  await page.routeWebSocket("**/rpc", socket => {
    socket.onMessage(raw => {
      const request = JSON.parse(String(raw));
      calls.push(request);
      const reply = (result: unknown) => socket.send(JSON.stringify({ jsonrpc: "2.0", id: request.id, result }));
      const event = (kind: string, text: string | null = null) => socket.send(JSON.stringify({ jsonrpc: "2.0", method: "codex.event", params: { kind, thread_id: "fixture-thread", turn_id: "fixture-turn", text } }));
      switch (request.method) {
        case "auth": reply({ protocol_version: 1 }); break;
        case "project.list": reply([{ name: "demo", path: "/fixture/demo", selected_checkout: "/fixture/demo-feature" }]); break;
        case "agent.list": case "job.list": reply([]); break;
        case "node.info": reply({ name: "fixture", version: "test", protocol_version: 1, os: "macos", arch: "aarch64", uptime_ms: 0, targets: [] }); break;
        case "node.list": reply({ paired: [], discovered: [] }); break;
        case "codex.start": reply(null); break;
        case "codex.account": reply({ authenticated: true, auth_mode: "test-secret-should-not-appear" }); break;
        case "codex.models": reply({ models: [{ id: "fixture-a", display_name: "Fixture A" }, { id: "fixture-b", display_name: "Fixture B" }], default_model: "fixture-a" }); break;
        case "codex.worktree.create": reply({ path: "/fixture/worktree", branch: "rig/fixture", source_checkout: "/fixture/demo-feature", base_commit: "abc123fixture" }); break;
        case "codex.thread.start": reply({ thread_id: "fixture-thread" }); break;
        case "codex.turn.start":
          if (first) { first = false; event("delta", "Fixture response"); event("completed"); reply({ turn_id: "fixture-turn" }); }
          else reply({ turn_id: "fixture-turn-2" });
          break;
        case "codex.turn.cancel": reply(null); socket.send(JSON.stringify({ jsonrpc: "2.0", method: "codex.event", params: { kind: "interrupted", thread_id: "fixture-thread", turn_id: "fixture-turn-2", text: null } })); break;
        default: reply(null);
      }
    });
  });
  await page.goto(`${base}/#token=fixture-token`);
  await page.getByRole("button", { name: "Show sidebar" }).click();
  await page.locator(".sb-row", { has: page.locator(".project-name", { hasText: "demo" }) }).hover();
  await page.getByRole("button", { name: "New chat for demo" }).click();
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.getByRole("heading", { name: "Start a conversation" })).toBeVisible();
  await page.locator(".agent-chat:visible summary").click();
  await expect(page.locator(".agent-chat:visible .chat-details")).toContainText("/fixture/demo-feature");
  await expect(page.getByText("Uncommitted and new untracked files are not included.", { exact: false })).toBeVisible();
  expect(calls.some(call => call.method === "codex.thread.start" || call.method === "codex.worktree.create")).toBe(false);
  expect(calls.some(call => call.method === "agent.spawn")).toBe(false);
  const input = page.getByLabel("Message", { exact: true });
  await input.fill("Hello");
  await expect(page.getByRole("button", { name: "Send message" })).toBeDisabled();
  await page.getByRole("button", { name: "Connect Codex", exact: true }).click();
  await expect(input).toHaveValue("Hello");
  await chooseModel(page, page.locator(".agent-chat:visible"), "Fixture B");
  await page.getByRole("button", { name: "Send message" }).click();
  await expect(page.getByText("Fixture response")).toBeVisible();
  expect(calls.find(call => call.method === "codex.worktree.create")?.params).toEqual({ repo: "/fixture/demo", checkout: "/fixture/demo-feature" });
  await expect(page.getByText("Base commit:", { exact: false })).toContainText("abc123fixture");
  expect(calls.find(call => call.method === "codex.thread.start")?.params).toEqual({ cwd: "/fixture/worktree", model: "fixture-b" });
  await page.getByLabel("Message", { exact: true }).fill("Stop this turn");
  await page.getByRole("button", { name: "Send message" }).click();
  await page.locator(".agent-chat").getByRole("button", { name: "Stop", exact: true }).click();
  await expect(page.getByText("The agent stopped this turn.")).toBeVisible();
  await page.locator(".sb-row", { has: page.locator(".project-name", { hasText: "demo" }) }).hover();
  await page.getByRole("button", { name: "New chat for demo" }).click();
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.getByRole("button", { name: "Chat · demo" })).toHaveCount(2);
  expect(calls.filter(call => call.method === "codex.worktree.create")).toHaveLength(1);
  await expect(page.locator("body")).not.toContainText("test-secret-should-not-appear");
});
