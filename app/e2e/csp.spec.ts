// The simulator screen (SimScreen) shows each streamed JPEG through a blob:
// URL. This runs under rigd's real content security policy, which once left
// blob: out and blanked every frame.

import { expect, test } from "@playwright/test";
import { startRigd, type Rigd } from "./rigd";

let rigd: Rigd;

test.beforeAll(async () => {
  rigd = await startRigd();
});

test.afterAll(async () => {
  await rigd?.stop();
});

// A 1x1 PNG.
const PIXEL =
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

test("the UI may show frames through blob: URLs", async ({ page }) => {
  await page.goto(rigd.base + "/");
  const decoded = await page.evaluate(async (pixel) => {
    const bytes = Uint8Array.from(atob(pixel), (c) => c.charCodeAt(0));
    const img = new Image();
    img.src = URL.createObjectURL(new Blob([bytes], { type: "image/png" }));
    try {
      await img.decode();
      return `${img.naturalWidth}x${img.naturalHeight}`;
    } catch (e) {
      return String(e);
    }
  }, PIXEL);
  expect(decoded).toBe("1x1");
});
