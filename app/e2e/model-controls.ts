import type { Locator, Page } from "@playwright/test";

export async function chooseModel(page: Page, scope: Page | Locator, name: string) {
  await scope.getByRole("button", { name: "Model", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Choose a model" });
  await dialog.getByRole("combobox", { name: "Choose a model" }).fill(name);
  await dialog.getByRole("option", { name: new RegExp(name) }).first().click();
}

export async function chooseMode(page: Page, scope: Page | Locator, mode: "Plan" | "Build") {
  await scope.getByRole("button", { name: "Conversation mode" }).click();
  await page.getByRole("dialog", { name: "Choose conversation mode" }).getByRole("button", { name: new RegExp(`^${mode}`) }).click();
}

export async function chooseEffort(page: Page, scope: Page | Locator, step: number) {
  await scope.getByRole("button", { name: "Reasoning effort" }).click();
  const dialog = page.getByRole("dialog", { name: "Choose reasoning effort" });
  await dialog.getByRole("slider", { name: "Reasoning effort level" }).fill(String(step));
  await page.keyboard.press("Escape");
}
