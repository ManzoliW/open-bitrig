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

test("project picker floats above the blurred workspace and supports keyboard selection", async ({ page }) => {
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  const trigger = page.getByRole("button", { name: "Choose a project" });
  await expect(trigger).toContainText("New project");
  await trigger.click();
  const dialog = page.getByRole("dialog", { name: "Choose a project" });
  await expect(dialog.getByRole("button", { name: "New project" })).toBeFocused();
  await expect(dialog.getByRole("button", { name: "New project" })).toHaveAttribute("aria-pressed", "true");
  await expect(dialog).toHaveCSS("background-color", "rgba(0, 0, 0, 0)");
  await expect(page.locator(".project-picker-overlay")).toHaveCSS("backdrop-filter", "blur(12px)");
  await page.keyboard.press("ArrowDown");
  await expect(dialog.getByRole("button", { name: "OpenBitRig (fixture)" })).toBeFocused();
  await expect(dialog.getByRole("button", { name: "New project" })).toHaveAttribute("aria-pressed", "true");
  await expect(dialog.getByRole("button", { name: "OpenBitRig (fixture)" })).toHaveAttribute("aria-pressed", "false");
  await page.keyboard.press("Enter");
  await expect(dialog).toHaveCount(0);
  await expect(trigger).toHaveAttribute("data-project-path", "/fixture/open-bitrig");
  await expect(trigger).toBeFocused();
  await trigger.click();
  await page.keyboard.press("Escape");
  await expect(trigger).toHaveAttribute("data-project-path", "/fixture/open-bitrig");
  await expect(trigger).toBeFocused();
  await trigger.click();
  await dialog.getByRole("button", { name: "New project" }).click();
  await expect(trigger).toHaveAttribute("data-project-path", "");
});

test("long project lists scroll only within the available space", async ({ page }) => {
  await page.setViewportSize({ width: 900, height: 450 });
  await page.routeWebSocket("**/rpc", socket => socket.onMessage(raw => {
    const request = JSON.parse(String(raw));
    const results: Record<string, unknown> = {
      auth: { protocol_version: 1 },
      "project.list": Array.from({ length: 30 }, (_, index) => ({ name: `Project ${index}`, path: `/fixture/${index}` })),
      "agent.list": [], "job.list": [],
      "node.info": { name: "fixture", version: "test", protocol_version: 1, os: "macos", arch: "aarch64", uptime_ms: 0, targets: [] },
      "node.list": { paired: [], discovered: [] },
    };
    socket.send(JSON.stringify({ jsonrpc: "2.0", id: request.id, result: results[request.method] ?? null }));
  }));
  await page.goto(`${base}/#token=fixture-token`);
  await page.getByRole("button", { name: "Choose a project" }).click();
  const dialog = page.getByRole("dialog", { name: "Choose a project" });
  const geometry = await dialog.evaluate(element => ({ y: element.getBoundingClientRect().top, bottom: element.getBoundingClientRect().bottom, scrollHeight: element.scrollHeight, clientHeight: element.clientHeight }));
  expect(geometry.y).toBeGreaterThanOrEqual(0);
  expect(geometry.bottom).toBeLessThanOrEqual(450);
  expect(geometry.scrollHeight).toBeGreaterThan(geometry.clientHeight);
  await page.keyboard.press("End");
  await expect(dialog.getByRole("button", { name: "Project 29" })).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("button", { name: "Choose a project" })).toContainText("Project 29");
});
