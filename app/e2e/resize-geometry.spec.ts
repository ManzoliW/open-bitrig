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

test("resize cursor stays on the actual edge while hovering and dragging", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.setViewportSize({ width: 1200, height: 780 });
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await page.getByRole("button", { name: "Show sidebar" }).click();
  await page.getByRole("button", { name: "Show preview" }).click();
  for (const side of ["sidebar", "preview"] as const) {
    const splitter = page.getByRole("separator", { name: `Resize the ${side}` });
    const box = (await splitter.boundingBox())!;
    for (const offset of [-7, -4, 0, 4, 7]) {
      const x = box.x + offset, y = box.y + box.height / 2;
      await page.mouse.move(x, y);
      const target = await page.evaluate(({ x, y }) => {
        const element = document.elementFromPoint(x, y)!;
        return [element.getAttribute("aria-label"), getComputedStyle(element).cursor];
      }, { x, y });
      expect(target).toEqual([`Resize the ${side}`, "col-resize"]);
      await expect(page.locator(".workspace")).toHaveAttribute("data-resize-active", "true");
    }
    await page.mouse.move(box.x, box.y + box.height / 2);
    const before = Number(await splitter.getAttribute("aria-valuenow"));
    await page.mouse.down();
    await page.mouse.move(box.x + (side === "sidebar" ? 20 : -20), box.y + box.height / 2, { steps: 5 });
    expect(Number(await splitter.getAttribute("aria-valuenow"))).toBeGreaterThan(before);
    await page.mouse.up();
  }
});

test("command palette stays above both resize edges and releases them when closed", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.setViewportSize({ width: 1200, height: 780 });
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await page.getByRole("button", { name: "Show sidebar" }).click();
  await page.getByRole("button", { name: "Show preview" }).click();
  await page.keyboard.press("ControlOrMeta+k");
  const dialog = page.getByRole("dialog", { name: "Command palette" });
  await expect(dialog).toBeVisible();
  const paletteBox = (await dialog.boundingBox())!;
  for (const side of ["sidebar", "preview"] as const) {
    const splitter = page.getByRole("separator", { name: `Resize the ${side}` });
    const edge = (await splitter.boundingBox())!;
    const x = edge.x, y = paletteBox.y + paletteBox.height / 2;
    const hit = await page.evaluate(({ x, y }) => {
      const element = document.elementFromPoint(x, y);
      return { palette: !!element?.closest(".palette-backdrop"), splitter: !!element?.closest(".splitter") };
    }, { x, y });
    expect(hit, `${side} edge must be beneath the palette layer`).toEqual({ palette: true, splitter: false });
    await page.mouse.move(x, y);
    await expect(page.locator(".workspace")).not.toHaveAttribute("data-resize-active", "true");
  }
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  const splitter = page.getByRole("separator", { name: "Resize the sidebar" });
  const edge = (await splitter.boundingBox())!;
  await page.mouse.move(edge.x, edge.y + edge.height / 2);
  await expect(page.locator(".workspace")).toHaveAttribute("data-resize-active", "true");
});

test("preview tabs match the toggle height and are centered over the panel", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.setViewportSize({ width: 1200, height: 780 });
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await page.getByRole("button", { name: "Show preview" }).click();
  const tabs = (await page.getByRole("tablist", { name: "Right panel views" }).boundingBox())!;
  const toggle = (await page.getByRole("button", { name: "Hide preview" }).boundingBox())!;
  const panel = (await page.locator("#preview-pane").boundingBox())!;
  expect(tabs.height).toBe(toggle.height);
  expect(Math.abs(tabs.x + tabs.width / 2 - (panel.x + panel.width / 2))).toBeLessThanOrEqual(1);
});
