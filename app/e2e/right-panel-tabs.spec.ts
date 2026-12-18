// The future tabs are announced without pretending to implement their content.
import { expect, test } from "@playwright/test";
import { createServer, type ViteDevServer } from "vite";

if (process.env.RIG_TEST_CHROMIUM) test.use({ launchOptions: { executablePath: process.env.RIG_TEST_CHROMIUM } });
let server: ViteDevServer;
let base: string;
test.beforeAll(async () => {
  server = await createServer({ root: process.cwd(), server: { port: 0, host: "127.0.0.1" } });
  await server.listen();
  const address = server.httpServer!.address();
  if (!address || typeof address === "string") throw new Error("No fixture server");
  base = `http://127.0.0.1:${address.port}`;
});
test.afterAll(async () => { await server?.close(); });

test("the right panel exposes its available and future tabs", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.setViewportSize({ width: 1200, height: 780 });
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await page.getByRole("button", { name: "Show preview" }).click();
  const preview = page.getByRole("tab", { name: "Preview", exact: true });
  const files = page.getByRole("tab", { name: "Files (coming soon)", exact: true });
  const diffs = page.getByRole("tab", { name: "Changes (coming soon)", exact: true });
  await expect(preview).toHaveAttribute("aria-selected", "true");
  for (const tab of [files, diffs]) {
    await expect(tab).toBeDisabled();
    await expect(tab).toHaveAttribute("title", /coming soon/i);
  }
  await preview.focus();
  await page.keyboard.press("ArrowRight");
  await expect(preview).toHaveAttribute("aria-selected", "true");
  await expect(page.getByText("No app running")).toBeVisible();
  for (const theme of ["light", "dark"]) {
    await page.evaluate((value) => { document.documentElement.dataset.theme = value; }, theme);
    for (const width of [1200, 720]) {
      await page.setViewportSize({ width, height: 780 });
      for (const tab of [preview, files, diffs]) {
        await expect(tab).toBeVisible();
        const box = (await tab.boundingBox())!;
        expect(box.x).toBeGreaterThanOrEqual(0);
        expect(box.x + box.width).toBeLessThanOrEqual(width);
      }
    }
  }
  await page.getByRole("button", { name: "Hide preview" }).click();
  await expect(preview).toBeHidden();
  await page.getByRole("button", { name: "Show preview" }).click();
  await expect(preview).toHaveAttribute("aria-selected", "true");
  await expect(page.getByText("No app running")).toBeVisible();
});
