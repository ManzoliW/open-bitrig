import { defineConfig } from "vitest/config";
import type { Plugin } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import { fileURLToPath, URL } from "node:url";
import { gzipSync } from "node:zlib";

// `npm run dev` serves the UI on :5173 and forwards /rpc to the local rigd,
// so the page and its socket share one origin, as they do when rigd serves
// the built UI. See docs/decisions/003-desktop-app.md.
export default defineConfig({
  plugins: [react(), tailwindcss(), ...(process.env.RIG_BUNDLE_REPORT ? [bundleReport()] : [])],
  resolve: { alias: { "@": fileURLToPath(new URL("./src", import.meta.url)) } },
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
  },
  test: {
    environment: "node",
    include: ["src/**/*.test.ts"],
  },
});

// `RIG_BUNDLE_REPORT=1 npx vite build` prints, per JS chunk, its raw and
// gzip size, whether the page loads it at startup, and the largest packages
// or source folders inside it. No dependency; see docs/decisions/010.
function bundleReport(): Plugin {
  return {
    name: "rig-bundle-report",
    apply: "build",
    generateBundle(_options, bundle) {
      const initial = new Set<string>();
      const visit = (name: string) => {
        const c = bundle[name];
        if (initial.has(name) || !c || c.type !== "chunk") return;
        initial.add(name);
        c.imports.forEach(visit);
      };
      for (const c of Object.values(bundle)) if (c.type === "chunk" && c.isEntry) visit(c.fileName);
      const kb = (n: number) => `${(n / 1024).toFixed(1)} KB`;
      const lines: string[] = [];
      for (const c of Object.values(bundle)) {
        if (c.type !== "chunk") continue;
        const gz = gzipSync(c.code).length;
        lines.push(
          `${initial.has(c.fileName) ? "startup" : "lazy   "} ${c.fileName.padEnd(44)} ${kb(c.code.length).padStart(10)} gzip ${kb(gz).padStart(9)}`,
        );
        const groups = new Map<string, number>();
        for (const [id, m] of Object.entries(c.modules)) {
          const p = id.replace(/\\/g, "/");
          const nm = p.lastIndexOf("/node_modules/");
          const key =
            nm >= 0
              ? p.slice(nm + 14).split("/").slice(0, p.slice(nm + 14).startsWith("@") ? 2 : 1).join("/")
              : p.replace(/^.*\/app\/src\//, "src/").replace(/\/[^/]+$/, "/");
          groups.set(key, (groups.get(key) ?? 0) + m.renderedLength);
        }
        [...groups]
          .sort((a, b) => b[1] - a[1])
          .slice(0, 8)
          .forEach(([k, n]) => lines.push(`          ${k.padEnd(42)} ${kb(n).padStart(10)}`));
      }
      console.log(`\nbundle report (renderedLength is pre-minify)\n${lines.join("\n")}\n`);
    },
  };
}
