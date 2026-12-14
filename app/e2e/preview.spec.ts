// The preview pane against a real rigd, with runs faked at the socket: the
// page's WebSocket goes through Playwright, which answers `job.list`,
// `sim.stream.*` and `sim.screenshot` itself, sends screen frames, and
// passes everything else to rigd. No simulator needed.
//
// PREVIEW_SHOTS=<folder> also saves screenshots of each state in both themes.

import { expect, test, type Page, type WebSocketRoute } from "@playwright/test";
import { join } from "node:path";
import type { JobInfo } from "../src/proto/JobInfo";
import { startRigd, type Rigd } from "./rigd";

let rigd: Rigd;

test.beforeAll(async () => {
  rigd = await startRigd();
});

test.afterAll(async () => {
  await rigd?.stop();
});

const SHOTS = process.env.PREVIEW_SHOTS;
const STREAM = 77;

const iphone = { udid: "IOS-1", name: "iPhone 17 Pro", runtime: "iOS 26.2", state: "Booted", platform: "ios" };
const pixel = { udid: "emulator-5554", name: "Pixel_9", runtime: "Android 16 (API 36)", state: "Booted", platform: "android" };

function run(id: string, status: JobInfo["status"], simulator = iphone, ago = 0): JobInfo {
  return {
    id,
    kind: "run",
    project: "C:/src/HelloRig",
    node: "mac-mini",
    title: `HelloRig (Debug) #${id}`,
    status,
    started_ms: Date.now() - ago,
    errors: 0,
    warnings: 0,
    simulator,
  };
}

/** A fake app screen, drawn by the browser: PNG bytes. */
async function appScreen(page: Page, width: number, height: number, hue: number): Promise<Buffer> {
  const data = await page.evaluate(
    ({ width, height, hue }) => {
      const c = document.createElement("canvas");
      c.width = width;
      c.height = height;
      const g = c.getContext("2d")!;
      const u = width / 100;
      g.fillStyle = `hsl(${hue} 30% 97%)`;
      g.fillRect(0, 0, width, height);
      g.fillStyle = "#111";
      g.font = `600 ${4 * u}px system-ui`;
      g.fillText("9:41", 8 * u, 6.5 * u);
      g.font = `700 ${9 * u}px system-ui`;
      g.fillText("HelloRig", 6 * u, 26 * u);
      for (let i = 0; i < 6; i++) {
        const y = 34 * u + i * 26 * u;
        g.fillStyle = "#fff";
        g.beginPath();
        g.roundRect(6 * u, y, 88 * u, 22 * u, 4 * u);
        g.fill();
        g.fillStyle = `hsl(${hue + i * 40} 70% 55%)`;
        g.beginPath();
        g.roundRect(10 * u, y + 4 * u, 14 * u, 14 * u, 3 * u);
        g.fill();
        g.fillStyle = "#222";
        g.font = `600 ${4.5 * u}px system-ui`;
        g.fillText(`Item ${i + 1}`, 29 * u, y + 10 * u);
        g.fillStyle = "#888";
        g.font = `${3.5 * u}px system-ui`;
        g.fillText("Built on the Mac, shown here", 29 * u, y + 16 * u);
      }
      return c.toDataURL("image/png").split(",")[1];
    },
    { width, height, hue },
  );
  return Buffer.from(data, "base64");
}

function frame(sequence: number, payload: Buffer): Buffer {
  const header = Buffer.alloc(16);
  header.writeUInt8(1, 0); // version
  header.writeUInt8(2, 1); // SimFrame
  header.writeUInt32BE(STREAM, 4);
  header.writeBigUInt64BE(BigInt(sequence), 8);
  return Buffer.concat([header, payload]);
}

type Fake = { socket: WebSocketRoute; started: string[]; stopped: number[] };

/** Opens the UI with `jobs` as rigd's job list. */
async function open(page: Page, jobs: JobInfo[], png?: Buffer): Promise<Fake> {
  const fake = { started: [] as string[], stopped: [] as number[] } as Fake;
  const ready = new Promise<void>((done) => {
    void page.routeWebSocket(/\/rpc$/, (socket) => {
      fake.socket = socket;
      const server = socket.connectToServer();
      const reply = (id: number, result: unknown) =>
        socket.send(JSON.stringify({ jsonrpc: "2.0", id, result }));
      socket.onMessage((message) => {
        const call = typeof message === "string" ? JSON.parse(message) : null;
        const sim = (udid: string) => jobs.find((j) => j.simulator?.udid === udid)?.simulator;
        switch (call?.method) {
          case "job.list":
            return reply(call.id, jobs);
          case "sim.stream.start":
            fake.started.push(call.params.simulator);
            return reply(call.id, { stream: STREAM, simulator: sim(call.params.simulator) });
          case "sim.stream.stop":
            fake.stopped.push(call.params.stream);
            return reply(call.id, null);
          case "sim.screenshot":
            return reply(call.id, {
              simulator: sim(call.params.simulator),
              png: (png ?? Buffer.alloc(0)).toString("base64"),
            });
          default:
            server.send(message);
        }
      });
      server.onMessage((message) => socket.send(message));
      done();
    });
  });
  await page.goto(`${rigd.base}/#token=${rigd.token}`);
  await ready;
  await expect(page.getByText("this machine", { exact: true })).toBeVisible();
  return fake;
}

const preview = (page: Page) => page.getByRole("region", { name: "Preview" });

async function shoot(page: Page, name: string) {
  if (!SHOTS) return;
  for (const scheme of ["dark", "light"] as const) {
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
    await page.screenshot({ path: join(SHOTS, `streamB-${name}-${scheme}.png`) });
  }
  await page.emulateMedia({ colorScheme: "dark", reducedMotion: "no-preference" });
}

test.use({ viewport: { width: 1200, height: 780 } });

test("no run: the empty state points at Run", async ({ page }) => {
  await open(page, []);
  await expect(preview(page).getByText("No app running")).toBeVisible();
  await expect(preview(page).getByText(/Ctrl\s*\+\s*R/)).toBeVisible();
  await shoot(page, "empty");
});

test("a building run shows a skeleton device, then its live screen, until it stops", async ({ page }) => {
  const job = run("1", "running");
  const fake = await open(page, [job]);
  const pane = preview(page);
  await expect(pane.getByText("Building…")).toBeVisible();
  await expect(pane.getByText("Connecting")).toBeVisible();
  await expect.poll(() => fake.started).toEqual(["IOS-1"]);
  await shoot(page, "building");

  const png = await appScreen(page, 1206, 2622, 220);
  for (let i = 0; i < 4; i++) {
    await fake.socket.send(frame(i + 1, png));
    await page.waitForTimeout(150);
  }
  const screen = pane.getByRole("img", { name: /iPhone 17 Pro/ });
  await expect(screen).toHaveAttribute("src", /^blob:/);
  await expect(pane.getByText(/^Live · [\d.]+ fps$/)).toBeVisible();
  await expect(pane.locator(".pv-device.pv-ios.pv-framed")).toBeVisible();
  // The device keeps the frame's proportions.
  const box = (await pane.locator(".pv-screen").boundingBox())!;
  expect(box.height / box.width).toBeCloseTo(2622 / 1206, 1);
  await shoot(page, "ios-live");

  await pane.getByRole("button", { name: "Hide device frame" }).click();
  await expect(pane.locator(".pv-device.pv-bare")).toBeVisible();
  await shoot(page, "ios-bare");
  await pane.getByRole("button", { name: "Show device frame" }).click();

  // The run ends: the stream stops and the last frame stays.
  await fake.socket.send(
    JSON.stringify({
      jsonrpc: "2.0",
      method: "job.done",
      params: { job_id: "1", status: "cancelled", duration_ms: 1000, errors: 0, warnings: 0 },
    }),
  );
  await expect(pane.getByText("Stopped")).toBeVisible();
  await expect.poll(() => fake.stopped).toEqual([STREAM]);
  await expect(screen).toHaveAttribute("src", /^blob:/);
  await shoot(page, "ios-stopped");
});

test("several runs: a picker chooses the screen, and the stream follows", async ({ page }) => {
  const jobs = [run("3", "succeeded", iphone, 1000), run("2", "running", pixel, 60_000), run("1", "failed", iphone, 120_000)];
  const fake = await open(page, jobs);
  const pane = preview(page);
  const picker = pane.getByRole("combobox", { name: "Run to show" });
  // The newest running run, not the newest.
  await expect(picker).toHaveValue("2");
  await expect.poll(() => fake.started).toEqual(["emulator-5554"]);
  await fake.socket.send(frame(1, await appScreen(page, 1080, 2400, 140)));
  await expect(pane.locator(".pv-device.pv-android img")).toHaveAttribute("src", /^blob:/);
  await shoot(page, "android-live");

  await picker.selectOption("1");
  await expect.poll(() => fake.stopped).toEqual([STREAM]);
  await expect(pane.getByText("Run failed")).toBeVisible();
  await shoot(page, "picker-failed");
});
