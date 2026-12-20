import { chooseProject } from "./project-picker";
import { expect, test } from "@playwright/test";
import { createServer, type ViteDevServer } from "vite";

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

test("tabs stay above the fade while the conversation scrolls", async ({ page }) => {
  await page.setViewportSize({ width: 1200, height: 780 });
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await expect(page.getByLabel("Choose a project")).toBeVisible();
  expect(await page.locator(".toolbar").evaluate(el => getComputedStyle(el, "::after").display)).not.toBe("none");
  await chooseProject(page, "/fixture/open-bitrig");
  await page.getByRole("button", { name: "Continue", exact: true }).click();
  await page.getByRole("button", { name: "Connect Codex", exact: true }).click();
  await page.getByLabel("Message", { exact: true }).fill(Array(80).fill("A long message for the scroll fixture.").join("\n"));
  await page.getByRole("button", { name: "Send message" }).click();
  const history = page.getByLabel("Conversation", { exact: true });
  await expect.poll(() => history.evaluate(el => el.scrollHeight > el.clientHeight)).toBe(true);
  await history.evaluate(el => { el.scrollTop = 0; });
  const strip = page.getByRole("navigation", { name: "Open tabs" });
  const label = strip.getByRole("button", { name: "Chat · OpenBitRig (fixture)" });
  for (const theme of ["light", "dark"]) {
    await page.evaluate(value => { document.documentElement.dataset.theme = value; }, theme);
    const state = await strip.evaluate(el => {
      const rect = el.getBoundingClientRect();
      const button = el.querySelector(".tab-label")!.getBoundingClientRect();
      const target = document.elementFromPoint(button.x + button.width / 2, button.y + 3);
      const fade = getComputedStyle(el, "::after");
      return { target: target?.closest(".tab-label") !== null, fadeTop: parseFloat(fade.top), tabHeight: rect.height, height: parseFloat(fade.height), toolbarFade: getComputedStyle(document.querySelector(".toolbar")!, "::after").display };
    });
    expect(state.target).toBe(true);
    expect(Math.abs(state.fadeTop - state.tabHeight)).toBeLessThan(1);
    expect(state.height).toBe(24);
    expect(state.toolbarFade).toBe("none");
    await expect(label).toBeVisible();
  }
  await label.click();
  await expect(history).toBeVisible();
  const close = strip.getByRole("button", { name: "Close chat tab" });
  await close.hover();
  await expect(page.getByRole("tooltip")).toContainText("Close chat tab");
  await page.mouse.move(0, 0);
  await close.focus();
  await expect(page.getByRole("tooltip")).toContainText("Close chat tab");
  await close.click();
  await expect(strip).toHaveCount(0);
});
