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

test("effort slider keeps its endpoints usable and signals dragging", async ({ page }) => {
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  await page.getByRole("button", { name: "Model", exact: true }).click();
  const modelPicker = page.getByRole("dialog", { name: "Choose a model" });
  await modelPicker.getByRole("option", { name: /Fixture model B/ }).click();
  await page.getByRole("button", { name: "Reasoning effort" }).click();
  const slider = page.getByRole("slider", { name: "Reasoning effort level" });
  await expect(slider).toHaveAttribute("aria-valuetext", "Low");
  const track = slider.locator("..");
  await expect(track).toHaveCSS("--effort-progress", "0%");
  const box = await slider.boundingBox();
  if (!box) throw new Error("Missing slider geometry");
  await page.mouse.move(box.x + 7, box.y + box.height / 2);
  await expect(slider).toHaveCSS("cursor", "grab");
  await page.mouse.down();
  await expect(slider).toHaveCSS("cursor", "grabbing");
  await page.mouse.move(box.x + box.width - 7, box.y + box.height / 2, { steps: 5 });
  await page.mouse.up();
  await expect(slider).toHaveAttribute("aria-valuetext", "High");
  await expect(track).toHaveCSS("--effort-progress", "100%");
  await slider.focus();
  await page.keyboard.press("Home");
  await expect(slider).toHaveAttribute("aria-valuetext", "Low");
  await expect(track).toHaveCSS("--effort-progress", "0%");
  await page.keyboard.press("End");
  await expect(slider).toHaveAttribute("aria-valuetext", "High");
  const geometry = await slider.evaluate(element => {
    const input = element.getBoundingClientRect();
    const dots = [...element.parentElement!.querySelectorAll(".model-picker-ticks span")].map(dot => dot.getBoundingClientRect());
    return { first: dots[0].left + dots[0].width / 2 - input.left, last: input.right - (dots.at(-1)!.right - dots.at(-1)!.width / 2) };
  });
  expect(geometry.first).toBeCloseTo(7, 0);
  expect(geometry.last).toBeCloseTo(7, 0);
});
