import { chooseProject } from "./project-picker";
import { expect, test } from "@playwright/test";
import { createServer } from "vite";

test("Escape closes pairing after a tooltip loses focus", async ({ page }) => {
  const server = await createServer({ root: process.cwd(), server: { port: 0, host: "127.0.0.1" } });
  await server.listen();
  try {
    const address = server.httpServer!.address();
    if (!address || typeof address === "string") throw new Error("No fixture server");
    await page.goto(`http://127.0.0.1:${address.port}/e2e/fixtures/visual.html?fixtureOs=windows`);
    await chooseProject(page, "/fixture/open-bitrig");
    await page.getByRole("button", { name: "Continue" }).click();
    await page.addStyleTag({ content: '[data-slot="tooltip-content"][data-state="closed"] { animation-duration: 2s !important; }' });

    for (const field of ["Mac address", "Pairing code"]) {
      await page.getByText("Pair a Mac…", { exact: true }).click();
      const dialog = page.getByRole("dialog", { name: "Pair a Mac" });
      await expect(dialog).toBeVisible();
      await dialog.getByRole("button", { name: "Close", exact: true }).focus();
      await expect(dialog.getByRole("tooltip")).toHaveText("Close");
      await dialog.getByLabel(field).fill("test");
      await page.keyboard.press("Escape");
      await expect(dialog).toBeHidden({ timeout: 1000 });
    }
  } finally {
    await server.close();
  }
});
