import { chooseProject } from "./project-picker";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { createServer, type ViteDevServer } from "vite";
import { expect, test } from "@playwright/test";
import { chooseModel } from "./model-controls";
import { startRigd, testRepo } from "./rigd";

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

test("project plus prepares a chat with its selected checkout and keeps the draft and model", async ({ page }) => {
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await page.getByRole("button", { name: "Show sidebar" }).click();
  await expect(page.getByLabel("Model")).toContainText("Fixture model");
  await chooseModel(page, page, "Fixture model B");
  await page.getByLabel("Describe what you want to build").fill("A friendly project idea");
  const row = page.locator(".sb-row", { has: page.locator(".project-name", { hasText: "OpenBitRig (fixture)" }) });
  await row.hover();
  await page.getByRole("button", { name: "New chat for OpenBitRig (fixture)" }).click();
  await expect(page.getByLabel("Choose a project")).toHaveAttribute("data-project-path", "/fixture/open-bitrig");
  await expect(page.getByLabel("Describe what you want to build")).toHaveValue("A friendly project idea");
  await expect(page.getByLabel("Model")).toContainText("Fixture model B");
  await expect(page.locator(".agent-chat:visible")).toHaveCount(0);
  const before = await page.evaluate(() => (window as unknown as { fixtureCalls: {method: string}[] }).fixtureCalls.map(call => call.method));
  expect(before).not.toContain("agent.spawn");
  expect(before).not.toContain("codex.worktree.create");
  await page.getByRole("button", { name: "Continue" }).click();
  const chat = page.locator(".agent-chat:visible");
  await expect(chat.getByLabel("Message", { exact: true })).toHaveValue("A friendly project idea");
  await chat.getByRole("button", { name: "Connect Codex", exact: true }).click();
  await expect(chat.getByLabel("Model")).toContainText("Fixture model B");
  await chat.getByRole("button", { name: "Send message" }).click();
  await expect.poll(async () => page.evaluate(() => (window as unknown as { fixtureCalls: {method: string}[] }).fixtureCalls.some(call => call.method === "codex.thread.start"))).toBe(true);
  const calls = await page.evaluate(() => (window as unknown as { fixtureCalls: {method: string; params: unknown}[] }).fixtureCalls);
  expect(calls.find(call => call.method === "codex.worktree.create")?.params).toEqual({ repo: "/fixture/open-bitrig", checkout: "/fixture/open-bitrig-feature" });
  expect(calls.find(call => call.method === "codex.thread.start")?.params).toEqual({ cwd: "/fixture/worktree", model: "fixture-model-b" });
});

test("project build defaults persist and update the toolbar immediately", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await page.getByRole("button", { name: "Show sidebar" }).click();
  await chooseProject(page, "/fixture/open-bitrig");
  await page.getByRole("button", { name: "Continue" }).click();
  const row = page.locator(".sb-row", { has: page.locator(".project-name", { hasText: "OpenBitRig (fixture)" }) });
  await row.hover();
  await page.getByRole("button", { name: "Settings for OpenBitRig (fixture)" }).click();
  const dialog = page.getByRole("dialog", { name: "Project settings" });
  await dialog.getByText("Build defaults", { exact: true }).click();
  await dialog.getByLabel("Folder inside project").fill("app/ios");
  await dialog.getByLabel("Scheme or module").fill("DemoApp");
  await dialog.getByRole("button", { name: "Save build defaults" }).click();
  await expect(dialog.getByRole("status")).toHaveText("Saved");
  await dialog.screenshot({ path: test.info().outputPath("project-settings.png") });
  await page.keyboard.press("Escape");
  await page.locator("details.tb-configuration summary").click();
  await expect(page.getByLabel("Folder", { exact: true })).toHaveValue("app/ios");
  await page.locator("details.tb-configuration summary").click();
  await row.hover();
  await page.getByRole("button", { name: "Settings for OpenBitRig (fixture)" }).click();
  await dialog.getByText("Build defaults", { exact: true }).click();
  await expect(dialog.getByLabel("Folder inside project")).toHaveValue("app/ios");
  await expect(dialog.getByLabel("Scheme or module")).toHaveValue("DemoApp");
});

test("project settings report storage failure without claiming success", async ({ page }) => {
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await page.getByRole("button", { name: "Show sidebar" }).click();
  const row = page.locator(".sb-row", { has: page.locator(".project-name", { hasText: "OpenBitRig (fixture)" }) });
  await row.hover();
  await page.getByRole("button", { name: "Settings for OpenBitRig (fixture)" }).click();
  const dialog = page.getByRole("dialog", { name: "Project settings" });
  await dialog.getByText("Build defaults", { exact: true }).click();
  await dialog.getByLabel("Folder inside project").fill("app/ios");
  await page.evaluate(() => { Object.defineProperty(Storage.prototype, "setItem", { configurable: true, value: () => { throw new Error("storage unavailable"); } }); });
  await dialog.getByRole("button", { name: "Save build defaults" }).click();
  await expect(dialog.getByRole("status")).toHaveText("Could not save settings on this device.");
  await expect(dialog.getByText("Saved", { exact: true })).toHaveCount(0);
});

test("invalid build folders show an accessible error without changing saved defaults", async ({ page }) => {
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await page.getByRole("button", { name: "Show sidebar" }).click();
  const row = page.locator(".sb-row", { has: page.locator(".project-name", { hasText: "OpenBitRig (fixture)" }) });
  await row.hover();
  await page.getByRole("button", { name: "Settings for OpenBitRig (fixture)" }).click();
  const dialog = page.getByRole("dialog", { name: "Project settings" });
  await dialog.getByText("Build defaults", { exact: true }).click();
  const folder = dialog.getByLabel("Folder inside project");
  const save = dialog.getByRole("button", { name: "Save build defaults" });
  await folder.fill("app/ios");
  await save.click();
  await expect(dialog.getByRole("status")).toHaveText("Saved");
  for (const invalid of ["../outside", "/tmp/outside", "C:\\outside"]) {
    await folder.fill(invalid);
    await save.click();
    await expect(folder).toHaveAttribute("aria-invalid", "true");
    await expect(folder).toHaveAccessibleDescription(/Absolute paths and \. or \.\./);
    await expect(dialog.getByRole("alert")).toContainText("Enter a folder inside the project");
    await expect(dialog.getByText("Saved", { exact: true })).toHaveCount(0);
  }
  await page.keyboard.press("Escape");
  await row.hover();
  await page.getByRole("button", { name: "Settings for OpenBitRig (fixture)" }).click();
  await dialog.getByText("Build defaults", { exact: true }).click();
  await expect(dialog.getByLabel("Folder inside project")).toHaveValue("app/ios");
});

test("changing the starting folder affects the next chat", async ({ page }) => {
  const calls: { method: string; params: unknown }[] = [];
  const root = "/fixture/demo", feature = "/fixture/demo-feature";
  let selected = feature;
  await page.routeWebSocket(/\/rpc$/, socket => socket.onMessage(raw => {
    const request = JSON.parse(String(raw));
    calls.push(request);
    if (request.method === "project.open") selected = request.params.path;
    const project = { name: "demo", path: root, selected_checkout: selected };
    const results: Record<string, unknown> = {
      auth: { protocol_version: 1 }, "project.list": [project], "project.open": project,
      "agent.list": [], "job.list": [], "node.list": { paired: [], discovered: [] },
      "node.info": { name: "fixture", version: "test", protocol_version: 1, os: "macos", arch: "aarch64", uptime_ms: 0, targets: [] },
      "codex.start": null, "codex.account": { authenticated: true, auth_mode: "chatgpt" },
      "codex.models": { models: [{ id: "fixture", display_name: "Fixture" }], default_model: "fixture" },
      "codex.worktree.create": { path: "/fixture/tree", branch: "test", source_checkout: selected, base_commit: "abc123" },
      "codex.thread.start": { thread_id: "fixture-thread" }, "codex.turn.start": { turn_id: "fixture-turn" },
    };
    socket.send(JSON.stringify({ jsonrpc: "2.0", id: request.id, result: results[request.method] ?? null }));
  }));
  await page.goto(`${base}/#token=fixture-token`);
  await page.getByRole("button", { name: "Show sidebar" }).click();
  const row = page.locator(".sb-row", { has: page.locator(".project-name", { hasText: "demo" }) });
  await row.hover();
  await page.getByRole("button", { name: "Settings for demo" }).click();
  const dialog = page.getByRole("dialog", { name: "Project settings" });
  await dialog.getByText("Advanced", { exact: true }).click();
  await expect(dialog.getByLabel("Starting folder for new chats")).toHaveValue(feature);
  await dialog.getByLabel("Starting folder for new chats").selectOption(root);
  await expect(dialog.getByLabel("Starting folder for new chats")).toHaveValue(root);
  await page.keyboard.press("Escape");
  await row.hover();
  await page.getByRole("button", { name: "New chat for demo" }).click();
  await page.getByLabel("Describe what you want to build").fill("Use the original checkout");
  await page.getByRole("button", { name: "Continue" }).click();
  const chat = page.locator(".agent-chat:visible");
  await chat.getByRole("button", { name: "Connect Codex", exact: true }).click();
  await chat.getByRole("button", { name: "Send message" }).click();
  await expect.poll(() => calls.some(call => call.method === "codex.worktree.create")).toBe(true);
  expect(calls.find(call => call.method === "codex.worktree.create")?.params).toEqual({ repo: root, checkout: root });
});

test("project settings can be cancelled and removing a project leaves its files intact", async ({ page }) => {
  const rigd = await startRigd();
  try {
    const repo = testRepo(rigd.home);
    const file = join(repo, "README.md");
    const content = readFileSync(file, "utf8");
    await page.routeWebSocket(/\/rpc$/, socket => {
      const server = socket.connectToServer();
      socket.onMessage(raw => {
        const request = JSON.parse(String(raw));
        if (request.method.startsWith("codex.")) {
          const result = request.method === "codex.account" ? { authenticated: false, auth_mode: null } : null;
          socket.send(JSON.stringify({ jsonrpc: "2.0", id: request.id, result }));
        } else server.send(raw);
      });
      server.onMessage(raw => socket.send(raw));
    });
    await page.goto(`${rigd.base}/#token=${rigd.token}`);
    await page.getByRole("button", { name: "Show sidebar" }).click();
    await page.getByPlaceholder("Add project").fill(repo);
    await page.getByPlaceholder("Add project").press("Enter");
    const row = page.locator(".sb-row", { has: page.locator(".project-name", { hasText: "demo" }) });
    await expect(row).toBeVisible();
    await row.hover();
    await page.getByRole("button", { name: "Settings for demo" }).click();
    const dialog = page.getByRole("dialog", { name: "Project settings" });
    await expect(dialog).toBeVisible();
    await expect(dialog).toContainText(repo);
    await page.keyboard.press("Escape");
    await expect(dialog).toHaveCount(0);
    await expect(row).toBeVisible();
    await row.hover();
    await page.getByRole("button", { name: "Settings for demo" }).click();
    await dialog.getByRole("button", { name: "Remove from list…" }).click();
    await dialog.getByRole("button", { name: "Cancel", exact: true }).click();
    await expect(row).toBeVisible();
    await dialog.getByRole("button", { name: "Remove from list…" }).click();
    await dialog.getByRole("button", { name: "Remove from list", exact: true }).click();
    await expect(dialog).toHaveCount(0);
    await expect(row).toHaveCount(0);
    expect(existsSync(file)).toBe(true);
    expect(readFileSync(file, "utf8")).toBe(content);
    expect(existsSync(join(repo, ".git"))).toBe(true);
  } finally { await rigd.stop(); }
});
