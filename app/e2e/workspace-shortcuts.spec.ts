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

test("new chat and sidebar shortcuts work without discarding drafts", async ({ page }) => {
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await expect(page.getByRole("heading", { name: "What app do you want to build?" })).toBeVisible({ timeout: 30000 });
  const draft = page.getByLabel("Describe what you want to build");
  await draft.fill("Preserve this draft");
  await page.keyboard.press("ControlOrMeta+b");
  await expect(page.getByRole("button", { name: "Hide sidebar" })).toHaveAttribute("aria-pressed", "true");
  await page.keyboard.press("ControlOrMeta+b");
  await expect(page.getByRole("button", { name: "Show sidebar" })).toBeVisible();
  await page.getByLabel("Choose a project").selectOption("/fixture/open-bitrig");
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.getByLabel("Agent chat")).toBeVisible();
  await page.keyboard.press("ControlOrMeta+n");
  await expect(draft).toHaveValue("Preserve this draft");
});
