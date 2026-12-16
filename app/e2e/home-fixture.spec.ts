// Tests use an in-memory RPC peer. No daemon, provider, or account is used.
import { expect, test } from "@playwright/test";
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
  await expect(page.getByLabel("Choose a project")).toHaveValue("/fixture/open-bitrig");
  const draft = "Build a small offline app";
  await page.getByLabel("Describe what you want to build").fill(draft);
  const start = page.getByRole("button", { name: "Continue" });
  await expect(start).toBeVisible();
  await expect(page.getByRole("button", { name: "New project" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Show preview" })).toBeVisible();
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth);
  expect(overflow).toBe(false);
  await start.click();
  await expect(page.locator(".agent-chat:visible").getByLabel("Message", { exact: true })).toHaveValue(draft);
  await expect(page.locator(".agent-chat:visible").getByLabel("Message", { exact: true })).toBeDisabled();
  await expect(page.locator(".agent-chat:visible").getByText("/fixture/open-bitrig-feature", { exact: false })).toBeVisible();
  await expect(page.locator(".agent-chat:visible").getByRole("button", { name: "Connect", exact: true })).toBeVisible();
  await expect(page.getByText("Fixture response", { exact: false })).toHaveCount(0);
});

test("selects a discovered Codex model before opening the conversation", async ({ page }) => {
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await expect(page.getByLabel("Model")).toHaveValue("fixture-model");
  await page.getByLabel("Model").selectOption("fixture-model-b");
  await page.getByLabel("Describe what you want to build").fill("Test selection");
  await page.getByRole("button", { name: "Continue" }).click();
  await page.locator(".agent-chat:visible").getByRole("button", { name: "Connect", exact: true }).click();
  await expect(page.locator(".agent-chat:visible").getByLabel("Model")).toHaveValue("fixture-model-b");
  await expect(page.locator(".agent-chat:visible").getByLabel("Message", { exact: true })).toHaveValue("Test selection");
  await page.locator(".agent-chat:visible").getByRole("button", { name: "Send message" }).click();
  await expect(page.getByText("Fixture response:", { exact: false })).toBeVisible();
  const calls = await page.evaluate(() => (window as unknown as { fixtureCalls: {method: string; params: unknown}[] }).fixtureCalls);
  expect(calls.find(call => call.method === "codex.thread.start")?.params).toEqual({ cwd: "/fixture/worktree", model: "fixture-model-b" });
});
