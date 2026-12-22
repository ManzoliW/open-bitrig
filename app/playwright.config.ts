import { defineConfig } from "@playwright/test";

// End-to-end: a real rigd serving the built UI (app/dist) to Chromium.
// Run `npm run build` and `cargo build -p rigd` first; see e2e/rigd.ts.
export default defineConfig({
  testDir: "e2e",
  timeout: 60_000,
  // The fixture specs load the app from Vite, one source file at a time. That
  // took 13 s on a stalled macOS CI runner; the default is 5 s.
  expect: { timeout: 20_000 },
  retries: 0,
  workers: 1,
  reporter: [["list"]],
  // A click or a key that can't happen fails on its own line, rather than
  // using up the whole test's time: macOS CI runners have hung one test a
  // run, and the 60 s timeout didn't say where.
  use: { browserName: "chromium", trace: "retain-on-failure", actionTimeout: 15_000 },
});
