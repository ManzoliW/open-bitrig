// The desktop opens chat-first, with the project sidebar and the preview
// closed until the user opens them (decision 017). Specs for the workspace
// start as a returning user who has both open. A test that closes a panel
// keeps it closed across reloads: only a missing setting is filled in.

import { test as base } from "@playwright/test";

export * from "@playwright/test";

export const test = base.extend({
  context: async ({ context }, use) => {
    await context.addInitScript(() => {
      for (const key of ["rig.panel.sidebar", "rig.panel.preview"]) {
        try {
          if (localStorage.getItem(key) === null) localStorage.setItem(key, "open");
        } catch {
          // No storage (about:blank): nothing to open.
        }
      }
    });
    await use(context);
  },
});

/**
 * Waits until rigd has answered: the sidebar shows this machine's name in
 * place of its "This machine" placeholder.
 */
export async function connected(page: import("@playwright/test").Page) {
  const machine = page.locator(".sb-machine");
  await base.expect(machine).toBeVisible();
  await base.expect(machine).not.toHaveText("This machine");
}

/**
 * Opens the workspace around Home: a chat for `project` if no tab is open
 * (the toolbar's run controls, the drawer and the status bar show only then),
 * and the toolbar's Build settings, where the project, folder, scheme,
 * configuration and run target are picked.
 */
export async function workspace(page: import("@playwright/test").Page, project: string) {
  if ((await page.locator(".tab.active").count()) === 0) {
    await page.locator(".sb-row", { has: page.locator(".project-name", { hasText: project }) }).hover();
    await page.getByRole("button", { name: `New chat for ${project}`, exact: true }).click();
    await page.getByRole("button", { name: "Continue" }).click();
    await base.expect(page.locator(".tab.active")).toBeVisible();
  }
  const settings = page.locator("details.tb-configuration");
  if (!(await settings.evaluate((d) => (d as HTMLDetailsElement).open))) {
    await settings.locator("summary").click();
  }
}
