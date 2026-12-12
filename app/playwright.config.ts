import { defineConfig } from "@playwright/test";

// End-to-end: a real rigd serving the built UI (app/dist) to Chromium.
// Run `npm run build` and `cargo build -p rigd` first; see e2e/rigd.ts.
export default defineConfig({
  testDir: "e2e",
  timeout: 60_000,
  retries: 0,
  workers: 1,
  reporter: [["list"]],
  use: { browserName: "chromium", trace: "retain-on-failure" },
});
