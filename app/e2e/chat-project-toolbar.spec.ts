import { chooseProject } from "./project-picker";
// Project selection follows an activated chat without starting a provider.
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

test("activating a project chat selects its build context, while manual choices remain possible", async ({ page }) => {
  const agent = { id: "agent-beta", repo: "/fixture/beta:repo", worktree: "/fixture/beta-worktree", branch: "rig/test", cmd: "sh", args: [], status: { state: "exited", code: 0 }, attention: "none" };
  let refreshAgent: (() => void) | undefined;
  await page.routeWebSocket("**/rpc", socket => socket.onMessage(raw => {
    const request = JSON.parse(String(raw));
    if (request.method === "agent.list") refreshAgent = () => socket.send(JSON.stringify({ jsonrpc: "2.0", method: "agent.changed", params: agent }));
    const results: Record<string, unknown> = {
      auth: { protocol_version: 1 },
      "project.list": [
        { name: "alpha", path: "/fixture/alpha" },
        { name: "beta", path: "/fixture/beta:repo" },
      ],
      "agent.list": [agent], "agent.attach": { scrollback: "", info: agent }, "job.list": [],
      "node.info": { name: "fixture", version: "test", protocol_version: 1, os: "macos", arch: "aarch64", uptime_ms: 0, targets: [] },
      "node.list": { paired: [], discovered: [] },
    };
    socket.send(JSON.stringify({ jsonrpc: "2.0", id: request.id, result: results[request.method] ?? null }));
  }));
  await page.goto(`${base}/#token=fixture-token`);
  const projects = page.getByLabel("Choose a project");
  await projects.click();
  await expect(page.getByRole("dialog", { name: "Choose a project" }).getByRole("button")).toContainText(["New project", "alpha", "beta"]);
  await page.keyboard.press("Escape");
  await chooseProject(page, "/fixture/beta:repo");
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.locator(".toolbar-title")).toHaveText("beta");
  await page.locator("details.tb-configuration summary").click();
  const buildProject = page.getByRole("combobox", { name: "Project", exact: true });
  await expect(buildProject).toHaveValue("/fixture/beta:repo");
  await buildProject.selectOption("/fixture/alpha");
  await expect(buildProject).toHaveValue("/fixture/alpha");

  await page.getByRole("button", { name: "New chat", exact: true }).click();
  await chooseProject(page, "/fixture/alpha");
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.locator(".toolbar-title")).toHaveText("alpha");
  await page.getByRole("button", { name: "Chat · beta" }).click();
  await expect(page.locator(".toolbar-title")).toHaveText("beta");
  await page.locator("details.tb-configuration summary").click();
  await expect(buildProject).toHaveValue("/fixture/beta:repo");
  await page.locator(".agent-chat:visible .chat-details summary").click();
  await expect(page.locator(".agent-chat:visible .chat-details")).toContainText("/fixture/beta:repo");

  // The sidebar agent belongs to beta, even when the preceding chat is alpha.
  await page.locator("details.tb-configuration summary").click();
  await page.getByRole("button", { name: "Chat · alpha" }).click();
  await page.getByRole("button", { name: "Show sidebar" }).click();
  const beta = page.getByRole("button", { name: /beta, 1 branch/ });
  if (await beta.getAttribute("aria-expanded") === "false") await beta.click();
  await page.locator(".agent", { hasText: "rig/test" }).click();
  await expect(page.locator(".toolbar-title")).toHaveText("beta");
  await page.locator("details.tb-configuration summary").click();
  await expect(buildProject).toHaveValue("/fixture/beta:repo");
  await expect(page.getByRole("combobox", { name: "Source" })).toHaveValue("agent-beta");

  // A later agent notification should not undo a deliberate settings choice.
  await buildProject.selectOption("/fixture/alpha");
  expect(refreshAgent).toBeDefined();
  refreshAgent!();
  await expect(buildProject).toHaveValue("/fixture/alpha");
});
