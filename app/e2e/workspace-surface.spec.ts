// Exercise the inset workspace with each side panel and after opening a chat.
import { expect, test, type Page } from "@playwright/test";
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

test("resize highlight continues across the header and surface seam", async ({ page }) => {
  await page.setViewportSize({ width: 1100, height: 700 });
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await expect(page.getByRole("heading", { name: "What app do you want to build?" })).toBeVisible({ timeout: 30_000 });
  await page.getByRole("button", { name: "Show sidebar" }).click();
  await page.getByRole("button", { name: "Show preview" }).click();
  for (const theme of ["light", "dark"]) {
    await page.evaluate(value => { document.documentElement.dataset.theme = value; }, theme);
    for (const [name, side] of [["Resize the sidebar", "left"], ["Resize the preview", "right"]] as const) {
      const main = (await page.locator("main.main").boundingBox())!;
      const x = side === "left" ? main.x : main.x + main.width - 1;
      const seam = main.y;
      await page.mouse.move(main.x + main.width / 2, seam + 100);
      const baseline = await page.screenshot();
      const borderContrast = await page.evaluate(async ({ image, x, seam, side }) => {
        const img = new Image(); img.src = `data:image/png;base64,${image}`; await img.decode();
        const canvas = document.createElement("canvas"); canvas.width = img.width; canvas.height = img.height;
        const ctx = canvas.getContext("2d")!; ctx.drawImage(img, 0, 0);
        const pixel = (px: number) => [...ctx.getImageData(Math.round(px), Math.round(seam - 4), 1, 1).data].slice(0, 3);
        const inside = pixel(x + (side === "left" ? 6 : -6));
        return [-1, 0, 1].map(offset => pixel(x + offset).reduce((sum, channel, i) => sum + Math.abs(channel - inside[i]), 0));
      }, { image: baseline.toString("base64"), x, seam, side });
      // A visible border exists on the toolbar even before a hover.
      expect(Math.max(...borderContrast), `${theme} ${side} static contrast=${borderContrast}`).toBeGreaterThan(10);
      await page.mouse.move(x, seam + 2);
      expect(await page.evaluate(({ x, y }) => document.elementFromPoint(x, y)?.getAttribute("aria-label"), { x, y: seam + 2 })).toBe(name);
      const hovered = await page.screenshot();
      const differences = await page.evaluate(async ({ a, b, x, seam }) => {
        const samples = async (data: string) => {
          const img = new Image(); img.src = `data:image/png;base64,${data}`; await img.decode();
          const canvas = document.createElement("canvas"); canvas.width = img.width; canvas.height = img.height;
          const ctx = canvas.getContext("2d")!; ctx.drawImage(img, 0, 0);
          return [[x - 1, seam - 4, 3], [x - 1, seam + 4, 3], [x - 6, seam + 4, 1], [x + 6, seam + 4, 1]]
            .map(([px, py, width]) => [...ctx.getImageData(Math.round(px), Math.round(py), width, 1).data]);
        };
        const first = await samples(a), second = await samples(b);
        return first.map((pixel, n) => pixel.reduce((sum, channel, i) => sum + Math.abs(channel - second[n][i]), 0));
      }, { a: baseline.toString("base64"), b: hovered.toString("base64"), x, seam });
      // Hovering right at the seam illuminates both sections of the same edge.
      expect(differences[0], `${theme} ${side} seam=${seam} x=${x} deltas=${differences}`).toBeGreaterThan(5);
      expect(differences[1], `${theme} ${side} seam=${seam} x=${x} deltas=${differences}`).toBeGreaterThan(5);
      expect(differences[2], `${theme} ${side} extra line outside`).toBe(0);
      expect(differences[3], `${theme} ${side} extra line inside`).toBe(0);
      // The straight edge above the seam is also a resize target.
      const headerY = seam - 20;
      await page.mouse.move(x, headerY);
      expect(await page.evaluate(({ x, y }) => document.elementFromPoint(x, y)?.getAttribute("aria-label"), { x, y: headerY })).toBe(name);
      const divider = page.getByRole("separator", { name });
      const before = Number(await divider.getAttribute("aria-valuenow"));
      const change = side === "left" ? 12 : -12;
      await page.mouse.down();
      await page.mouse.move(x + change, headerY);
      await page.mouse.up();
      await expect(divider).toHaveAttribute("aria-valuenow", String(before + 12));
      // Restore size so the other border's target stays at its expected place.
      await divider.focus();
      await page.keyboard.press(side === "left" ? "ArrowLeft" : "ArrowRight");
      await expect(divider).toHaveAttribute("aria-valuenow", String(before));
      await divider.blur();
    }
  }
  await page.getByRole("button", { name: "Hide preview" }).click();
  await page.getByRole("button", { name: "Hide sidebar" }).click();
  await expect(page.getByRole("button", { name: "Show sidebar" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Show preview" })).toBeVisible();
});

async function expectSurface(page: Page) {
  const main = page.locator("main.main");
  await expect(main).toBeVisible();
  const radius = await main.evaluate((element) => {
    const style = getComputedStyle(element);
    return [parseFloat(style.borderBottomLeftRadius), parseFloat(style.borderBottomRightRadius)];
  });
  expect(radius[0]).toBeGreaterThan(0);
  expect(radius[1]).toBeGreaterThan(0);
  for (const selector of [".sidebar", ".preview"]) {
    const panel = page.locator(selector);
    if (!(await panel.isVisible())) continue;
    // The panel content retains its full width while its parent clips the
    // animated opening; measure the actual visible pane rather than overflow.
    const wrapper = panel.locator("xpath=ancestor::*[contains(concat(' ', normalize-space(@class), ' '), ' workspace-side-panel ')]");
    if (await wrapper.getAttribute("aria-hidden") === "true") continue;
    await expect.poll(async () => {
      const outer = await wrapper.boundingBox();
      const inner = await panel.boundingBox();
      return outer && inner ? Math.abs(outer.width - inner.width) : Infinity;
    }).toBeLessThan(1);
    const bounds = (await wrapper.boundingBox())!;
    const surface = (await main.boundingBox())!;
    // Side panels stay outside the central surface and do not cover its controls.
    expect(bounds.x + bounds.width <= surface.x || bounds.x >= surface.x + surface.width).toBeTruthy();
  }
}

test("rounded central surface remains usable with both panels open and closed", async ({ page }) => {
  await page.setViewportSize({ width: 1100, height: 700 });
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await expect(page.getByRole("heading", { name: "What app do you want to build?" })).toBeVisible({ timeout: 30_000 });
  await expectSurface(page);
  await page.getByRole("button", { name: "Show sidebar" }).click();
  await page.getByRole("button", { name: "Show preview" }).click();
  await expect(page.getByText("No app running")).toBeVisible();
  await expectSurface(page);
  // The visible resize guide and pointer target coincide with the central
  // surface border on both sides, including when hovered in either theme.
  for (const theme of ["dark", "light"]) {
    await page.evaluate((value) => { document.documentElement.dataset.theme = value; }, theme);
    await expectSurface(page);
    for (const [name, side] of [["Resize the sidebar", "left"], ["Resize the preview", "right"]] as const) {
      const divider = page.getByRole("separator", { name });
      await expect.poll(async () => {
        const main = (await page.locator("main.main").boundingBox())!;
        const rect = (await divider.boundingBox())!;
        const border = side === "left" ? main.x : main.x + main.width;
        return Math.abs(rect.x + rect.width / 2 - border);
      }).toBeLessThan(1);
      const rect = (await divider.boundingBox())!;
      const main = (await page.locator("main.main").boundingBox())!;
      expect(rect.y + rect.height).toBeLessThanOrEqual(main.y + main.height);
      const x = side === "left" ? main.x : main.x + main.width - 0.5;
      const y = rect.y + 60;
      await page.mouse.move(x, y);
      expect(await page.evaluate(({ x, y }) => document.elementFromPoint(x, y)?.getAttribute("aria-label"), { x, y })).toBe(name);
      await expect(divider).toHaveCSS("cursor", "col-resize");
      const light = () => divider.evaluate(el => ({
        y: parseFloat(el.style.getPropertyValue("--resize-y")),
        active: el.parentElement?.parentElement?.hasAttribute("data-resize-active"),
        background: getComputedStyle(el.parentElement!.parentElement!, "::after").backgroundImage,
      }));
      await expect.poll(async () => (await light()).active).toBe(true);
      expect((await light()).y).toBeCloseTo(60, 0);
      expect((await light()).background).toContain("radial-gradient");
      const upper = await page.screenshot();
      await page.mouse.move(x, y + 180);
      expect((await light()).y).toBeCloseTo(240, 0);
      const lower = await page.screenshot();
      // Verify rendered pixels at the original hover point change when the
      // light moves away, not just that an internal coordinate was updated.
      const delta = await page.evaluate(async ({ a, b, x, y }) => {
        const pixels = async (data: string) => {
          const img = new Image(); img.src = `data:image/png;base64,${data}`; await img.decode();
          const canvas = document.createElement("canvas"); canvas.width = img.width; canvas.height = img.height;
          const ctx = canvas.getContext("2d")!; ctx.drawImage(img, 0, 0);
          return [...ctx.getImageData(Math.round(x) - 1, Math.round(y), 3, 1).data];
        };
        const first = await pixels(a), second = await pixels(b);
        return first.reduce((total, value, i) => total + Math.abs(value - second[i]), 0);
      }, { a: upper.toString("base64"), b: lower.toString("base64"), x, y });
      expect(delta).toBeGreaterThan(5);
      await page.mouse.move(main.x + main.width / 2, y);
      await expect.poll(async () => (await light()).active).toBe(false);
      // Switch to keyboard navigation so :focus-visible is evaluated as it
      // is for someone reaching the separator with Tab.
      await page.keyboard.press("Tab");
      await divider.focus();
      await expect(divider).toBeFocused();
      await expect(divider).toBeFocused();
      expect((await light()).background).not.toContain("radial-gradient");
      await divider.blur();
    }
  }
  const splitter = page.getByRole("separator", { name: "Resize the sidebar" });
  const sidebarBefore = Number(await splitter.getAttribute("aria-valuenow"));
  await splitter.focus();
  await page.keyboard.press("ArrowRight");
  await expect(splitter).toHaveAttribute("aria-valuenow", String(sidebarBefore + 12));
  const rect = (await splitter.boundingBox())!;
  await page.mouse.move(rect.x, rect.y + 30);
  await page.mouse.down();
  await expect(splitter).toHaveAttribute("data-dragging", "true");
  await page.mouse.move(rect.x + 35, rect.y + 30);
  await page.mouse.up();
  await expect(splitter).not.toHaveAttribute("data-dragging", "true");
  await expect(splitter).toHaveAttribute("aria-valuenow", String(sidebarBefore + 47));
  await expectSurface(page);
  const previewSplitter = page.getByRole("separator", { name: "Resize the preview" });
  const previewBefore = Number(await previewSplitter.getAttribute("aria-valuenow"));
  await previewSplitter.focus();
  await page.keyboard.press("ArrowLeft");
  await expect(previewSplitter).toHaveAttribute("aria-valuenow", String(previewBefore + 12));
  const previewRect = (await previewSplitter.boundingBox())!;
  await page.mouse.move(previewRect.x, previewRect.y + 30);
  await page.mouse.down();
  await expect(previewSplitter).toHaveAttribute("data-dragging", "true");
  await page.mouse.move(previewRect.x - 35, previewRect.y + 30);
  await page.mouse.up();
  await expect(previewSplitter).not.toHaveAttribute("data-dragging", "true");
  await expect(previewSplitter).toHaveAttribute("aria-valuenow", String(previewBefore + 47));
  await expectSurface(page);
  await page.getByLabel("Choose a project").selectOption("/fixture/open-bitrig");
  await page.getByRole("button", { name: "Continue" }).click();
  await expectSurface(page);
  await page.getByRole("button", { name: "Hide sidebar" }).click();
  await page.getByRole("button", { name: "Hide preview" }).click();
  await expectSurface(page);
  await expect(page.getByRole("button", { name: "Show sidebar" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Show preview" })).toBeVisible();
});

test("rapid toggles settle correctly and reduced motion opens panels immediately", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "no-preference" });
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await expect(page.getByRole("heading", { name: "What app do you want to build?" })).toBeVisible({ timeout: 30_000 });
  const preview = page.locator(".preview");
  await page.getByRole("button", { name: "Show preview" }).click();
  await expect(preview).toBeVisible();
  const wrapper = preview.locator("xpath=ancestor::*[contains(concat(' ', normalize-space(@class), ' '), ' workspace-side-panel ')]");
  await expect.poll(async () => (await wrapper.boundingBox())?.width).toBeGreaterThan(200);
  await page.getByRole("button", { name: "Hide preview" }).click();
  await expect(wrapper).toHaveAttribute("inert", "");
  await page.getByRole("button", { name: "Show preview" }).click();
  await page.getByRole("button", { name: "Hide preview" }).click();
  await expect(preview).toBeHidden();
  await expect(preview).toHaveCount(1);
  await expect.poll(async () => parseFloat(await page.locator(".workspace").evaluate(el => getComputedStyle(el).getPropertyValue("--preview-width")))).toBe(0);
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.reload();
  await page.getByRole("button", { name: "Show preview" }).click();
  await expect.poll(async () => (await wrapper.boundingBox())?.width).toBeGreaterThan(200);
  await page.getByRole("button", { name: "Hide preview" }).click();
  await expect(preview).toBeHidden();
});

test("panel controls remain reachable at a narrow desktop width", async ({ page }) => {
  await page.setViewportSize({ width: 720, height: 700 });
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await expect(page.getByRole("heading", { name: "What app do you want to build?" })).toBeVisible({ timeout: 30_000 });
  await page.getByRole("button", { name: "Show sidebar" }).click();
  await page.getByRole("button", { name: "Show preview" }).click();
  await expectSurface(page);
  await expect(page.getByRole("separator", { name: "Resize the sidebar" })).toBeVisible();
  await expect(page.getByRole("separator", { name: "Resize the preview" })).toBeVisible();
  await page.getByLabel("Choose a project").selectOption("/fixture/open-bitrig");
  await page.getByRole("button", { name: "Continue" }).click();
  await expectSurface(page);
  await page.getByRole("button", { name: "Hide preview" }).click();
  await page.getByRole("button", { name: "Hide sidebar" }).click();
  await expect(page.getByLabel("Agent chat")).toBeVisible();
});
