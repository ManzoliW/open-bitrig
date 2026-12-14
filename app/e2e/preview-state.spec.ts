// A fake RPC peer supplies one simulator frame; no simulator or credentials are used.
import { expect, test, type WebSocketRoute } from "@playwright/test";
import { startRigd, type Rigd } from "./rigd";

let rigd: Rigd;
test.beforeAll(async () => { rigd = await startRigd(); });
test.afterAll(async () => { await rigd?.stop(); });

test("keeps the last preview frame when a run ends while Build is selected", async ({ page }) => {
  const simulator = { udid: "fixture", name: "Test simulator", runtime: "Test OS", state: "Booted", platform: "ios" };
  const info = { id: "fixture-run", kind: "run", project: "/fixture", node: "fixture", title: "Fixture run", status: "running", started_ms: 1, errors: 0, warnings: 0, simulator };
  let peer: WebSocketRoute | undefined;
  await page.routeWebSocket("**/rpc", (socket) => {
    peer = socket;
    socket.onMessage((message) => {
      if (typeof message !== "string") return;
      const request = JSON.parse(message) as { id: number; method: string };
      const results: Record<string, unknown> = {
        auth: { protocol_version: 1 },
        "project.list": [], "agent.list": [], "node.list": { paired: [], discovered: [] },
        "node.info": { name: "Fixture", version: "test", protocol_version: 1, os: "test", arch: "test", uptime_ms: 0, targets: [] },
        "job.list": [info], "job.get": { info, log: "fixture log", diagnostics: [] },
        "sim.stream.start": { stream: 7, simulator }, "sim.stream.stop": null,
      };
      socket.send(JSON.stringify({ jsonrpc: "2.0", id: request.id, result: results[request.method] ?? null }));
      if (request.method === "sim.stream.start") {
        const header = Buffer.alloc(16);
        header[0] = 1; header[1] = 2; header.writeUInt32BE(7, 4);
        const png = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+/a8sAAAAASUVORK5CYII=", "base64");
        setTimeout(() => socket.send(Buffer.concat([header, png])), 100);
      }
    });
  });
  await page.goto(`${rigd.base}/#token=fixture`);
  await page.getByRole("button", { name: /Fixture run/ }).click();
  const image = page.getByRole("img", { name: /Test simulator/ });
  await expect(image).toBeVisible();
  const initialSource = await image.getAttribute("src");
  await page.getByRole("button", { name: "Build", exact: true }).click();
  peer?.send(JSON.stringify({ jsonrpc: "2.0", method: "job.done", params: { job_id: info.id, status: "succeeded", duration_ms: 100, errors: 0, warnings: 0 } }));
  await page.getByRole("button", { name: "Preview", exact: true }).click();
  await expect(image).toBeVisible();
  await expect(image).toHaveAttribute("src", initialSource!);
  await expect(page.getByText("stopped", { exact: false })).toBeVisible();
});
