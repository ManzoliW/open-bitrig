import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";

// `npm run dev` serves the UI on :5173 and forwards /rpc to the local rigd,
// so the page and its socket share one origin, as they do when rigd serves
// the built UI. See docs/decisions/003-desktop-app.md.
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: {
    port: 5173,
    strictPort: true,
    proxy: {
      "/rpc": { target: "ws://127.0.0.1:7420", ws: true, changeOrigin: true },
    },
  },
  build: {
    target: "es2022",
    outDir: "dist",
    emptyOutDir: true,
    // xterm.js and React; served locally, so one chunk is fine.
    chunkSizeWarningLimit: 1000,
  },
  test: {
    environment: "node",
    include: ["src/**/*.test.ts"],
  },
});
