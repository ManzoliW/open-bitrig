// Reviewing an agent's changes: a shell agent edits and creates files in
// its worktree, and the Changes view shows them with their diff.

import { expect, test, type Page } from "./panels";
import { startRigd, testRepo, type Rigd } from "./rigd";

let rigd: Rigd;

test.beforeAll(async () => {
  rigd = await startRigd();
});

test.afterAll(async () => {
  await rigd?.stop();
});

const win = process.platform === "win32";
const shell = win
  ? {
      cmd: "cmd",
      args: "/Q /K prompt $G",
      // `>` with no space before it would make `2>` a redirect of stderr.
      edit: "(echo line one& echo line two)> notes.txt & echo changed>> README.md & echo done-%OS%",
      done: "done-Windows_NT",
    }
  : {
      cmd: "sh",
      args: "",
      edit: "printf 'line one\\nline two\\n' > notes.txt; echo changed >> README.md; echo done-$((6*7))",
      done: "done-42",
    };

const screen = (page: Page) => page.locator(".agent-terminal:visible .xterm-rows");

async function openWithAgent(page: Page) {
  const repo = testRepo(rigd.home);
  await page.goto(`${rigd.base}/#token=${rigd.token}`);
  await page.getByPlaceholder("Add project").fill(repo);
  await page.getByPlaceholder("Add project").press("Enter");
  await expect(page.locator(".project-name", { hasText: "demo" })).toBeVisible();

  await page.locator(".sb-row", { has: page.locator(".project-name", { hasText: "demo" }) }).hover();
  await page.getByRole("button", { name: "Settings for demo" }).click();
  await page.getByRole("dialog", { name: "Project settings" }).getByText("Advanced", { exact: true }).click();
  await page.getByRole("button", { name: "Open agent options" }).click();
  const dialog = page.getByRole("dialog", { name: "New agent" });
  await expect(dialog).toBeVisible();
  await expect(dialog.getByRole("button", { name: /Claude Code/ })).toBeVisible();
  await expect(dialog.getByRole("button", { name: /Codex/ })).toBeVisible();
  await dialog.getByLabel("Command").fill(shell.cmd);
  await dialog.getByLabel("Arguments").fill(shell.args);
  await dialog.getByRole("button", { name: "Start agent" }).click();
  // Spawning runs several git commands; slow on a busy Windows machine.
  await expect(dialog).toBeHidden({ timeout: 20_000 });
}

test("the Changes view shows what an agent did", async ({ page }) => {
  await page.setViewportSize({ width: 1200, height: 780 });
  await openWithAgent(page);

  const view = page.locator(".agent-view:visible");
  await page.locator(".agent-terminal:visible").click();
  await page.keyboard.type(shell.edit + "\n");
  await expect(screen(page)).toContainText(shell.done, { timeout: 15_000 });

  await view.getByRole("button", { name: "Changes" }).click();
  await expect(page.locator(".agent-terminal:visible")).toHaveCount(0);
  const files = view.getByRole("list", { name: "Changed files" });
  await expect(files.getByRole("button", { name: /notes\.txt/ })).toBeVisible({ timeout: 15_000 });
  await expect(files.getByRole("button", { name: /README\.md/ })).toBeVisible();
  await expect(view.locator(".changes-head")).toContainText("2 files changed");

  await files.getByRole("button", { name: /notes\.txt/ }).click();
  const diff = view.getByLabel("Diff of notes.txt");
  await expect(diff.locator(".diff-line.add")).toHaveCount(2);
  await expect(diff).toContainText("line two");

  await files.getByRole("button", { name: /README\.md/ }).click();
  await expect(view.getByLabel("Diff of README.md").locator(".diff-line.add")).toContainText(
    "changed",
  );

  // Screenshots for review, in both themes.
  const shots = process.env.RIG_SHOTS;
  if (shots) {
    for (const scheme of ["dark", "light"] as const) {
      await page.emulateMedia({ colorScheme: scheme });
      await page.screenshot({ path: `${shots}/streamE-changes-${scheme}.png` });
    }
    await view.getByRole("button", { name: "Terminal" }).click();
    for (const scheme of ["dark", "light"] as const) {
      await page.emulateMedia({ colorScheme: scheme });
      await page.waitForTimeout(100);
      await page.screenshot({ path: `${shots}/streamE-terminal-${scheme}.png` });
    }
    await page.locator(".sb-row", { has: page.locator(".project-name", { hasText: "demo" }) }).hover();
    await page.getByRole("button", { name: "Settings for demo" }).click();
  await page.getByRole("dialog", { name: "Project settings" }).getByText("Advanced", { exact: true }).click();
  await page.getByRole("button", { name: "Open agent options" }).click();
    for (const scheme of ["dark", "light"] as const) {
      await page.emulateMedia({ colorScheme: scheme });
      await page.screenshot({ path: `${shots}/streamE-dialog-${scheme}.png` });
    }
    await page.keyboard.press("Escape");
  }

  // Back to the terminal: it kept its screen while hidden.
  await page.emulateMedia({ colorScheme: "dark" });
  await view.getByRole("button", { name: "Terminal" }).click();
  await expect(screen(page)).toContainText(shell.done);
});
