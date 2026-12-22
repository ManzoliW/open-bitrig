import { chooseProject } from "./project-picker";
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

test("title and quiet toolbar controls stay clear in each panel state", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.setViewportSize({ width: 1200, height: 780 });
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await expect(page.locator(".toolbar-title")).toHaveText("New chat");
  for (const mac of [false, true]) {
    await page.evaluate(value => document.documentElement.classList.toggle("macos-window", value), mac);
    for (const sidebar of [false, true]) for (const preview of [false, true]) {
      for (const [label, open] of [["sidebar", sidebar], ["preview", preview]] as const) {
        const button = page.getByRole("button", { name: `${open ? "Show" : "Hide"} ${label}` });
        if (await button.isVisible()) await button.click();
      }
      // The browser fixture cannot render Tauri's native controls spacer.
      await page.evaluate(value => {
        const bar = document.querySelector(".toolbar")!;
        bar.querySelector(".test-window-controls")?.remove();
        if (value) {
          const spacer = document.createElement("span");
          spacer.className = "window-controls-space test-window-controls";
          bar.prepend(spacer);
        }
      }, mac);
      const gap = await page.evaluate(() => {
        const title = document.querySelector(".toolbar-title")!;
        const range = document.createRange(); range.selectNodeContents(title);
        const workspace = document.querySelector<HTMLElement>(".workspace")!;
        const edge = workspace.getBoundingClientRect().left + parseFloat(getComputedStyle(workspace, "::after").left);
        return range.getBoundingClientRect().left - edge;
      });
      expect(gap, `mac=${mac} sidebar=${sidebar} preview=${preview}`).toBeGreaterThanOrEqual(15);
      await page.mouse.move(500, 500);
      for (const selector of [".sidebar-toggle", ".preview-toggle"]) {
        const button = page.locator(selector);
        const idle = await button.evaluate(el => {
          const style = getComputedStyle(el);
          return { background: style.backgroundColor, border: style.borderTopColor };
        });
        expect(idle.background).toBe("rgba(0, 0, 0, 0)");
        expect(idle.border).toBe("rgba(0, 0, 0, 0)");
        await button.hover();
        const hover = await button.evaluate(el => getComputedStyle(el).backgroundColor);
        expect(hover).not.toBe("rgba(0, 0, 0, 0)");
        await button.focus();
        await expect(button).toBeFocused();
        await page.mouse.move(500, 500);
      }
    }
    await page.evaluate(() => document.querySelector(".test-window-controls")?.remove());
  }
});

test("surface border is subtle but remains visible in both themes", async ({ page }) => {
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await expect(page.locator(".toolbar-title")).toHaveText("New chat");
  for (const theme of ["light", "dark"]) {
    const colors = await page.evaluate(value => {
      document.documentElement.dataset.theme = value;
      const style = getComputedStyle(document.documentElement);
      return [style.getPropertyValue("--surface-border").trim(), style.getPropertyValue("--bg").trim()];
    }, theme);
    const rgb = (color: string) => color.match(/[\da-f]{2}/gi)!.map(channel => parseInt(channel, 16));
    const delta = Math.max(...rgb(colors[0]).map((channel, i) => Math.abs(channel - rgb(colors[1])[i])));
    expect(delta, theme).toBeGreaterThanOrEqual(15);
    expect(delta, theme).toBeLessThanOrEqual(50);
  }
});

test("chat toolbar remains usable with preview at desktop widths", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await expect(page.getByLabel("Choose a project")).toBeVisible({ timeout: 30_000 });
  await chooseProject(page, "/fixture/open-bitrig");
  await page.getByRole("button", { name: "Continue" }).click();
  await page.getByRole("button", { name: "Show preview" }).click();
  for (const width of [1200, 720]) {
    await page.setViewportSize({ width, height: 780 });
    for (const selector of [".sidebar-toggle", ".tb-new", ".tb-palette", ".preview-toggle"]) {
      const control = page.locator(selector);
      await expect(control).toBeVisible();
      const box = (await control.boundingBox())!;
      const target = await page.evaluate(({ x, y }) => {
        const node = document.elementFromPoint(x, y);
        return node?.closest("button")?.getAttribute("aria-label");
      }, { x: box.x + box.width / 2, y: box.y + box.height / 2 });
      expect(target, `${selector} at ${width}`).toBe(await control.getAttribute("aria-label"));
    }
    await page.getByRole("button", { name: "Open palette" }).click();
    await expect(page.getByRole("dialog")).toBeVisible();
    await page.keyboard.press("Escape");
  }
  await expect(page.locator(".toolbar-title")).toBeVisible();
  await page.getByRole("button", { name: "Show sidebar" }).click();
  await expect(page.locator(".toolbar-title")).toBeVisible();
  await expect(page.getByRole("button", { name: "Show preview" })).toBeVisible();
  for (const selector of [".sidebar-toggle", ".tb-new", ".tb-palette", ".preview-toggle"]) {
    const control = page.locator(selector);
    const box = (await control.boundingBox())!;
    const target = await page.evaluate(({ x, y }) => document.elementFromPoint(x, y)?.closest("button")?.getAttribute("aria-label"), { x: box.x + box.width / 2, y: box.y + box.height / 2 });
    expect(target, selector).toBe(await control.getAttribute("aria-label"));
  }
  await page.getByRole("button", { name: "Show preview" }).click();
  await expect(page.getByRole("button", { name: "Hide preview" })).toBeVisible();
});
test.afterAll(async () => { await server?.close(); });

test("workspace corners and panel toggles retain their inset across panel states", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.setViewportSize({ width: 1200, height: 780 });
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await expect(page.getByRole("heading", { name: "What app do you want to build?" })).toBeVisible();
  // Exercise the macOS sizing rules as well as the browser layout. This does
  // not simulate the native window frame or traffic lights.
  for (const mac of [false, true]) {
    await page.evaluate(value => document.documentElement.classList.toggle("macos-window", value), mac);
    // This geometry contract exercises both panels together, which is the
    // wide layout. Narrow layouts have their own responsive coverage.
    for (const viewportWidth of [1200]) {
      await page.setViewportSize({ width: viewportWidth, height: 780 });
      for (const openSidebar of [false, true]) {
        for (const openPreview of [false, true]) {
          for (const [label, open] of [["sidebar", openSidebar], ["preview", openPreview]] as const) {
            const action = page.getByRole("button", { name: `${open ? "Show" : "Hide"} ${label}` });
            if (await action.isVisible()) await action.click();
          }
          await expect.poll(() => page.locator(".workspace").evaluate((element, open) => {
            const value = Number.parseFloat(getComputedStyle(element).getPropertyValue("--preview-width"));
            return open ? value > 0 : value === 0;
          }, openPreview)).toBe(true);
          const metrics = await page.evaluate(() => {
            const toolbar = document.querySelector<HTMLElement>(".toolbar")!;
            const workspace = document.querySelector<HTMLElement>(".workspace")!;
            const toggle = document.querySelector<HTMLElement>(".preview-toggle")!;
            const box = toggle.getBoundingClientRect();
            const surface = getComputedStyle(workspace, "::after");
            const bar = toolbar.getBoundingClientRect();
            const left = Number.parseFloat(surface.left);
            const right = workspace.clientWidth - Number.parseFloat(surface.right);
            return {
              width: box.width, height: box.height, radius: Number.parseFloat(getComputedStyle(toggle).borderTopRightRadius),
              outerRadius: Number.parseFloat(surface.borderTopRightRadius), toolbarHeight: bar.height,
              rightGap: right - box.right, topGap: box.top - (bar.top + Number.parseFloat(surface.top)), left,
            };
          });
          expect(metrics.toolbarHeight).toBe(56);
          expect(metrics.width).toBe(32);
          expect(metrics.height).toBe(32);
          expect(metrics.radius).toBe(8);
          expect(metrics.outerRadius).toBe(12);
          // The toolbar's transparent 1px divider can place the center on a
          // half pixel; both clearances should remain approximately one unit.
          expect(Math.abs(metrics.topGap - 4)).toBeLessThanOrEqual(0.5);
          if (!openPreview) expect(Math.abs(metrics.rightGap - 4)).toBeLessThanOrEqual(0.5);
        }
      }
    }
  }
});

test("chat actions stay inside the chat surface beside the preview", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.setViewportSize({ width: 1440, height: 800 });
  await page.addInitScript(() => {
    localStorage.setItem("rig.panel.sidebar", "open");
    localStorage.setItem("rig.panel.preview", "open");
  });
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await chooseProject(page, "/fixture/open-bitrig");
  await page.getByRole("button", { name: "Continue" }).click();
  // Fonts differ by system; a wide one checks the tight layouts everywhere.
  for (const wideFont of [false, true]) for (const width of [1440, 1280, 1200, 1160, 900, 800]) {
    if (wideFont) await page.addStyleTag({ content: '.toolbar, .toolbar * { font-family: Verdana, "DejaVu Sans", sans-serif !important; }' });
    await page.setViewportSize({ width, height: 800 });
    const show = page.getByRole("button", { name: "Show preview" });
    if (await show.isVisible()) await show.click();
    await expect(page.getByRole("tab", { name: "Preview", exact: true })).toBeVisible();
    // Measured together, and again until the resized layout has settled.
    await expect.poll(() => page.evaluate(() => {
      const box = (selector: string) => document.querySelector(selector)!.getBoundingClientRect();
      const [chat, stop, search, theme] = ["main.main", ".tb-stop", ".tb-palette", ".toolbar > .tb-icon:not(.panel-toggle)"].map(box);
      const problems: string[] = [];
      if (theme.right > chat.right) problems.push(`theme button ends at ${theme.right}, the chat at ${chat.right}`);
      if (search.right > theme.left) problems.push(`search button ends at ${search.right}, the theme button starts at ${theme.left}`);
      if (stop.right > search.left) problems.push(`run controls end at ${stop.right}, the search button starts at ${search.left}`);
      return problems;
    }), `window ${width}, wide font ${wideFont}`).toEqual([]);
  }
});
