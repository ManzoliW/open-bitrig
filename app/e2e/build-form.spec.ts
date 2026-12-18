// Exercise the sidebar build form against an in-memory RPC peer.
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

test("sidebar build selects preserve labels, values and Android behavior", async ({ page }) => {
  await page.routeWebSocket("**/rpc", socket => socket.onMessage(raw => {
    const request = JSON.parse(String(raw));
    const results: Record<string, unknown> = {
      auth: { protocol_version: 1 },
      "project.list": [{ name: "demo", path: "/fixture/demo" }],
      "agent.list": [], "job.list": [],
      "node.info": { name: "fixture", version: "test", protocol_version: 1, os: "macos", arch: "aarch64", uptime_ms: 0, targets: ["ios-sim", "android-emu"] },
      "node.list": { paired: [], discovered: [] },
    };
    socket.send(JSON.stringify({ jsonrpc: "2.0", id: request.id, result: results[request.method] ?? null }));
  }));
  await page.goto(`${base}/#token=fixture-token`);
  await page.getByRole("button", { name: "Show sidebar" }).click();
  const project = page.locator(".project").filter({ has: page.getByText("demo", { exact: true }) });
  await project.locator(".sb-row").hover();
  await project.getByRole("button", { name: "Build", exact: true }).click();

  const destination = project.getByLabel("Destination");
  const configuration = project.getByLabel("Configuration");
  const target = project.getByLabel("Target");
  await destination.selectOption("macos");
  await configuration.selectOption("Release");
  await target.selectOption("ios-sim");
  await expect(destination).toHaveValue("macos");
  await expect(configuration).toHaveValue("Release");
  await expect(target).toHaveValue("ios-sim");

  await target.selectOption("android-emu");
  await expect(project.getByLabel("Destination")).toHaveCount(0);
  await expect(project.getByLabel("Module")).toBeVisible();
  await expect(project.getByRole("button", { name: "Build on the Mac" })).toHaveCount(0);
  await expect(configuration).toHaveValue("Release");
  await target.selectOption("ios-sim");
  await expect(project.getByLabel("Destination")).toHaveValue("macos");
});
