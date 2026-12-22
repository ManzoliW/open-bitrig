import { chooseProject } from "./project-picker";
// Exercises both prompt fields against the in-memory RPC fixture.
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

const height = (input: Locator) => input.evaluate(el => el.getBoundingClientRect().height);

test("home prompt grows, caps its height, and shrinks when edited", async ({ page }) => {
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  const input = page.getByLabel("Describe what you want to build");
  await expect(input).toBeVisible();
  const initial = await height(input);
  await input.fill(Array.from({ length: 6 }, (_, i) => `Line ${i}`).join("\n"));
  await expect.poll(() => height(input)).toBeGreaterThan(initial);
  await input.fill(Array.from({ length: 40 }, (_, i) => `Line ${i}`).join("\n"));
  await expect.poll(() => height(input)).toBe(200);
  await expect(input).toHaveCSS("resize", "none");
  expect(await input.evaluate(el => el.scrollHeight > el.clientHeight)).toBe(true);
  await input.fill("Short");
  await expect.poll(() => height(input)).toBe(initial);
  await input.press("End");
  await input.press("Enter");
  await expect(input).toHaveValue("Short\n");
});

test("chat prompt sizes restored draft and resets after sending", async ({ page }) => {
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  const draft = Array.from({ length: 8 }, (_, i) => `Draft ${i}`).join("\n");
  await page.getByLabel("Describe what you want to build").fill(draft);
  await chooseProject(page, "/fixture/open-bitrig");
  await page.getByRole("button", { name: "Continue" }).click();
  const chat = page.locator(".agent-chat:visible");
  const input = chat.getByLabel("Message", { exact: true });
  await expect(input).toHaveValue(draft);
  await expect(input).toBeEnabled();
  await expect(chat.getByRole("button", { name: "Send message" })).toBeDisabled();
  const expanded = await height(input);
  expect(expanded).toBeGreaterThan(54);
  await chat.getByRole("button", { name: "Connect Codex", exact: true }).click();
  await expect(input).toBeEnabled();
  await chat.getByRole("button", { name: "Send message" }).click();
  await expect(page.getByText("Fixture response:", { exact: false })).toBeVisible();
  await expect(input).toHaveValue("");
  await expect.poll(() => height(input)).toBeLessThan(expanded);
});

test("prompt reflows when the workspace narrows without changing the draft", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", error => errors.push(error.message));
  await page.setViewportSize({ width: 1200, height: 900 });
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  const input = page.getByLabel("Describe what you want to build");
  const draft = "A project with a long description ".repeat(8);
  await input.fill(draft);
  const wide = await height(input);
  await page.getByRole("button", { name: "Show sidebar" }).click();
  await page.getByRole("button", { name: "Show preview" }).click();
  await page.setViewportSize({ width: 900, height: 900 });
  await expect(input).toHaveValue(draft);
  await expect.poll(() => height(input)).toBeGreaterThan(wide);
  // At 900 px only one panel fits beside the chat; both come back at 1200 px.
  await page.setViewportSize({ width: 1200, height: 900 });
  await page.getByRole("button", { name: "Hide sidebar" }).click();
  await page.getByRole("button", { name: "Hide preview" }).click();
  await expect.poll(() => height(input)).toBe(wide);
  expect(errors).toEqual([]);
});

test("reopening a mounted chat restores the edited prompt and its height", async ({ page }) => {
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await chooseProject(page, "/fixture/open-bitrig");
  await page.getByRole("button", { name: "Continue" }).click();
  const chat = page.locator(".agent-chat:visible");
  await chat.getByRole("button", { name: "Connect Codex", exact: true }).click();
  const input = chat.getByLabel("Message", { exact: true });
  const draft = Array.from({ length: 7 }, (_, i) => `Retained line ${i}`).join("\n");
  await input.fill(draft);
  const expanded = await height(input);
  expect(expanded).toBeGreaterThan(54);
  await page.getByRole("button", { name: "New chat", exact: true }).click();
  await expect(input).toBeHidden();
  await page.getByRole("button", { name: "Chat · OpenBitRig (fixture)" }).click();
  await expect(input).toHaveValue(draft);
  await expect.poll(() => height(input)).toBe(expanded);
  await input.fill("Short again");
  await expect.poll(() => height(input)).toBeLessThan(expanded);
});
