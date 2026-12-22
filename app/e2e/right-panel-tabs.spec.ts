// The right panel exposes keyboard-accessible views at supported sizes.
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

test("the right panel switches between its views", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.setViewportSize({ width: 1200, height: 780 });
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await page.getByRole("button", { name: "Show preview" }).click();
  const preview = page.getByRole("tab", { name: "Preview", exact: true });
  const files = page.getByRole("tab", { name: "Files", exact: true });
  const diffs = page.getByRole("tab", { name: "Changes", exact: true });
  await expect(preview).toHaveAttribute("aria-selected", "true");
  for (const tab of [files, diffs]) {
    await expect(tab).toBeEnabled();
  }
  await preview.focus();
  await page.keyboard.press("ArrowRight");
  await expect(files).toHaveAttribute("aria-selected", "true");
  await expect(page.getByText("Files will appear when this chat has a worktree.")).toBeVisible();
  await page.keyboard.press("ArrowRight");
  await expect(diffs).toHaveAttribute("aria-selected", "true");
  await expect(page.getByText("Start a conversation to create its worktree and see changes.")).toBeVisible();
  await preview.click();
  await expect(page.getByText("No app running")).toBeVisible();
  for (const theme of ["light", "dark"]) {
    await page.evaluate((value) => { document.documentElement.dataset.theme = value; }, theme);
    for (const width of [1200, 720]) {
      await page.setViewportSize({ width, height: 780 });
      // The tabs show in both layouts, so wait for the resize to land: a slow
      // machine can otherwise skip the wide step and keep the panel open.
      await expect(page.locator(".workspace")).toHaveAttribute("data-workspace-mode", width === 720 ? "compact" : "wide");
      // A compact window goes back to the chat; its panel opens on request.
      if (width === 720) await page.getByRole("button", { name: "Show preview" }).click();
      for (const tab of [preview, files, diffs]) {
        await expect(tab).toBeVisible();
        const box = (await tab.boundingBox())!;
        expect(box.x).toBeGreaterThanOrEqual(0);
        expect(box.x + box.width).toBeLessThanOrEqual(width);
      }
    }
  }
  await page.setViewportSize({ width: 1200, height: 780 });
  await page.getByRole("button", { name: "Hide preview" }).click();
  await expect(preview).toBeHidden();
  await page.getByRole("button", { name: "Show preview" }).click();
  await expect(preview).toHaveAttribute("aria-selected", "true");
  await expect(page.getByText("No app running")).toBeVisible();
});
