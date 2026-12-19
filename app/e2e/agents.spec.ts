// M3 "Done" check, browser half: open a project, start an agent, type into
// its terminal, reload and reattach, stop it.

import { expect, test, type Page, connected } from "./panels";
import { startRigd, testRepo, type Rigd } from "./rigd";

let rigd: Rigd;

test.beforeAll(async () => {
  rigd = await startRigd();
});

test.afterAll(async () => {
  await rigd?.stop();
});

// The typed line differs from the expected output, so a match proves the
// shell ran it, not just that the terminal echoed it.
const shell =
  process.platform === "win32"
    ? { cmd: "cmd", args: "/Q /K prompt $G", line: "echo rig-%OS%-ok", out: "rig-Windows_NT-ok" }
    : { cmd: "sh", args: "", line: "echo rig-$((6*7))-ok", out: "rig-42-ok" };

const screen = (page: Page) => page.locator(".agent-terminal:visible .xterm-rows");

test("agents are usable from a browser", async ({ page }) => {
  const repo = testRepo(rigd.home);

  // Without a token the UI asks for one.
  await page.goto(rigd.base + "/");
  await expect(page.getByText("Connect to rigd")).toBeVisible();

  // `rig ui` puts the token in the fragment; the page keeps it and hides it.
  await page.goto(`${rigd.base}/#token=${rigd.token}`);
  await connected(page);
  expect(page.url()).not.toContain(rigd.token);

  await page.getByPlaceholder("Add project").fill(repo);
  await page.getByPlaceholder("Add project").press("Enter");
  await expect(page.locator(".project-name", { hasText: "demo" })).toBeVisible();

  await page.locator(".sb-row", { has: page.locator(".project-name", { hasText: "demo" }) }).hover();
  await page.getByRole("button", { name: "Settings for demo" }).click();
  await page.getByRole("dialog", { name: "Project settings" }).getByText("Advanced", { exact: true }).click();
  await page.getByRole("button", { name: "Open agent options" }).click();
  await page.getByLabel("Command").fill(shell.cmd);
  await page.getByLabel("Arguments").fill(shell.args);
  await page.getByRole("button", { name: "Start agent" }).click();

  const tab = page.locator(".tab.active");
  // Spawning runs several git commands; slow on a busy Windows machine.
  await expect(tab).toContainText(`${shell.cmd} · rig/${shell.cmd}-1`, { timeout: 20_000 });
  await page.locator(".agent-terminal:visible").click();
  await page.keyboard.type(shell.line + "\n");
  await expect(screen(page)).toContainText(shell.out, { timeout: 15_000 });

  // xterm owns its selection: users can select terminal output with the mouse
  // even though the surrounding application chrome is not selectable.
  const output = screen(page).getByText(shell.out, { exact: false }).last();
  const outputBounds = (await output.boundingBox())!;
  await page.mouse.dblclick(outputBounds.x + 8, outputBounds.y + outputBounds.height / 2);
  await expect(page.locator(".agent-terminal:visible .xterm-selection div").first()).toBeVisible();

  // A reload keeps the token and the agent; the scrollback comes back.
  await page.reload();
  await page.locator(".agent", { hasText: `rig/${shell.cmd}-1` }).click();
  await expect(screen(page)).toContainText(shell.out);
  await page.locator(".agent-terminal:visible").click();
  await page.keyboard.type("echo second-line\n");
  await expect(screen(page)).toContainText("second-line", { timeout: 15_000 });

  await page.locator(".tab.active").getByRole("button", { name: "Stop" }).click();
  await expect(screen(page)).toContainText("[process killed]", { timeout: 15_000 });
  await expect(page.locator(".tab.active .dot.exited")).toBeVisible();
});

test("a wrong token is refused", async ({ page }) => {
  await page.goto(`${rigd.base}/#token=${"0".repeat(64)}`);
  await expect(page.getByText("rigd refused that token.")).toBeVisible();
});
