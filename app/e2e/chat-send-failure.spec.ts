import { chooseProject } from "./project-picker";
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
test.afterAll(async () => { await server.close(); });

for (const [method, message, sent] of [
  ["codex.worktree.create", "Could not prepare the worktree.", false],
  ["codex.thread.start", "Could not start the Codex conversation.", false],
  ["codex.turn.start", "Could not confirm whether Codex received the message.", true],
] as const) {
  test(`restores draft safely after ${method} failure`, async ({ page }) => {
    await page.routeWebSocket("**/rpc", socket => socket.onMessage(raw => {
      const request = JSON.parse(String(raw));
      if (request.method === method) {
        socket.send(JSON.stringify({ jsonrpc: "2.0", id: request.id, error: { code: -32000, message: "secret-in-backend-error" } }));
        return;
      }
      const results: Record<string, unknown> = {
        auth: { protocol_version: 1 }, "project.list": [{ name: "demo", path: "/fixture/demo" }],
        "agent.list": [], "job.list": [], "node.list": { paired: [], discovered: [] },
        "node.info": { name: "fixture", version: "test", protocol_version: 1, os: "macos", arch: "aarch64", uptime_ms: 0, targets: [] },
        "codex.start": null, "codex.account": { authenticated: true, auth_mode: "chatgpt" },
        "codex.models": { models: [{ id: "fixture", display_name: "Fixture" }], default_model: "fixture" },
        "codex.worktree.create": { path: "/fixture/tree", branch: "fixture", source_checkout: "/fixture/demo", base_commit: "abc" },
        "codex.thread.start": { thread_id: "fixture-thread" },
      };
      socket.send(JSON.stringify({ jsonrpc: "2.0", id: request.id, result: results[request.method] ?? null }));
    }));
    await page.goto(`${base}/#token=fixture-token`);
    await chooseProject(page, "/fixture/demo");
    await page.getByRole("button", { name: "Continue" }).click();
    const chat = page.locator(".agent-chat:visible");
    await chat.getByRole("button", { name: "Connect Codex", exact: true }).click();
    const input = chat.getByLabel("Message", { exact: true });
    await input.fill("Keep this draft");
    await chat.getByRole("button", { name: "Send message" }).click();
    await expect(chat.getByText(message, { exact: false })).toBeVisible();
    await expect(input).toHaveValue("Keep this draft");
    await expect(chat.locator(".chat-user")).toHaveCount(sent ? 1 : 0);
    await expect(page.locator("body")).not.toContainText("secret-in-backend-error");
  });
}
