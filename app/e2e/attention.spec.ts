// Push and attention (streams C and D): two windows on one rigd see each
// other's changes at once, without the old 2 s poll; an agent that rings the
// bell gets a badge and a count in the title until its tab is shown.

import { expect, test, type Page, connected } from "./panels";
import { startRigd, testRepo, type Rigd } from "./rigd";

let rigd: Rigd;
let repo: string;

test.beforeAll(async () => {
  rigd = await startRigd();
  repo = testRepo(rigd.home);
});

test.afterAll(async () => {
  await rigd?.stop();
});

/** Well under the 30 s safety refresh: only a push gets there in time. */
const PUSHED = { timeout: 1_500 };

const win = process.platform === "win32";

/** One JSON-RPC call on its own authenticated socket, from the test. */
async function rpc(method: string, params: unknown): Promise<unknown> {
  const socket = new WebSocket(rigd.base.replace("http", "ws") + "/rpc");
  await new Promise((done, fail) => {
    socket.onopen = done;
    socket.onerror = fail;
  });
  const call = (id: number, m: string, p: unknown) =>
    new Promise<unknown>((done, fail) => {
      const onMessage = (event: MessageEvent) => {
        const message = JSON.parse(String(event.data));
        if (message.id !== id) return;
        socket.removeEventListener("message", onMessage);
        if (message.error) fail(new Error(message.error.message));
        else done(message.result);
      };
      socket.addEventListener("message", onMessage);
      socket.send(JSON.stringify({ jsonrpc: "2.0", id, method: m, params: p }));
    });
  try {
    await call(1, "auth", { token: rigd.token });
    return await call(2, method, params);
  } finally {
    socket.close();
  }
}

async function open(page: Page) {
  await page.goto(`${rigd.base}/#token=${rigd.token}`);
  await connected(page);
}

test("a second window sees projects and agents change at once", async ({ context }) => {
  const a = await context.newPage();
  const b = await context.newPage();
  await open(a);
  await open(b);

  await a.getByPlaceholder("Add project").fill(repo);
  await a.getByPlaceholder("Add project").press("Enter");
  await expect(a.locator(".project-name", { hasText: "demo" })).toBeVisible();
  await expect(b.locator(".project-name", { hasText: "demo" })).toBeVisible(PUSHED);

  await a.locator(".sb-row", { has: a.locator(".project-name", { hasText: "demo" }) }).hover();
  await a.getByRole("button", { name: "Settings for demo" }).click();
  await a.getByRole("dialog", { name: "Project settings" }).getByText("Advanced", { exact: true }).click();
  await a.getByRole("button", { name: "Open agent options" }).click();
  const dialog = a.getByRole("dialog", { name: "New agent" });
  await dialog.getByLabel("Command").fill(win ? "cmd" : "sh");
  await dialog.getByLabel("Arguments").fill(win ? "/Q /K prompt $G" : "");
  await dialog.getByRole("button", { name: "Start agent" }).click();
  // Spawning runs several git commands; slow on a busy Windows machine.
  await expect(dialog).toBeHidden({ timeout: 20_000 });
  const row = (page: Page) => page.locator(".agent", { hasText: "rig/" });
  await expect(row(a)).toBeVisible();
  await expect(row(b)).toBeVisible(PUSHED);
  await expect(row(b).locator(".dot.running")).toBeVisible();

  await a.locator(".tab.active").getByRole("button", { name: "Stop" }).click();
  // The process takes a moment to end; then both hear of it together.
  await expect(row(a).locator(".dot.exited")).toBeVisible({ timeout: 15_000 });
  await expect(row(b).locator(".dot.exited")).toBeVisible(PUSHED);
});

test("an agent that rings the bell is badged until its tab is shown", async ({ page }) => {
  await rpc("project.open", { path: repo });
  await open(page);
  await expect(page).toHaveTitle("rig");

  // Started from elsewhere (as the CLI would), so no tab shows it. It rings
  // once, then keeps running.
  const script = "setTimeout(()=>process.stdout.write('ring'+String.fromCharCode(7)),1000);setInterval(()=>{},1000)";
  const agent = (await rpc("agent.spawn", {
    cmd: "node",
    args: ["-e", script],
    repo,
    branch: "bell",
  })) as { id: string };

  const row = page.locator(".agent", { hasText: "bell" });
  await expect(row).toBeVisible(PUSHED);
  await expect(row.locator(".attention-badge")).toBeVisible({ timeout: 10_000 });
  await expect(page).toHaveTitle("(1) rig");
  // (The status bar's count shows with a tab open; Home has none.)

  // Showing it, in a focused window, marks it seen.
  await row.click();
  await expect(page.locator(".tab.active")).toContainText("bell");
  await expect(row.locator(".attention-badge")).toHaveCount(0, PUSHED);
  await expect(page.locator(".tab.active .attention-badge")).toHaveCount(0);
  await expect(page).toHaveTitle("rig");

  await rpc("agent.kill", { id: agent.id });
});
