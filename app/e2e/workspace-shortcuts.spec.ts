import { expect, test } from "@playwright/test";
import { createServer, type ViteDevServer } from "vite";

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

test("new chat and sidebar shortcuts work without discarding drafts", async ({ page }) => {
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await expect(page.getByRole("heading", { name: "What app do you want to build?" })).toBeVisible({ timeout: 30000 });
  const draft = page.getByLabel("Describe what you want to build");
  await draft.fill("Preserve this draft");
  await page.keyboard.press("ControlOrMeta+b");
  await expect(page.getByRole("button", { name: "Hide sidebar" })).toHaveAttribute("aria-pressed", "true");
  await page.keyboard.press("ControlOrMeta+b");
  await expect(page.getByRole("button", { name: "Show sidebar" })).toBeVisible();
  await page.getByLabel("Choose a project").selectOption("/fixture/open-bitrig");
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.locator(".agent-chat:visible")).toHaveCount(1);
  await expect(page.getByLabel("Agent chat")).toBeVisible();
  await page.keyboard.press("ControlOrMeta+n");
  await expect(draft).toHaveValue("Preserve this draft");
});

test("project settings block workspace shortcuts without blocking editing or Escape", async ({ page }) => {
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await page.getByRole("button", { name: "Show sidebar" }).click();
  await page.getByLabel("Choose a project").selectOption("/fixture/open-bitrig");
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.locator(".agent-chat:visible")).toHaveCount(1);
  const row = page.locator(".sb-row", { has: page.locator(".project-name", { hasText: "OpenBitRig (fixture)" }) });
  await row.hover();
  await page.getByRole("button", { name: "Settings for OpenBitRig (fixture)" }).click();
  const modal = page.getByRole("dialog", { name: "Project settings" });
  await modal.getByText("Build defaults", { exact: true }).click();
  const folder = modal.getByLabel("Folder inside project");
  await folder.fill("app");
  await folder.press("ControlOrMeta+a");
  await folder.pressSequentially("ios");
  await expect(folder).toHaveValue("ios");
  const before = await page.evaluate(() => (window as unknown as { fixtureCalls: {method: string}[] }).fixtureCalls.length);
  for (const key of ["ControlOrMeta+n", "ControlOrMeta+b", "ControlOrMeta+Shift+b", "ControlOrMeta+r", "ControlOrMeta+k"]) {
    await page.keyboard.press(key);
    await expect(modal).toBeVisible();
  }
  await expect(folder).toHaveValue("ios");
  await expect(page.locator(".palette-shell")).toHaveCount(0);
  const calls = await page.evaluate((index) => (window as unknown as { fixtureCalls: {method: string}[] }).fixtureCalls.slice(index), before);
  expect(calls.filter(call => /^(build|run)\./.test(call.method))).toEqual([]);
  await page.keyboard.press("Escape");
  await expect(modal).toHaveCount(0);
  await expect(page.locator(".agent-chat:visible")).toHaveCount(1);
  await expect(page.getByRole("button", { name: "Hide sidebar" })).toBeVisible();
  await page.keyboard.press("ControlOrMeta+k");
  await expect(page.getByRole("dialog", { name: "Command palette" })).toBeVisible();
});
