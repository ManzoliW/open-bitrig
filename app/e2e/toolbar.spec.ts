// The toolbar (project picker, selection kept per project, Build wired to
// rigd, Stop) and the command palette (Ctrl+K, filter, keys, commands) and
// the shortcuts, including the terminal leaving its keys alone.

import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test, type Page, connected, workspace } from "./panels";
import { startRigd, testRepo, type Rigd } from "./rigd";

let rigd: Rigd;
let demo: string;
let other: string;

test.beforeAll(async () => {
  rigd = await startRigd();
  demo = testRepo(rigd.home);
  other = secondRepo(rigd.home);
});

test.afterAll(async () => {
  await rigd?.stop();
});

function secondRepo(home: string): string {
  const dir = join(home, "repos", "other");
  mkdirSync(dir, { recursive: true });
  const git = (...args: string[]) =>
    execFileSync("git", ["-C", dir, "-c", "user.name=rig e2e", "-c", "user.email=e2e@example.invalid", ...args]);
  git("init", "-q");
  writeFileSync(join(dir, "README.md"), "other\n");
  git("add", ".");
  git("commit", "-q", "-m", "init");
  return dir;
}

/** Opens the UI with both projects listed (each test can run alone). */
async function open(page: Page) {
  await page.goto(`${rigd.base}/#token=${rigd.token}`);
  await connected(page);
  for (const [path, name] of [
    [demo, "demo"],
    [other, "other"],
  ]) {
    const listed = page.locator(".project-name", { hasText: name });
    if ((await listed.count()) === 0) {
      await page.getByPlaceholder("Add project").fill(path);
      await page.getByPlaceholder("Add project").press("Enter");
    }
    await expect(listed).toBeVisible();
  }
}

const toolbar = (page: Page) => page.locator("header.toolbar");

const mod = process.platform === "darwin" ? "Meta" : "Control";

test("the toolbar picks, remembers and starts", async ({ page }) => {
  await open(page);
  await workspace(page, "demo");
  const project = page.getByRole("combobox", { name: "Project" });
  await expect(project).toBeEnabled();
  await expect(project.locator("option")).toHaveText(["demo", "other"]);

  // Each project keeps its own folder and configuration, across reloads.
  await project.selectOption({ label: "other" });
  await page.getByLabel("Folder").fill("ios/App");
  await page.getByLabel("Folder").press("Enter");
  await page.getByRole("combobox", { name: "Configuration" }).selectOption("Release");
  await project.selectOption({ label: "demo" });
  await expect(page.getByLabel("Folder")).toHaveValue("");
  await expect(page.getByRole("combobox", { name: "Configuration" })).toHaveValue("Debug");

  await project.selectOption({ label: "other" });
  await page.reload();
  await connected(page);
  await workspace(page, "other");
  await expect(project).toHaveValue(other);
  await expect(page.getByLabel("Folder")).toHaveValue("ios/App");
  await expect(page.getByRole("combobox", { name: "Configuration" })).toHaveValue("Release");

  // Nothing runs, so there is nothing to stop.
  await expect(toolbar(page).getByRole("button", { name: "Stop" })).toBeDisabled();

  // Build reaches rigd, which has no Mac paired here. On a Mac with Xcode it
  // would build itself, but there is no such folder.
  const answer = /build\.start: .*(no node is paired|is not a folder)/;
  const notice = page.locator("[data-sonner-toast]").filter({ hasText: answer });
  const dismissNotice = async () => {
    await expect(notice.getByRole("alert")).toContainText(answer);
    await notice.hover();
    await notice.locator("[data-close-button]").click();
    await expect(notice.getByRole("alert")).toHaveCount(0);
  };
  await toolbar(page).getByRole("button", { name: "Build", exact: true }).click();
  await dismissNotice();

  // The build shortcut uses Shift+B because B toggles the sidebar.
  await page.locator("body").press(`${mod}+Shift+b`);
  await dismissNotice();
});

test("the command palette", async ({ page }) => {
  await open(page);
  await workspace(page, "demo");

  // Opens with Ctrl+K, closes with Esc and gives focus back.
  const opener = page.getByRole("button", { name: "Open palette" });
  await opener.focus();
  await page.keyboard.press(`${mod}+k`);
  const dialog = page.getByRole("dialog", { name: "Command palette" });
  await expect(dialog).toBeVisible();
  const input = dialog.getByRole("combobox");
  await expect(input).toBeFocused();
  await expect(dialog.getByRole("listbox")).toBeVisible();
  await page.keyboard.press("Tab");
  await expect(input).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(dialog).toBeHidden();
  await expect(opener).toBeFocused();

  // Fuzzy filter and Enter: switch project (a new page starts on the first, demo).
  await page.keyboard.press(`${mod}+k`);
  await input.fill("swother");
  const options = dialog.getByRole("option");
  await expect(options).toHaveCount(1);
  await expect(options.first()).toHaveText(/Switch to project other/);
  await expect(options.first()).toHaveAttribute("aria-selected", "true");
  await page.keyboard.press("Enter");
  await expect(dialog).toBeHidden();
  await expect(page.getByRole("combobox", { name: "Project" })).toHaveValue(/other$/);

  // Arrow keys move the selection and wrap.
  await page.keyboard.press(`${mod}+k`);
  const count = await options.count();
  expect(count).toBeGreaterThan(2);
  await page.keyboard.press("ArrowDown");
  await expect(options.nth(1)).toHaveAttribute("aria-selected", "true");
  await page.keyboard.press("ArrowUp");
  await page.keyboard.press("ArrowUp");
  await expect(options.nth(count - 1)).toHaveAttribute("aria-selected", "true");
  await page.keyboard.press("Escape");

  // Toggle theme, kept across reloads.
  const html = page.locator("html");
  const before = (await html.getAttribute("data-theme")) ?? "";
  await page.keyboard.press(`${mod}+k`);
  await input.fill("toggle theme");
  await page.keyboard.press("Enter");
  await expect(html).toHaveAttribute("data-theme", /^(light|dark)$/);
  const after = await html.getAttribute("data-theme");
  expect(after).not.toBe(before);
  await page.reload();
  await expect(html).toHaveAttribute("data-theme", after!);
  await connected(page);
  await workspace(page, "demo");
  // The theme is applied before the workspace (and its shortcuts) loads.
  await expect(opener).toBeVisible();

  // Add project focuses the sidebar's input.
  await page.keyboard.press(`${mod}+k`);
  await input.fill("add project");
  await page.keyboard.press("Enter");
  await expect(page.getByPlaceholder("Add project")).toBeFocused();

  // No match says so.
  await page.keyboard.press(`${mod}+k`);
  await input.fill("zzzzqqq");
  await expect(dialog.getByText("No matching commands")).toBeVisible();
  await page.mouse.click(5, 300);
  await expect(dialog).toBeHidden();
});

const shell =
  process.platform === "win32"
    ? { cmd: "cmd", args: "/Q /K prompt $G" }
    : { cmd: "sh", args: "" };

test("terminal keys remain usable alongside workspace shortcuts", async ({ page }) => {
  await open(page);
  const section = page.locator(".project", { has: page.locator(".project-name", { hasText: "demo" }) });
  await section.locator(".sb-row").hover();
  await section.getByRole("button", { name: "Settings for demo" }).click();
  await page.getByRole("dialog", { name: "Project settings" }).getByText("Advanced", { exact: true }).click();
  await page.getByRole("button", { name: "Open agent options" }).click();
  await page.getByLabel("Command").fill(shell.cmd);
  await page.getByLabel("Arguments").fill(shell.args);
  await page.getByRole("button", { name: "Start agent" }).click();
  await expect(page.locator(".tab.active")).toContainText(`${shell.cmd} · rig/${shell.cmd}-1`);
  await page.locator(".agent-terminal:visible").click();

  await page.keyboard.press(`${mod}+b`);
  await expect(page.getByRole("alert")).toHaveCount(0);
  if (process.platform === "darwin") {
    await expect(page.getByRole("button", { name: "Show sidebar" })).toBeVisible();
    // Ctrl+B remains terminal input even when Cmd+B toggles the sidebar.
    await page.keyboard.press("Control+b");
    await expect(page.getByRole("button", { name: "Show sidebar" })).toBeVisible();
  }

  await page.keyboard.press(`${mod}+k`);
  const dialog = page.getByRole("dialog", { name: "Command palette" });
  await expect(dialog).toBeVisible();
  await dialog.getByRole("combobox").fill("close tab");
  await page.keyboard.press("Enter");
  await expect(page.locator(".tab")).toHaveCount(0);

  // ...and the palette opens it again.
  await page.keyboard.press(`${mod}+k`);
  await dialog.getByRole("combobox").fill(`open agent ${shell.cmd}`);
  await page.keyboard.press("Enter");
  await expect(page.locator(".tab.active")).toContainText(`rig/${shell.cmd}-1`);
});
