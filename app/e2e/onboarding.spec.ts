// First run: the welcome card with its steps, pairing from the UI, and
// adding a project, which hides the card.

import { expect, test } from "@playwright/test";
import { startRigd, testRepo, type Rigd } from "./rigd";

let rigd: Rigd;

test.beforeAll(async () => {
  rigd = await startRigd();
});

test.afterAll(async () => {
  await rigd?.stop();
});

test("the welcome card guides a first run", async ({ page }) => {
  const repo = testRepo(rigd.home);
  await page.goto(`${rigd.base}/#token=${rigd.token}`);

  const welcome = page.getByRole("region", { name: "Welcome to rig" });
  await expect(welcome).toBeVisible();
  const step = (n: number) => welcome.locator(`[data-step="${n}"]`);
  await expect(step(1).getByRole("img", { name: "done" })).toBeVisible();
  await expect(step(1)).toContainText("Connected to");

  // Step 2 on a PC: pair a Mac, or skip it for Android only.
  const info = await page.evaluate(() => navigator.platform);
  if (!/^Mac/.test(info)) {
    await expect(step(2).getByRole("img", { name: "to do" })).toBeVisible();

    // The dialog checks the code before it lets you pair.
    await step(2).getByRole("button", { name: "Pair a Mac…" }).click();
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

    await step(2).getByRole("button", { name: "Android only — skip" }).click();
    await expect(step(2).getByRole("img", { name: "skipped" })).toBeVisible();
  }

  // The status bar opens this machine's details.
  await page.getByText("this machine", { exact: true }).click();
  const details = page.getByRole("dialog", { name: "Node details" });
  await expect(details).toContainText("System");
  await page.keyboard.press("Escape");
  await expect(details).toBeHidden();

  // Adding a project hides the card.
  await page.getByPlaceholder("Add project").fill(repo);
  await page.getByPlaceholder("Add project").press("Enter");
  await expect(page.locator(".project-name", { hasText: "demo" })).toBeVisible();
  await expect(welcome).toBeHidden();

  // The project row folds, and its actions have names.
  const sidebar = page.getByRole("complementary");
  const toggle = page.getByRole("button", { name: /^demo, 0 branches/ });
  await expect(toggle).toHaveAttribute("aria-expanded", "true");
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-expanded", "false");
  for (const name of ["+ Agent", "Build", "Remove"]) {
    await expect(sidebar.getByRole("button", { name, exact: true })).toHaveCount(1);
  }
  await sidebar.getByRole("button", { name: "Remove", exact: true }).click();
  await expect(page.locator(".project-name", { hasText: "demo" })).toBeHidden();
});

test("a dismissed welcome stays dismissed", async ({ page }) => {
  await page.goto(`${rigd.base}/#token=${rigd.token}`);
  const welcome = page.getByRole("region", { name: "Welcome to rig" });
  await welcome.getByRole("button", { name: "Dismiss the welcome" }).click();
  await expect(welcome).toBeHidden();
  await page.reload();
  await expect(page.getByText("this machine", { exact: true })).toBeVisible();
  await expect(welcome).toBeHidden();
});
