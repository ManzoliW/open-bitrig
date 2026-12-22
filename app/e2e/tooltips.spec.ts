import { chooseProject } from "./project-picker";
import { expect, test } from "@playwright/test";
import { chooseModel } from "./model-controls";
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

test("icon tooltips appear on hover and keyboard focus without changing button names", async ({ page }) => {
  // The sidebar opens at once. While it slides open its buttons move under a
  // still mouse, and a tooltip opens only when the mouse moves.
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  const sidebar = page.getByRole("button", { name: "Show sidebar" });
  await sidebar.hover();
  await expect(page.getByRole("tooltip")).toContainText("Show sidebar");
  await expect(sidebar).not.toHaveAttribute("title");
  await sidebar.focus();
  await expect(page.getByRole("tooltip")).toContainText("Show sidebar");
  await page.keyboard.press("Escape");
  await expect(page.getByRole("tooltip")).toHaveCount(0);
  await sidebar.click();
  const row = page.locator(".sb-row", { has: page.locator(".project-name", { hasText: "OpenBitRig (fixture)" }) });
  await row.hover();
  const settings = page.getByRole("button", { name: "Settings for OpenBitRig (fixture)" });
  await settings.hover();
  await expect(page.getByRole("tooltip")).toContainText("Settings for OpenBitRig (fixture)");
});

test("a disabled send control explains what is needed without becoming interactive", async ({ page }) => {
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await chooseProject(page, "/fixture/open-bitrig");
  await page.getByRole("button", { name: "Continue" }).click();
  const send = page.locator(".agent-chat:visible").getByRole("button", { name: "Send message" });
  await expect(send).toBeDisabled();
  await send.locator("..").hover();
  await expect(page.getByRole("tooltip")).toContainText("Connect Codex to send");
  await expect(send).toBeDisabled();
  const unavailable = page.getByRole("group", { name: "Connect Codex to send" });
  // Make any exit animation long enough to exercise reopening while it is still running.
  await page.addStyleTag({ content: '[data-slot="tooltip-content"][data-state="closed"] { animation-duration: 2s !important; }' });
  await page.keyboard.press("Escape");
  await expect(unavailable).toHaveAttribute("data-state", "closed");
  await page.locator(".agent-chat:visible").getByLabel("Message", { exact: true }).focus();
  await page.keyboard.press("Tab");
  await expect(unavailable).toBeFocused();
  await expect(unavailable).toHaveAttribute("aria-disabled", "true");
  await expect(page.getByRole("tooltip")).toContainText("Connect Codex to send");
  const before = await page.evaluate(() => (window as unknown as { fixtureCalls: {method: string}[] }).fixtureCalls.length);
  await page.keyboard.press("Enter");
  await expect(send).toBeDisabled();
  const calls = await page.evaluate(index => (window as unknown as { fixtureCalls: {method: string}[] }).fixtureCalls.slice(index), before);
  expect(calls.some(call => call.method === "codex.worktree.create" || call.method === "codex.turn.start")).toBe(false);
});

test("tooltips inside native dialogs stay above the dialog and Escape dismisses the tooltip first", async ({ page }) => {
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await chooseProject(page, "/fixture/open-bitrig");
  await chooseModel(page, page, "Claude Sonnet");
  await page.getByRole("button", { name: "Continue" }).click();
  const dialog = page.getByRole("dialog", { name: "Continue with Claude Code" });
  await expect(dialog).toBeVisible();
  const close = dialog.getByRole("button", { name: "Close", exact: true });
  await close.focus();
  const tooltip = dialog.getByRole("tooltip");
  await expect(tooltip).toHaveText("Close");
  await page.keyboard.press("Escape");
  await expect(tooltip).toHaveCount(0);
  await expect(dialog).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
});
