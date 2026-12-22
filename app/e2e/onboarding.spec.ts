// First run: the app opens on Home with the sidebar and the preview closed
// (decision 017). Adding a project from the sidebar, opening a chat for it,
// then this machine's details and pairing a Mac from the status bar.

// Not ./panels: this spec is about the first run, before any panel is open.
import { expect, test } from "@playwright/test";
import { startRigd, testRepo, type Rigd } from "./rigd";
import { connected } from "./panels";

let rigd: Rigd;

test.beforeAll(async () => {
  rigd = await startRigd();
});

test.afterAll(async () => {
  await rigd?.stop();
});

test("a first run starts on Home and reaches a project, a chat and pairing", async ({ page }) => {
  const repo = testRepo(rigd.home);
  await page.goto(`${rigd.base}/#token=${rigd.token}`);

  // Home, with both panels closed.
  await expect(page.getByRole("heading", { name: "What app do you want to build?" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Show sidebar" })).toHaveAttribute("aria-pressed", "false");
  await expect(page.locator(".sidebar")).toBeHidden();

  // The sidebar shows this machine once rigd answers, and adds a project.
  await page.getByRole("button", { name: "Show sidebar" }).click();
  await connected(page);
  await page.getByPlaceholder("Add project").fill(repo);
  await page.getByPlaceholder("Add project").press("Enter");
  await expect(page.locator(".project-name", { hasText: "demo" })).toBeVisible();

  // The project row folds, and its actions have names.
  const sidebar = page.getByRole("complementary");
  const toggle = page.getByRole("button", { name: /^demo, 0 branches/ });
  await expect(toggle).toHaveAttribute("aria-expanded", "true");
  // Its actions show over the right of the row on hover: click the chevron.
  await toggle.click({ position: { x: 12, y: 12 } });
  await expect(toggle).toHaveAttribute("aria-expanded", "false");
  for (const name of ["New chat for demo", "Settings for demo"]) {
    await expect(sidebar.getByRole("button", { name, exact: true })).toHaveCount(1);
  }

  // A chat opens the workspace: its tab, and the status bar.
  await page.locator(".sb-row", { has: page.locator(".project-name", { hasText: "demo" }) }).hover();
  await sidebar.getByRole("button", { name: "New chat for demo", exact: true }).click();
  await expect(page.getByLabel("Choose a project")).toHaveAttribute("data-project-path", repo);
  await page.getByRole("button", { name: "Continue", exact: true }).click();
  await expect(page.locator(".tab.active")).toContainText("Chat · demo");
  await expect(page.locator(".statusbar")).toBeVisible();

  // The status bar opens this machine's details.
  await page.locator(".statusbar").getByText("this machine", { exact: true }).click();
  const details = page.getByRole("dialog", { name: "Node details" });
  await expect(details).toContainText("System");
  await page.keyboard.press("Escape");
  await expect(details).toBeHidden();

  // On a PC with no Mac paired, it offers to pair one; the dialog checks
  // the code before it lets you pair. (A Mac builds for itself.)
  const info = await page.evaluate(() => navigator.platform);
  if (!/^Mac/.test(info)) {
    await page.locator(".statusbar").getByText("Pair a Mac…").click();
    const dialog = page.getByRole("dialog", { name: "Pair a Mac" });
    await expect(dialog).toBeVisible();
    await dialog.getByLabel("Pairing code").fill("rig node add mac-rig.local abcd-efgh-ugzm-hvhf");
    await expect(dialog.getByLabel("Mac address")).toHaveValue("mac-rig.local");
    await expect(dialog.getByLabel("Pairing code")).toHaveValue("ABCD-EFGH-UGZM-HVHF");
    await expect(dialog.getByRole("button", { name: "Pair", exact: true })).toBeEnabled();
    await dialog.getByLabel("Pairing code").fill("ABCD");
    await expect(dialog.getByRole("button", { name: "Pair", exact: true })).toBeDisabled();
    await page.keyboard.press("Escape");
    await expect(dialog).toBeHidden();
  }

  // New chat goes back to Home; removing the project empties the list.
  await page.getByRole("button", { name: "New chat", exact: true }).click();
  await expect(page.getByRole("heading", { name: "What app do you want to build?" })).toBeVisible();
  await page.locator(".sb-row", { has: page.locator(".project-name", { hasText: "demo" }) }).hover();
  await sidebar.getByRole("button", { name: "Settings for demo", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Project settings" });
  await settings.getByRole("button", { name: "Remove from list…" }).click();
  await settings.getByRole("button", { name: "Remove from list", exact: true }).click();
  await expect(page.locator(".project-name", { hasText: "demo" })).toBeHidden();
});

test("an opened sidebar stays open after a reload", async ({ page }) => {
  await page.goto(`${rigd.base}/#token=${rigd.token}`);
  await page.getByRole("button", { name: "Show sidebar" }).click();
  await connected(page);
  await page.reload();
  await expect(page.getByRole("button", { name: "Hide sidebar" })).toHaveAttribute("aria-pressed", "true");
  await connected(page);
});
