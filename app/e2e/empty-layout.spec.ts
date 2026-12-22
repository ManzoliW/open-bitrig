import { expect, test, type Locator } from "@playwright/test";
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

async function rect(locator: Locator) {
  await expect(locator).toBeVisible();
  const box = await locator.boundingBox();
  if (!box) throw new Error("Missing layout box");
  return box;
}

test("the welcome is centered and leaves room for the composer in a short window", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.setViewportSize({ width: 1200, height: 780 });
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  const home = page.locator(".home");
  const welcome = page.locator(".home-welcome");
  const form = page.locator(".home-form");
  const center = await rect(home);
  const hero = await rect(welcome);
  expect(Math.abs((hero.y + hero.height / 2) - (center.y + center.height / 2))).toBeLessThan(18);
  expect(Math.abs((hero.x + hero.width / 2) - (center.x + center.width / 2))).toBeLessThan(2);

  await page.setViewportSize({ width: 720, height: 480 });
  let compactHero = await rect(welcome);
  let composer = await rect(form);
  expect(compactHero.y + compactHero.height).toBeLessThanOrEqual(composer.y + 1);
  await page.getByLabel("Describe what you want to build").fill(Array(8).fill("A longer description for a project").join("\n"));
  compactHero = await rect(welcome);
  composer = await rect(form);
  expect(compactHero.y + compactHero.height).toBeLessThanOrEqual(composer.y + 1);
  await expect(page.getByRole("button", { name: "Continue", exact: true })).toBeVisible();
});

test("the three panel empty states are centered in their content area", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.setViewportSize({ width: 1200, height: 780 });
  await page.goto(`${base}/e2e/fixtures/visual.html`);

  for (const viewport of [{ width: 1200, height: 780 }, { width: 720, height: 480 }]) {
    await page.setViewportSize(viewport);
    // A compact window goes back to the chat; its panel opens on request.
    await page.getByRole("button", { name: "Show preview" }).click();
    const panel = await rect(page.locator("#preview-pane"));
    const centers: number[] = [];
    for (const [tab, title] of [["Changes", "No changes yet"], ["Preview", "No app running"], ["Files", "No files yet"], ["Changes", "No changes yet"], ["Preview", "No app running"]]) {
      await page.getByRole("tab", { name: tab, exact: true }).click();
      const content = page.locator('#preview-pane [role="tabpanel"][data-state="active"]');
      const header = content.locator(".panel-empty-header");
      await expect(header).toContainText(title);
      const outer = await rect(content);
      const inner = await rect(header);
      for (const inactive of await page.locator('#preview-pane [role="tabpanel"][data-state="inactive"]').all()) {
        await expect(inactive).toBeHidden();
        expect(await inactive.boundingBox()).toBeNull();
      }
      expect(Math.abs((inner.x + inner.width / 2) - (outer.x + outer.width / 2)), `${tab} horizontal`).toBeLessThan(3);
      expect(Math.abs((inner.y + inner.height / 2) - (outer.y + outer.height / 2)), `${tab} vertical`).toBeLessThan(3);
      // The tab panel alone can be offset by layout or an overlaid header.
      // Compare against the visible side panel, whose top starts below the
      // toolbar, and compare all three states on the same coordinate system.
      expect(Math.abs((inner.y + inner.height / 2) - (panel.y + panel.height / 2)), `${tab} visible panel center`).toBeLessThan(3);
      centers.push(inner.y + inner.height / 2);
      expect(inner.x).toBeGreaterThanOrEqual(outer.x);
      expect(inner.x + inner.width).toBeLessThanOrEqual(outer.x + outer.width);
    }
    expect(Math.max(...centers) - Math.min(...centers)).toBeLessThan(3);
  }
});
