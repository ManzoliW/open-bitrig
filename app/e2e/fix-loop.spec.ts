// The fix loop: a real rigd with a shell agent, and builds faked at the
// socket (no Mac). With an agent's tab shown, the toolbar's Source is that
// agent's worktree and Build sends it to rigd; a failed build's "Fix with
// agent" types the issues into the agent's terminal and shows its tab.
// With SHOTS=<folder>, also saves a screenshot.

import { join } from "node:path";
import { expect, test, type Page, type WebSocketRoute, workspace } from "./panels";
import { startRigd, testRepo, type Rigd } from "./rigd";

let rigd: Rigd;

test.beforeAll(async () => {
  rigd = await startRigd();
});

test.afterAll(async () => {
  await rigd?.stop();
});

const win = process.platform === "win32";
const shell = win ? { cmd: "cmd", args: "/Q /K prompt $G" } : { cmd: "sh", args: "" };

const ISSUE = {
  severity: "error",
  message: "Cannot find 'titel' in scope",
  file: "ios/App/View.swift",
  line: 12,
  column: 5,
};

type Fake = { builds: { path: string }[]; worktrees: string[] };

/** Proxies the UI's socket to rigd, answering `build.start` with a failed build. */
async function proxy(page: Page): Promise<Fake> {
  const fake: Fake = { builds: [], worktrees: [] };
  await page.routeWebSocket(/\/rpc$/, (socket: WebSocketRoute) => {
    const server = socket.connectToServer();
    const send = (method: string, params: unknown) =>
      socket.send(JSON.stringify({ jsonrpc: "2.0", method, params }));
    socket.onMessage((message) => {
      const call = typeof message === "string" ? JSON.parse(message) : null;
      if (call?.method !== "build.start") return server.send(message);
      fake.builds.push(call.params);
      const id = String(900 + fake.builds.length);
      const info = {
        id,
        kind: "build",
        project: call.params.path,
        node: "studio-mac",
        title: "App (Debug)",
        status: "running",
        started_ms: Date.now(),
        errors: 0,
        warnings: 0,
      };
      socket.send(JSON.stringify({ jsonrpc: "2.0", id: call.id, result: info }));
      send("job.started", info);
      send("job.log", { job_id: id, text: "rig: synced\n** BUILD FAILED **\n" });
      setTimeout(() => {
        send("job.diagnostic", { job_id: id, diagnostic: ISSUE });
        send("job.done", { job_id: id, status: "failed", duration_ms: 1200, errors: 1, warnings: 0 });
      }, 300);
    });
    server.onMessage((message) => {
      // Note each agent's worktree as rigd reports it.
      const reply = typeof message === "string" ? JSON.parse(message) : null;
      if (typeof reply?.result?.worktree === "string") fake.worktrees.push(reply.result.worktree);
      socket.send(message);
    });
  });
  return fake;
}

const screen = (page: Page) => page.locator(".agent-terminal:visible .xterm-rows");

test("errors go from a failed build to the agent whose worktree was built", async ({ page }) => {
  await page.setViewportSize({ width: 1500, height: 820 });
  const fake = await proxy(page);
  const repo = testRepo(rigd.home);
  await page.goto(`${rigd.base}/#token=${rigd.token}`);
  await page.getByPlaceholder("Add project").fill(repo);
  await page.getByPlaceholder("Add project").press("Enter");
  await expect(page.locator(".project-name", { hasText: "demo" })).toBeVisible();

  // No agent yet: nothing to choose.
  const toolbar = page.locator("header.toolbar");
  await expect(toolbar.getByRole("combobox", { name: "Source" })).toHaveCount(0);

  await page.locator(".sb-row", { has: page.locator(".project-name", { hasText: "demo" }) }).hover();
  await page.getByRole("button", { name: "Settings for demo" }).click();
  await page.getByRole("dialog", { name: "Project settings" }).getByText("Advanced", { exact: true }).click();
  await page.getByRole("button", { name: "Open agent options" }).click();
  const dialog = page.getByRole("dialog", { name: "New agent" });
  await dialog.getByLabel("Command").fill(shell.cmd);
  await dialog.getByLabel("Arguments").fill(shell.args);
  await dialog.getByRole("button", { name: "Start agent" }).click();
  await expect(dialog).toBeHidden({ timeout: 20_000 });
  await expect(page.locator(".agent-terminal:visible")).toBeVisible();
  expect(fake.worktrees.length).toBeGreaterThan(0);
  const worktree = fake.worktrees[0];

  // The agent's tab is shown, so Source (in Build settings) is its worktree
  // and Build uses it.
  await workspace(page, "demo");
  const settings = toolbar.locator("details.tb-configuration summary");
  const source = toolbar.getByRole("combobox", { name: "Source" });
  await expect(source.locator("option:checked")).toHaveText(new RegExp(`^${shell.cmd} · rig/${shell.cmd}-`));
  await toolbar.getByRole("button", { name: "Build", exact: true }).click();
  await expect.poll(() => fake.builds.length).toBe(1);
  expect(fake.builds[0].path).toBe(worktree);
  await settings.click(); // closed again: it covers part of the page

  // The build failed: its tab offers to send the issue to the agent.
  const view = page.locator(".build-view:visible");
  const fix = view.getByRole("button", { name: "Fix with agent" });
  await expect(fix).toBeVisible();
  await fix.click();
  await expect(page.locator(".agent-terminal:visible")).toBeVisible();
  await expect(screen(page)).toContainText("ios/App/View.swift:12:5: error: Cannot find 'titel' in scope", {
    timeout: 15_000,
  });

  // The drawer's Issues offer the same, for all of them or one row.
  await page.getByRole("tab", { name: /Issues/ }).click();
  await expect(page.getByRole("button", { name: "Send 1 issue to agent" })).toBeVisible();
  await page.locator(".issue").first().hover();
  const issueFix = page.getByRole("button", { name: "Fix this issue with an agent" });
  await expect(issueFix).toBeVisible();
  await issueFix.hover();
  await expect(page.getByRole("tooltip")).toContainText("Fix this issue with an agent");
  await page.mouse.move(0, 0);
  await issueFix.focus();
  await expect(page.getByRole("tooltip")).toContainText("Fix this issue with an agent");
  if (process.env.SHOTS) await page.screenshot({ path: join(process.env.SHOTS, "fix-loop.png") });

  // Picking the main checkout builds the project's own folder.
  await settings.click();
  await source.selectOption({ label: "Main checkout" });
  await toolbar.getByRole("button", { name: "Build", exact: true }).click();
  await expect.poll(() => fake.builds.length).toBe(2);
  expect(fake.builds[1].path.toLowerCase().replace(/\\/g, "/")).toBe(repo.toLowerCase().replace(/\\/g, "/"));
});
