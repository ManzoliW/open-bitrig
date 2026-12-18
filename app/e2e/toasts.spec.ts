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

test("repeated global errors share a persistent toast until dismissed", async ({ page }) => {
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  const button = page.getByRole("button", { name: "Continue", exact: true });
  await button.press("Enter");
  const alerts = page.getByRole("alert").filter({ hasText: "Creating a project is available in the desktop app." });
  await expect(alerts).toHaveCount(1);
  await button.press("Enter");
  await expect(alerts).toHaveCount(1);
  await expect(page.locator(".banner.error")).toHaveCount(0);
  const first = page.locator("[data-sonner-toast]").first();
  await first.hover();
  await first.locator("[data-close-button]").click();
  await expect(alerts).toHaveCount(0);
  await button.press("Enter");
  await expect(alerts).toHaveCount(1);
  // A fresh connection mounts a new workspace and must not inherit a stale
  // deduplication entry or notifications from the previous session.
  await page.evaluate(() => { location.hash = "token=reconnected-fixture"; });
  await expect(page.getByRole("button", { name: "Continue", exact: true })).toBeVisible();
  await expect(alerts).toHaveCount(0);
  await button.press("Enter");
  await expect(alerts).toHaveCount(1);
});

test("a failed starting-folder change is visible inside project settings", async ({ page }) => {
  const root = "/fixture/demo", feature = "/fixture/demo-feature";
  let fail = true;
  await page.routeWebSocket(/\/rpc$/, socket => socket.onMessage(raw => {
    const request = JSON.parse(String(raw));
    if (request.method === "project.open" && fail) {
      fail = false;
      socket.send(JSON.stringify({ jsonrpc: "2.0", id: request.id, error: { code: -32000, message: "Folder unavailable" } }));
      return;
    }
    const project = { name: "demo", path: root, selected_checkout: request.method === "project.open" ? request.params.path : feature };
    const results: Record<string, unknown> = {
      auth: { protocol_version: 1 }, "project.list": [project], "project.open": project,
      "agent.list": [], "job.list": [], "node.list": { paired: [], discovered: [] },
      "node.info": { name: "fixture", version: "test", protocol_version: 1, os: "macos", arch: "aarch64", uptime_ms: 0, targets: [] },
      "codex.start": null, "codex.account": { authenticated: false, auth_mode: null },
    };
    socket.send(JSON.stringify({ jsonrpc: "2.0", id: request.id, result: results[request.method] ?? null }));
  }));
  await page.goto(`${base}/#token=fixture-token`);
  await page.getByRole("button", { name: "Show sidebar" }).click();
  await page.locator(".sb-row", { has: page.locator(".project-name", { hasText: "demo" }) }).hover();
  await page.getByRole("button", { name: "Settings for demo" }).click();
  const dialog = page.getByRole("dialog", { name: "Project settings" });
  await dialog.getByText("Advanced", { exact: true }).click();
  const folder = dialog.getByLabel("Starting folder for new chats");
  await folder.selectOption(root);
  await expect(dialog.getByRole("alert")).toContainText("Could not select this folder");
  await folder.selectOption(root);
  await expect(dialog.getByRole("alert")).toHaveCount(0);
  await expect(folder).toHaveValue(root);
});
