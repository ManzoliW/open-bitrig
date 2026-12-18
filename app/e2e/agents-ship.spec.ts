// Shipping an agent's work: a shell agent writes a file, the Changes view
// commits it and merges it into the main checkout; a second agent is
// discarded after the confirm step.

import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test, type Page } from "./panels";
import { startRigd, testRepo, type Rigd } from "./rigd";

let rigd: Rigd;
let repo: string;

const git = (...args: string[]) =>
  execFileSync("git", ["-C", repo, ...args], { encoding: "utf8" }).trim();

test.beforeAll(async () => {
  rigd = await startRigd();
  repo = testRepo(rigd.home);
  // `agent.commit` and `agent.merge` use the user's identity; give the
  // test repository one so the spec does not depend on the machine's.
  git("config", "user.name", "rig e2e");
  git("config", "user.email", "e2e@example.invalid");
  git("config", "commit.gpgsign", "false");
});

test.afterAll(async () => {
  await rigd?.stop();
});

test.describe.configure({ mode: "serial" });

const win = process.platform === "win32";
const shell = win
  ? {
      cmd: "cmd",
      args: "/Q /K prompt $G",
      edit: (file: string) => `echo shipped> ${file} & echo done-%OS%`,
      done: "done-Windows_NT",
    }
  : {
      cmd: "sh",
      args: "",
      edit: (file: string) => `echo shipped > ${file}; echo done-$((6*7))`,
      done: "done-42",
    };

const screen = (page: Page) => page.locator(".agent-terminal:visible .xterm-rows");

/** Starts a shell agent, has it write `file`, and shows its Changes. */
async function agentWrites(page: Page, file: string) {
  await page.locator(".sb-row", { has: page.locator(".project-name", { hasText: "demo" }) }).hover();
  await page.getByRole("button", { name: "Settings for demo" }).click();
  await page.getByRole("dialog", { name: "Project settings" }).getByText("Advanced", { exact: true }).click();
  await page.getByRole("button", { name: "Open agent options" }).click();
  const dialog = page.getByRole("dialog", { name: "New agent" });
  await expect(dialog).toBeVisible();
  await dialog.getByLabel("Command").fill(shell.cmd);
  await dialog.getByLabel("Arguments").fill(shell.args);
  await dialog.getByRole("button", { name: "Start agent" }).click();
  await expect(dialog).toBeHidden({ timeout: 20_000 });

  await page.locator(".agent-terminal:visible").click();
  await page.keyboard.type(shell.edit(file) + "\n");
  await expect(screen(page)).toContainText(shell.done, { timeout: 15_000 });

  const view = page.locator(".agent-view:visible");
  await view.getByRole("button", { name: "Changes" }).click();
  await expect(
    view.getByRole("list", { name: "Changed files" }).getByRole("button", { name: file }),
  ).toBeVisible({ timeout: 15_000 });
  return view;
}

test("commit an agent's work and merge it into the main checkout", async ({ page }) => {
  await page.setViewportSize({ width: 1200, height: 780 });
  await page.goto(`${rigd.base}/#token=${rigd.token}`);
  await page.getByPlaceholder("Add project").fill(repo);
  await page.getByPlaceholder("Add project").press("Enter");
  await expect(page.locator(".project-name", { hasText: "demo" })).toBeVisible();

  const view = await agentWrites(page, "shipped.txt");
  const into = git("branch", "--show-current");
  const merge = view.getByRole("button", { name: `Merge into ${into}` });
  // Nothing committed yet: merging waits for a commit.
  await expect(merge).toBeDisabled({ timeout: 15_000 });

  const message = view.getByLabel("Commit message");
  await expect(view.getByRole("button", { name: "Commit" })).toBeDisabled();
  await message.fill("Add shipped.txt");
  await message.press("Control+Enter");
  const result = view.getByRole("status");
  await expect(result).toContainText("Committed", { timeout: 20_000 });
  await expect(message).toHaveValue("");

  const shots = process.env.RIG_SHOTS;
  if (shots) await page.screenshot({ path: `${shots}/streamB-committed.png` });

  await expect(merge).toBeEnabled({ timeout: 15_000 });
  await merge.click();
  await expect(result).toContainText(`Fast-forwarded ${into}`, { timeout: 20_000 });
  if (shots) {
    for (const scheme of ["dark", "light"] as const) {
      await page.emulateMedia({ colorScheme: scheme });
      await page.screenshot({ path: `${shots}/streamB-merged-${scheme}.png` });
    }
    await page.emulateMedia({ colorScheme: "dark" });
  }

  // The work is in the main checkout, committed.
  expect(existsSync(join(repo, "shipped.txt"))).toBe(true);
  expect(readFileSync(join(repo, "shipped.txt"), "utf8")).toContain("shipped");
  expect(git("log", "-1", "--format=%s")).toBe("Add shipped.txt");
  expect(git("status", "--porcelain")).toBe("");
  // Merged: nothing left to merge.
  await expect(merge).toBeDisabled();
});

test("discard an agent after confirming", async ({ page }) => {
  await page.setViewportSize({ width: 1200, height: 780 });
  await page.goto(`${rigd.base}/#token=${rigd.token}`);
  await expect(page.locator(".project-name", { hasText: "demo" })).toBeVisible();

  const view = await agentWrites(page, "throwaway.txt");
  const branch = (await view.locator(".agent-bar-info").textContent())?.split(" · ")[0] ?? "";
  expect(branch).toMatch(/^rig\//);
  const worktree = await view.locator(".agent-bar-info").getAttribute("title");
  expect(worktree && existsSync(worktree)).toBe(true);

  await view.getByRole("button", { name: "Discard…" }).click();
  const confirm = page.getByRole("dialog", { name: "Discard agent" });
  await expect(confirm).toBeVisible();
  await expect(confirm).toContainText(`Discard ${branch}?`);
  // Cancel first: nothing happens.
  await confirm.getByRole("button", { name: "Cancel" }).click();
  await expect(confirm).toBeHidden();
  expect(git("branch", "--list", branch)).not.toBe("");

  await view.getByRole("button", { name: "Discard…" }).click();
  if (process.env.RIG_SHOTS) {
    await page.screenshot({ path: `${process.env.RIG_SHOTS}/streamB-discard.png` });
  }
  // The shell is still running, so the confirm step stops it too.
  await confirm.getByRole("button", { name: "Stop and discard" }).click();

  // The tab closes and the branch and worktree are gone.
  await expect(page.locator(".agent-view")).toHaveCount(0, { timeout: 20_000 });
  await expect(page.locator(".agent-branch", { hasText: branch })).toHaveCount(0);
  expect(git("branch", "--list", branch)).toBe("");
  expect(existsSync(worktree!)).toBe(false);
  expect(existsSync(join(repo, "throwaway.txt"))).toBe(false);
});
