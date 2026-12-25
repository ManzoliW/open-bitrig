import { chooseProject } from "./project-picker";
// Tests use an in-memory RPC peer. No daemon, provider, or account is used.
import { expect, test } from "@playwright/test";
import { chooseEffort, chooseMode, chooseModel } from "./model-controls";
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
test.afterAll(async () => { await server?.close(); });

test("panels start closed and remember the user's choices", async ({ page }) => {
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  // The first page from a fresh Vite server compiles on request: slow on a
  // busy machine.
  await expect(page.getByRole("heading", { name: "What app do you want to build?" })).toBeVisible({ timeout: 30_000 });
  await expect(page.getByRole("button", { name: "Show sidebar" })).toHaveAttribute("aria-pressed", "false");
  await expect(page.getByRole("button", { name: "Show preview" })).toBeVisible();
  await page.getByRole("button", { name: "Show preview" }).click();
  await expect(page.getByText("No app running")).toBeVisible();
  await page.reload();
  await expect(page.getByRole("button", { name: "Hide preview" })).toHaveAttribute("aria-pressed", "true");
  await chooseProject(page, "/fixture/open-bitrig");
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.getByRole("button", { name: "Hide preview" })).toHaveAttribute("aria-pressed", "true");
  await page.getByRole("button", { name: "Hide preview" }).click();
  await expect(page.locator(".sidebar")).toBeHidden();
  await expect(page.getByText("No app running")).toBeHidden();

  await page.getByRole("button", { name: "Show sidebar" }).click();
  await page.getByRole("button", { name: "Show preview" }).click();
  await expect(page.getByRole("button", { name: "New chat for OpenBitRig (fixture)" })).toBeAttached();
  await expect(page.getByText("No app running")).toBeVisible();
  await page.reload();
  await chooseProject(page, "/fixture/open-bitrig");
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.getByRole("button", { name: "Hide sidebar" })).toHaveAttribute("aria-pressed", "true");
  await expect(page.getByRole("button", { name: "Hide preview" })).toHaveAttribute("aria-pressed", "true");
  await page.getByRole("button", { name: "Hide sidebar" }).click();
  await page.getByRole("button", { name: "Hide preview" }).click();
  await page.reload();
  await expect(page.getByRole("button", { name: "Show sidebar" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Show preview" })).toBeVisible();
});

test("the home draft survives switching between home and an open chat", async ({ page }) => {
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  const input = page.getByLabel("Describe what you want to build");
  const draft = "Explore a mobile app idea";
  await input.fill(draft);
  await chooseProject(page, "/fixture/open-bitrig");
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.locator(".agent-chat:visible").getByLabel("Message", { exact: true })).toHaveValue(draft);
  await page.getByRole("button", { name: "New chat", exact: true }).click();
  await expect(input).toBeVisible();
  await expect(input).toHaveValue(draft);
  await page.getByRole("button", { name: "Chat · OpenBitRig (fixture)" }).click();
  await expect(input).toBeHidden();
  await page.getByRole("button", { name: "New chat", exact: true }).click();
  await expect(input).toHaveValue(draft);
});

test("a project and draft enter a chat without starting a provider", async ({ page }) => {
  await page.setViewportSize({ width: 720, height: 640 });
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await expect(page.getByLabel("Choose a project")).toHaveAttribute("data-project-path", "");
  await chooseProject(page, "/fixture/open-bitrig");
  const draft = "Build a small offline app";
  await page.getByLabel("Describe what you want to build").fill(draft);
  const start = page.getByRole("button", { name: "Continue" });
  await expect(start).toBeVisible();
  await expect(page.getByRole("button", { name: "New project", exact: true })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Show preview" })).toBeVisible();
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth);
  expect(overflow).toBe(false);
  await start.click();
  await expect(page.locator(".agent-chat:visible").getByLabel("Message", { exact: true })).toHaveValue(draft);
  await expect(page.locator(".agent-chat:visible").getByLabel("Message", { exact: true })).toBeEnabled();
  await expect(page.locator(".agent-chat:visible").getByRole("button", { name: "Send message" })).toBeDisabled();
  await page.locator(".agent-chat:visible summary").click();
  await expect(page.locator(".agent-chat:visible").getByText("/fixture/open-bitrig-feature", { exact: false })).toBeVisible();
  await expect(page.locator(".agent-chat:visible").getByRole("button", { name: "Connect Codex", exact: true })).toBeVisible();
  await expect(page.getByText("Fixture response", { exact: false })).toHaveCount(0);
});

test("agent setup reports detected CLI status and can check again", async ({ page }) => {
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await page.getByRole("button", { name: "Set up agents" }).click();
  const dialog = page.getByRole("dialog", { name: "Set up your AI agents" });
  await expect(dialog.getByText("Installed", { exact: true })).toBeVisible();
  await expect(dialog.getByText("Not detected", { exact: true })).toBeVisible();
  await dialog.getByRole("button", { name: "Check again" }).click();
  await expect.poll(async () => page.evaluate(() => (window as unknown as { fixtureCalls: {method: string}[] }).fixtureCalls.filter(call => call.method === "provider.detect").length)).toBe(2);
  await expect(dialog.getByText("Installed", { exact: true })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
});

test("selects a discovered Codex model before opening the conversation", async ({ page }) => {
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await expect(page.getByLabel("Model")).toContainText("Fixture model");
  await chooseModel(page, page, "Fixture model B");
  await expect(page.getByLabel("Reasoning effort")).toBeVisible();
  await chooseEffort(page, page, 1);
  await chooseMode(page, page, "Plan");
  await page.getByLabel("Describe what you want to build").fill("Test selection");
  await chooseProject(page, "/fixture/open-bitrig");
  await page.getByRole("button", { name: "Continue" }).click();
  await page.locator(".agent-chat:visible").getByRole("button", { name: "Connect Codex", exact: true }).click();
  await expect(page.locator(".agent-chat:visible").getByLabel("Model")).toContainText("Fixture model B");
  await expect(page.locator(".agent-chat:visible").getByLabel("Reasoning effort")).toContainText("High");
  await expect(page.locator(".agent-chat:visible").getByLabel("Conversation mode")).toContainText("Plan");
  await expect(page.locator(".agent-chat:visible").getByLabel("Message", { exact: true })).toHaveValue("Test selection");
  await page.locator(".agent-chat:visible").getByRole("button", { name: "Send message" }).click();
  await expect(page.getByText("Fixture response:", { exact: false })).toBeVisible();
  const calls = await page.evaluate(() => (window as unknown as { fixtureCalls: {method: string; params: unknown}[] }).fixtureCalls);
  expect(calls.find(call => call.method === "codex.thread.start")?.params).toEqual({ cwd: "/fixture/worktree", model: "fixture-model-b" });
  expect(calls.find(call => call.method === "codex.turn.start")?.params).toEqual({ thread_id: "visual-thread", text: "Test selection", effort: "high", plan: true });
  const mode = page.locator(".agent-chat:visible").getByLabel("Conversation mode");
  await expect(mode).toBeEnabled();
  await chooseMode(page, page.locator(".agent-chat:visible"), "Build");
  const effort = page.locator(".agent-chat:visible").getByLabel("Reasoning effort");
  await effort.click();
  const effortPicker = page.getByRole("dialog", { name: "Choose reasoning effort" });
  await effortPicker.getByRole("button", { name: "Use default effort (Low)" }).click();
  await page.keyboard.press("Escape");
  await page.locator(".agent-chat:visible").getByLabel("Message", { exact: true }).fill("Then build");
  await page.locator(".agent-chat:visible").getByRole("button", { name: "Send message" }).click();
  await expect.poll(async () => page.evaluate(() => (window as unknown as { fixtureCalls: {method: string}[] }).fixtureCalls.filter(call => call.method === "codex.turn.start").length)).toBe(2);
  const next = await page.evaluate(() => (window as unknown as { fixtureCalls: {method: string; params: unknown}[] }).fixtureCalls.filter(call => call.method === "codex.turn.start")[1]?.params);
  expect(next).toEqual({ thread_id: "visual-thread", text: "Then build", effort: "low", plan: false });
});

test("queued agent questions are answered separately and secret inputs stay masked", async ({ page }) => {
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await chooseProject(page, "/fixture/open-bitrig");
  await page.getByLabel("Describe what you want to build").fill("Ask fixture");
  await page.getByRole("button", { name: "Continue" }).click();
  const chat = page.locator(".agent-chat:visible");
  await chat.getByRole("button", { name: "Connect Codex", exact: true }).click();
  await chat.getByRole("button", { name: "Send message" }).click();
  const form = chat.getByRole("form", { name: "Agent questions" });
  await expect(form.getByText("Please provide First answer")).toBeVisible();
  await expect(form.getByText("Review each question:", { exact: false })).toBeVisible();
  await form.getByLabel("Answer: First answer").fill("first response");
  await form.getByRole("button", { name: "Continue" }).click();
  await expect(form.getByText("Please provide Private answer")).toBeVisible();
  const secret = form.getByLabel("Answer: Private answer");
  await expect(secret).toHaveAttribute("type", "password");
  await secret.fill("  fixture-secret  ");
  await form.getByRole("button", { name: "Continue" }).click();
  await expect(form).toHaveCount(0);
  const calls = await page.evaluate(() => (window as unknown as { fixtureCalls: {method: string; params: unknown}[] }).fixtureCalls.filter(call => call.method === "codex.user_input.respond"));
  expect(calls.map(call => call.params)).toEqual([
    { request_id: "q1", thread_id: "visual-thread", turn_id: "visual-turn", answers: { q1: ["first response"] } },
    { request_id: "q2", thread_id: "visual-thread", turn_id: "visual-turn", answers: { q2: ["  fixture-secret  "] } },
  ]);
  await expect(chat.getByText("fixture-secret", { exact: false })).toHaveCount(0);
});

test("new project uses the primary action and cancel preserves draft and model", async ({ page }) => {
  // Mimic only the desktop IPC boundary; the RPC fixture stays entirely local.
  await page.addInitScript(() => {
    const calls: string[] = [];
    Object.assign(window, {
      isTauri: true,
      __testInvocations: calls,
      __TAURI_INTERNALS__: {
        invoke: async (command: string) => {
          calls.push(command);
          if (command === "connection") return { running: true, url: `ws://${location.host}/rpc`, token: "fixture-token", log: "" };
          if (command === "plugin:event|listen") return 1;
          if (command === "plugin:event|unlisten") return null;
          throw new Error(`Unexpected fixture command: ${command}`);
        },
        transformCallback: () => 1,
        unregisterCallback: () => {},
      },
    });
  });
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  const project = page.getByLabel("Choose a project");
  const draft = page.getByLabel("Describe what you want to build");
  await expect(project).toHaveAttribute("data-project-path", "");
  await expect(project).toContainText("New project");
  await expect(page.getByRole("button", { name: "New project", exact: true })).toHaveCount(0);
  await draft.fill("Build a small idea");
  await chooseModel(page, page, "Fixture model B");
  const invocations = () => page.evaluate(() => (window as unknown as { __testInvocations: string[] }).__testInvocations);
  expect(await invocations()).not.toContain("create_project");
  await page.getByRole("button", { name: "Continue" }).click();
  const dialog = page.getByRole("dialog", { name: "New project" });
  await expect(dialog).toBeVisible();
  expect(await invocations()).not.toContain("create_project");
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await expect(dialog).toBeHidden();
  await expect(draft).toHaveValue("Build a small idea");
  await expect(page.getByLabel("Model")).toContainText("Fixture model B");
  await chooseProject(page, "/fixture/open-bitrig");
  await page.getByRole("button", { name: "Continue" }).click();
  const chat = page.locator(".agent-chat:visible");
  await expect(chat.getByLabel("Message", { exact: true })).toHaveValue("Build a small idea");
  await chat.getByRole("button", { name: "Connect Codex", exact: true }).click();
  await expect(chat.getByLabel("Model")).toContainText("Fixture model B");
  expect(await invocations()).not.toContain("create_project");
});

test("new project in a browser reports desktop-only support without discarding the draft", async ({ page }) => {
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  const draft = page.getByLabel("Describe what you want to build");
  await expect(page.getByLabel("Choose a project")).toHaveAttribute("data-project-path", "");
  await draft.fill("Keep this idea");
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.getByRole("alert")).toContainText("Creating a project is available in the desktop app.");
  await expect(draft).toHaveValue("Keep this idea");
  const calls = await page.evaluate(() => (window as unknown as { fixtureCalls: {method: string}[] }).fixtureCalls);
  expect(calls.some(call => call.method === "codex.worktree.create" || call.method === "codex.thread.start")).toBe(false);
});

test("creating a project carries the draft and model into its new chat", async ({ page }) => {
  const rpcCalls: { method: string; params?: unknown }[] = [];
  const created = { name: "NewIdea", path: "/fixture/projects/NewIdea", selected_checkout: "/fixture/projects/NewIdea" };
  await page.addInitScript(() => {
    // Exercise an upgrade with no saved projects and an earlier dismissal.
    localStorage.setItem("rig.welcome.dismissed", "1");
    const calls: { command: string; args: unknown }[] = [];
    Object.assign(window, {
      isTauri: true,
      __testInvocations: calls,
      __TAURI_INTERNALS__: {
        invoke: async (command: string, args: unknown) => {
          calls.push({ command, args });
          if (command === "connection") return { running: true, url: `ws://${location.host}/rpc`, token: "fixture-token", log: "" };
          if (command === "plugin:event|listen") return 1;
          if (command === "plugin:event|unlisten") return null;
          if (command === "plugin:dialog|open") return "/fixture/projects";
          if (command === "create_project") return "/fixture/projects/NewIdea";
          throw new Error(`Unexpected fixture command: ${command}`);
        },
        transformCallback: () => 1,
        unregisterCallback: () => {},
      },
    });
  });
  await page.routeWebSocket("**/rpc", socket => socket.onMessage(raw => {
    const request = JSON.parse(String(raw));
    rpcCalls.push({ method: request.method, params: request.params });
    const results: Record<string, unknown> = {
      auth: { protocol_version: 1 }, "project.list": [], "project.open": created,
      "agent.list": [], "job.list": [], "node.list": { paired: [], discovered: [] },
      "node.info": { name: "fixture", version: "test", protocol_version: 1, os: "macos", arch: "aarch64", uptime_ms: 0, targets: [] },
      "codex.start": null, "codex.account": { authenticated: true, auth_mode: "chatgpt" },
      "codex.models": { models: [{ id: "fixture-model", display_name: "Fixture model" }, { id: "fixture-model-b", display_name: "Fixture model B" }], default_model: "fixture-model" },
    };
    socket.send(JSON.stringify({ jsonrpc: "2.0", id: request.id, result: results[request.method] ?? null }));
  }));
  await page.goto(`${base}/#token=fixture-token`);
  await expect(page.getByLabel("Choose a project")).toHaveAttribute("data-project-path", "");
  await page.getByLabel("Describe what you want to build").fill("An offline journal");
  await chooseModel(page, page, "Fixture model B");
  await page.getByRole("button", { name: "Continue" }).click();
  const dialog = page.getByRole("dialog", { name: "New project" });
  await expect(dialog).toBeVisible();
  await dialog.getByLabel("Project name").fill("NewIdea");
  await dialog.getByRole("button", { name: "Choose destination folder" }).click();
  await expect(dialog.getByText("/fixture/projects", { exact: true })).toBeVisible();
  await dialog.getByRole("button", { name: "Create project" }).click();
  const chat = page.locator(".agent-chat:visible");
  await expect(chat.getByLabel("Message", { exact: true })).toHaveValue("An offline journal");
  await chat.locator("summary").click();
  await expect(chat.getByText("/fixture/projects/NewIdea", { exact: false })).toBeVisible();
  await chat.getByRole("button", { name: "Connect Codex", exact: true }).click();
  await expect(chat.getByLabel("Model")).toContainText("Fixture model B");
  const calls = await page.evaluate(() => (window as unknown as { __testInvocations: {command: string; args: unknown}[] }).__testInvocations);
  expect(calls.filter(call => call.command === "create_project")).toEqual([{ command: "create_project", args: { name: "NewIdea", parent: "/fixture/projects" } }]);
  expect(rpcCalls.filter(call => call.method === "project.open")).toEqual([{ method: "project.open", params: { path: "/fixture/projects/NewIdea" } }]);
  expect(rpcCalls.some(call => call.method === "codex.worktree.create" || call.method === "codex.thread.start" || call.method === "agent.spawn")).toBe(false);
});

test("sidebar search opens the shared command bar and finds projects", async ({ page }) => {
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await expect(page.getByRole("heading", { name: "What app do you want to build?" })).toBeVisible({ timeout: 30_000 });
  await page.getByRole("button", { name: "Show sidebar" }).click();
  await page.getByRole("button", { name: "Search", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Command palette" });
  const input = dialog.getByRole("combobox");
  await expect(input).toBeFocused();
  await input.fill("openbit");
  const result = dialog.getByRole("option", { name: /Switch to project OpenBitRig/ });
  await expect(result).toBeVisible();
  await result.click();
  await expect(dialog).toBeHidden();
  await expect(page.getByRole("button", { name: /OpenBitRig \(fixture\).*branches/ })).toHaveAttribute("aria-expanded", "true");
  await page.getByRole("button", { name: "Hide sidebar" }).click();
  await page.keyboard.press("ControlOrMeta+k");
  await input.fill("openbit");
  await result.click();
  await expect(page.getByRole("button", { name: "Hide sidebar" })).toBeVisible();
});
