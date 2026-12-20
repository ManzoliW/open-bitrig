import { chooseProject } from "./project-picker";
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

const cursor = (page: Page, selector: string) => page.locator(selector).first().evaluate(e => getComputedStyle(e).cursor);

test("interface chrome is not selected, while editing and copying remain available", async ({ page }) => {
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await expect(page.getByRole("heading", { name: "What app do you want to build?" })).toBeVisible();
  await page.keyboard.press("ControlOrMeta+a");
  expect(await page.evaluate(() => getSelection()?.toString())).toBe("");
  const input = page.getByLabel("Describe what you want to build");
  await input.fill("Keep this editable");
  await input.press("ControlOrMeta+a");
  expect(await input.evaluate((e: HTMLTextAreaElement) => [e.selectionStart, e.selectionEnd])).toEqual([0, 18]);
  expect(await cursor(page, ".home-composer textarea")).toBe("text");
  expect(await cursor(page, ".home-submit")).toBe("pointer");
  expect(await cursor(page, ".project-picker-trigger")).toBe("pointer");
  await page.getByRole("button", { name: "Show sidebar" }).click();
  expect(await cursor(page, '[aria-label="Resize the sidebar"]')).toBe("col-resize");
  await page.getByRole("button", { name: "Search", exact: true }).click();
  const command = page.getByRole("dialog", { name: "Command palette" }).getByRole("option").first();
  await expect(command).toBeVisible();
  expect(await command.evaluate(e => getComputedStyle(e).cursor)).toBe("pointer");
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "Show preview" }).click();
  expect(await cursor(page, '[role="tab"][data-state="active"]')).toBe("pointer");
  expect(await cursor(page, '[role="tab"][data-state="inactive"]')).toBe("pointer");
  await chooseProject(page, "/fixture/open-bitrig");
  await page.getByRole("button", { name: "Continue" }).click();
  await page.getByText("Project copy details", { exact: true }).click();
  const source = page.locator(".chat-details p span").first();
  await expect(source).toBeVisible();
  expect(await source.evaluate(e => getComputedStyle(e).userSelect)).toBe("text");
  await source.dblclick();
  expect((await page.evaluate(() => getSelection()?.toString()))?.length).toBeGreaterThan(0);
});
