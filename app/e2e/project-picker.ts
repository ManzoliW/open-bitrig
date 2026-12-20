import type { Page } from "@playwright/test";

export async function chooseProject(page: Page, path: string) {
  await page.getByRole("button", { name: "Choose a project" }).click();
  const dialog = page.getByRole("dialog", { name: "Choose a project" });
  const options = dialog.getByRole("button");
  for (let index = 0; index < await options.count(); index++) {
    const option = options.nth(index);
    if (await option.getAttribute("data-project-path") === path) { await option.click(); return; }
  }
  throw new Error(`Project not offered: ${path}`);
}
