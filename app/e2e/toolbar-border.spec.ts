import { chooseProject } from "./project-picker";
// The floating header fades scrolling content rather than drawing a hard divider.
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

test("scrolling content fades beneath the header and preview title aligns with its toggle", async ({ page }) => {
  await page.setViewportSize({ width: 1100, height: 700 });
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await expect(page.getByRole("heading", { name: "What app do you want to build?" })).toBeVisible({ timeout: 30_000 });
  await page.getByRole("button", { name: "Show sidebar" }).click();
  await page.getByRole("button", { name: "Show preview" }).click();
  const title = page.getByRole("tab", { name: "Preview", exact: true });
  const toggle = page.getByRole("button", { name: "Hide preview" });
  await expect(title).toHaveText("Preview");
  const titleBox = (await title.boundingBox())!;
  const buttonBox = (await toggle.boundingBox())!;
  expect(titleBox.y).toBeLessThan(buttonBox.y + buttonBox.height);
  expect(titleBox.y + titleBox.height).toBeGreaterThan(buttonBox.y);
  await chooseProject(page, "/fixture/open-bitrig");
  await page.getByRole("button", { name: "Continue" }).click();
  const history = page.locator(".agent-chat:visible .chat-history");
  await history.evaluate(el => {
    const content = document.createElement("div");
    content.style.cssText = "height:2000px;background:rgb(255,0,0)";
    el.prepend(content);
    el.scrollTop = 100;
  });
  const box = (await history.boundingBox())!;
  const shot = await page.screenshot();
  const pixels = await page.evaluate(async ({ image, box }) => {
    const img = new Image(); img.src = `data:image/png;base64,${image}`; await img.decode();
    const canvas = document.createElement("canvas"); canvas.width = img.width; canvas.height = img.height;
    const ctx = canvas.getContext("2d")!; ctx.drawImage(img, 0, 0);
    const x = Math.round(box.x + box.width / 2);
    const at = (offset: number) => [...ctx.getImageData(x, Math.round(box.y + offset), 1, 1).data].slice(0, 3);
    return { top: at(2), bottom: at(30) };
  }, { image: shot.toString("base64"), box });
  expect(pixels.bottom).toEqual([255, 0, 0]);
  expect(pixels.top).not.toEqual(pixels.bottom);
  // The decorative fade cannot intercept scroll or interaction.
  const topTarget = await page.evaluate(({ x, y }) => document.elementFromPoint(x, y)?.closest(".chat-history") !== null, { x: box.x + box.width / 2, y: box.y + 5 });
  expect(topTarget).toBe(true);
});
