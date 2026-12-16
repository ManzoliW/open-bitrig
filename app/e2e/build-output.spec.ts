// Build output without a Mac: the built UI (app/dist) against a scripted
// rigd socket that plays a failing build and a run. Checks the drawer opens
// on its own with the Issues, the Issues link to the editor, the log search
// and Ctrl+J. With SHOTS=<folder>, also saves screenshots in both themes.

import { expect, test, type Page, type WebSocketRoute } from "./panels";
import { existsSync } from "node:fs";
import { join, resolve } from "node:path";

const dist = resolve(import.meta.dirname, "..", "dist");
const BASE = "http://rig.test";
const MAC_ROOT = "/Users/rig/.rig/sync/HelloRig";
const LOCAL_ROOT = "C:\\Users\\me\\src\\HelloRig";

const info = (id: string, kind: string, status: string, started_ms: number, extra = {}) => ({
  id,
  kind,
  project: LOCAL_ROOT,
  node: "studio-mac",
  title: kind === "run" ? "HelloRig on iPhone 17" : "HelloRig (Debug)",
  status,
  started_ms,
  errors: 0,
  warnings: 0,
  ...extra,
});

const diag = (severity: string, file: string, line: number, column: number, message: string) => ({
  severity,
  message,
  file,
  path: `${LOCAL_ROOT}\\${file.replace(/\//g, "\\")}`,
  line,
  column,
  category: severity === "error" ? "Swift Compiler Error" : "Swift Compiler Warning",
});

const diagnostics = [
  diag("warning", "HelloRig/Model/Store.swift", 18, 9, "Initialization of immutable value 'count' was never used; consider replacing with assignment to '_' or removing it"),
  diag("error", "HelloRig/Views/ContentView.swift", 42, 17, "Cannot find 'titel' in scope"),
  diag("error", "HelloRig/Views/ContentView.swift", 12, 5, "Value of type 'Store' has no member 'items'"),
  diag("warning", "HelloRig/Views/ContentView.swift", 77, 13, "'foregroundColor' was deprecated in iOS 17.0: renamed to 'foregroundStyle(_:)'"),
  diag("error", "HelloRig/Views/DetailView.swift", 8, 21, "Missing argument for parameter 'id' in call"),
  { severity: "error", message: "Command SwiftCompile failed with a nonzero exit code" },
];

function buildLog(lines: number): string {
  const out = [
    "rig: syncing C:\\Users\\me\\src\\HelloRig to studio-mac",
    "rig: synced in 412 ms: 3 sent, 0 deleted, 48 files in all",
    "rig: building HelloRig (Debug) for iOS Simulator",
    "Command line invocation:",
    "    /Applications/Xcode.app/Contents/Developer/usr/bin/xcodebuild -scheme HelloRig -configuration Debug -destination generic/platform=iOS\\ Simulator build",
    "",
  ];
  const files = ["ContentView", "DetailView", "Store", "HelloRigApp", "Theme", "Networking", "Settings"];
  for (let i = 0; out.length < lines; i++) {
    const f = files[i % files.length];
    out.push(`CompileSwift normal arm64 ${MAC_ROOT}/HelloRig/${f}.swift (in target 'HelloRig' from project 'HelloRig')`);
    out.push(`    cd ${MAC_ROOT}`);
    out.push(`    builtin-swiftTaskExecution -- /Applications/Xcode.app/Contents/Developer/Toolchains/XcodeDefault.xctoolchain/usr/bin/swift-frontend -frontend -c -primary-file ${f}.swift -target arm64-apple-ios18.0-simulator`);
    out.push("");
  }
  out.push(`${MAC_ROOT}/HelloRig/Model/Store.swift:18:9: warning: initialization of immutable value 'count' was never used`);
  out.push(`${MAC_ROOT}/HelloRig/Views/ContentView.swift:12:5: error: value of type 'Store' has no member 'items'`);
  out.push(`${MAC_ROOT}/HelloRig/Views/ContentView.swift:42:17: error: cannot find 'titel' in scope`);
  out.push(`        Text(titel)`);
  out.push(`             ^~~~~`);
  out.push(`${MAC_ROOT}/HelloRig/Views/DetailView.swift:8:21: error: missing argument for parameter 'id' in call`);
  out.push("");
  out.push("** BUILD FAILED **");
  return out.join("\n") + "\n";
}

const RUN_LOG =
  buildLog(60).replace("** BUILD FAILED **", "** BUILD SUCCEEDED **").replace(/^.*error:.*$/gm, "") +
  "rig: running on iPhone 17 (iOS 26.0, booted)\nrig: installing HelloRig.app\nrig: launching dev.rig.HelloRig\n" +
  "HelloRig[4121:88123] App started, 3 items loaded\nHelloRig[4121:88123] Tapped row 2\n";

type Scene = { send: (method: string, params: unknown) => void };

async function mockRigd(page: Page, onReady?: (scene: Scene) => void) {
  const jobs: Record<string, { info: object; log: string; diagnostics: object[] }> = {
    "1": {
      info: info("1", "run", "succeeded", Date.now() - 3_600_000, { duration_ms: 95_000 }),
      log: RUN_LOG,
      diagnostics: [],
    },
  };
  await page.route(`${BASE}/**`, (route) => {
    const path = new URL(route.request().url()).pathname;
    const file = join(dist, path === "/" ? "index.html" : path);
    return existsSync(file) ? route.fulfill({ path: file }) : route.fulfill({ status: 404 });
  });
  await page.routeWebSocket(/\/rpc$/, (ws: WebSocketRoute) => {
    const send = (method: string, params: unknown) => ws.send(JSON.stringify({ jsonrpc: "2.0", method, params }));
    const results: Record<string, (p: { job_id?: string }) => unknown> = {
      auth: () => ({ ok: true }),
      "node.info": () => ({
        name: "william-pc",
        version: "0.1.0",
        protocol_version: 1,
        os: "windows",
        arch: "x86_64",
        uptime_ms: 1000,
        targets: [],
      }),
      "node.list": () => ({ paired: [], discovered: [] }),
      "project.list": () => [{ name: "HelloRig", path: LOCAL_ROOT }],
      "agent.list": () => [],
      "job.list": () => Object.values(jobs).map((j) => j.info),
      "job.get": (p) => jobs[p.job_id!],
    };
    ws.onMessage((raw) => {
      const msg = JSON.parse(String(raw));
      const handler = results[msg.method];
      ws.send(
        JSON.stringify(
          handler
            ? { jsonrpc: "2.0", id: msg.id, result: handler(msg.params ?? {}) }
            : { jsonrpc: "2.0", id: msg.id, error: { code: -32601, message: `not in this test: ${msg.method}` } },
        ),
      );
      // The workspace's socket lists jobs; Home opens others (for the model
      // list) that must not take its place.
      if (msg.method === "job.list") setTimeout(() => onReady?.({ send }), 300);
    });
  });
}

/** Plays a build from start to a failure with diagnostics. */
async function playFailingBuild(scene: Scene, log: string) {
  const started = Date.now() - 48_200;
  scene.send("job.started", info("2", "build", "running", started));
  const lines = log.split("\n");
  for (let i = 0; i < lines.length; i += 400) {
    scene.send("job.log", { job_id: "2", text: lines.slice(i, i + 400).join("\n") + (i + 400 < lines.length ? "\n" : "") });
  }
  for (const d of diagnostics) scene.send("job.diagnostic", { job_id: "2", diagnostic: d });
  scene.send("job.done", { job_id: "2", status: "failed", duration_ms: 48_200, errors: 4, warnings: 2 });
}

async function open(page: Page, colorScheme: "dark" | "light") {
  await page.setViewportSize({ width: 1200, height: 780 });
  await page.emulateMedia({ colorScheme });
  // Start with the drawer hidden: the failure must open it.
  await page.addInitScript(() => localStorage.setItem("rig.drawer", JSON.stringify({ open: false, tab: "build" })));
  await page.goto(`${BASE}/#token=test`);
}

const shots = process.env.SHOTS;
const shot = async (page: Page, name: string) => {
  if (shots) await page.screenshot({ path: join(shots, `streamC-${name}.png`) });
};

for (const scheme of ["dark", "light"] as const) {
  test(`build output (${scheme})`, async ({ page }) => {
    let scene: Scene | undefined;
    await mockRigd(page, (s) => (scene = s));
    await open(page, scheme);
    await expect.poll(() => scene !== undefined).toBe(true);

    // The build starts: its tab opens from the sidebar, then it fails.
    scene!.send("job.started", info("2", "build", "running", Date.now() - 12_000));
    await page.locator(".job-item", { hasText: "HelloRig (Debug)" }).click();
    // The drawer shows with a tab open, still hidden.
    await expect(page.locator(".drawer.collapsed")).toBeVisible();
    await expect(page.locator(".bv-progress.on")).toBeVisible();
    scene!.send("job.log", { job_id: "2", text: buildLog(40).split("\n").slice(0, 30).join("\n") + "\n" });
    await expect(page.locator(".build-view:visible .log-line").nth(20)).toBeVisible();
    await shot(page, `${scheme}-running`);
    await playFailingBuild(scene!, buildLog(3000));

    // The drawer opened itself on the Issues, grouped by file, errors first.
    const drawer = page.locator("section.drawer:not(.collapsed)");
    await expect(drawer).toBeVisible();
    await expect(drawer.getByRole("tab", { name: "Issues (6)" })).toHaveAttribute("aria-selected", "true");
    await expect(drawer.locator(".issue-file-name")).toHaveText([
      "ContentView.swift",
      "DetailView.swift",
      "Store.swift",
      "Other issues",
    ]);
    const first = drawer.locator(".issue").first();
    await expect(first).toContainText("Value of type 'Store' has no member 'items'");
    await expect(first.locator("a.issue-row")).toHaveAttribute(
      "href",
      "vscode://file/C:/Users/me/src/HelloRig/HelloRig/Views/ContentView.swift:12:5",
    );
    await expect(page.locator(".bv-badge")).toHaveText("Failed");
    await expect(page.locator(".bv-progress.on")).toHaveCount(0);
    await expect(page.locator(".build-view:visible .log-line.k-error").first()).toBeVisible();
    // Following the tail survives the drawer opening.
    await expect(page.locator(".build-view:visible .log-line", { hasText: "** BUILD FAILED **" })).toBeInViewport();
    await shot(page, `${scheme}-issues`);

    await drawer.getByRole("radio", { name: /Warnings/ }).click();
    await expect(drawer.locator(".issue")).toHaveCount(2);

    // Ctrl+F in the build tab: highlight and step through the matches.
    await page.locator(".build-view:visible .log-scroll").click();
    await page.keyboard.press("Control+f");
    const find = page.locator(".build-view:visible .log-find input");
    await expect(find).toBeFocused();
    await find.fill("titel");
    await expect(page.locator(".build-view:visible .log-find-count")).toHaveText("1 of 2");
    await find.press("Enter");
    await expect(page.locator(".build-view:visible .log-find-count")).toHaveText("2 of 2");
    await expect(page.locator(".build-view:visible mark.current")).toBeInViewport();
    await drawer.getByRole("tab", { name: "Build log" }).click();
    await shot(page, `${scheme}-search`);

    // Ctrl+J hides and shows the drawer.
    await find.press("Escape");
    await page.keyboard.press("Control+j");
    await expect(page.locator(".drawer.collapsed")).toBeVisible();
    await page.keyboard.press("Control+j");
    await expect(drawer).toBeVisible();

    // A run: the drawer splits the build's output from the app's.
    await page.locator(".job-item", { hasText: "HelloRig on iPhone 17" }).click();
    await drawer.getByRole("tab", { name: "App log" }).click();
    await expect(drawer.locator(".log-line")).toHaveText([
      "HelloRig[4121:88123] App started, 3 items loaded",
      "HelloRig[4121:88123] Tapped row 2",
    ]);
    await shot(page, `${scheme}-run`);
  });
}
