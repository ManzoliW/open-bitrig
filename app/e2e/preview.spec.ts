import { chooseProject } from "./project-picker";
// The preview pane against a real rigd, with runs faked at the socket: the
// page's WebSocket goes through Playwright, which answers `job.list`,
// `sim.stream.*`, `sim.screenshot` and `sim.act` itself, sends screen frames, and
// passes everything else to rigd. No simulator needed.
//
// PREVIEW_SHOTS=<folder> also saves screenshots of each state in both themes.

import { expect, test, type Page, type WebSocketRoute, connected } from "./panels";
import { join } from "node:path";
import { crc32, deflateSync } from "node:zlib";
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

/**
 * A fake app screen as PNG bytes: a light background with six cards, each
 * with a coloured square. Encoded here with zlib, not drawn in the page: a
 * phone-sized canvas encode took over a minute in macOS CI's GPU-less
 * Chromium.
 */
function appScreen(width: number, height: number, hue: number): Buffer {
  const rgb = (h: number, s: number, l: number): [number, number, number] => {
    const k = (n: number) => (n + h / 30) % 12;
    const a = s * Math.min(l, 1 - l);
    const f = (n: number) => l - a * Math.max(-1, Math.min(k(n) - 3, 9 - k(n), 1));
    return [Math.round(f(0) * 255), Math.round(f(8) * 255), Math.round(f(4) * 255)];
  };
  const u = width / 100;
  const rects: { x: number; y: number; w: number; h: number; c: [number, number, number] }[] = [];
  for (let i = 0; i < 6; i++) {
    const y = 34 * u + i * 26 * u;
    rects.push({ x: 6 * u, y, w: 88 * u, h: 22 * u, c: [255, 255, 255] });
    rects.push({ x: 10 * u, y: y + 4 * u, w: 14 * u, h: 14 * u, c: rgb((hue + i * 40) % 360, 0.7, 0.55) });
  }
  const background = rgb(hue, 0.3, 0.97);
  const row = 1 + width * 3;
  const raw = Buffer.alloc(row * height);
  for (let y = 0; y < height; y++) {
    raw[y * row] = 0; // no filter
    for (let x = 0; x < width; x++) {
      let c = background;
      for (const r of rects) if (x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h) c = r.c;
      raw.set(c, y * row + 1 + x * 3);
    }
  }
  const chunk = (type: string, data: Buffer) => {
    const body = Buffer.concat([Buffer.from(type, "latin1"), data]);
    const out = Buffer.alloc(12 + data.length);
    out.writeUInt32BE(data.length, 0);
    body.copy(out, 4);
    out.writeUInt32BE(crc32(body), 8 + data.length);
    return out;
  };
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width, 0);
  header.writeUInt32BE(height, 4);
  header[8] = 8; // bit depth
  header[9] = 2; // RGB
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk("IHDR", header),
    chunk("IDAT", deflateSync(raw)),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

function frame(sequence: number, payload: Buffer): Buffer {
  const header = Buffer.alloc(16);
  header.writeUInt8(1, 0); // version
  header.writeUInt8(2, 1); // SimFrame
  header.writeUInt32BE(STREAM, 4);
  header.writeBigUInt64BE(BigInt(sequence), 8);
  return Buffer.concat([header, payload]);
}

type Fake = { socket: WebSocketRoute; started: string[]; stopped: number[]; acts: any[] };

/** Opens the UI with `jobs` as rigd's job list. */
async function open(page: Page, jobs: JobInfo[], png?: Buffer, fixtureProject = false): Promise<Fake> {
  const fake = { started: [] as string[], stopped: [] as number[], acts: [] as any[] } as Fake;
  let done!: () => void;
  const ready = new Promise<void>((resolve) => (done = resolve));
  // Set before the page loads: a socket the app opens before the route
  // exists goes straight to rigd, and `ready` never comes (it hung slow
  // macOS runners for the whole test timeout).
  await page.routeWebSocket(/\/rpc$/, (socket) => {
    // The workspace's own socket carries frames and notifications. Home
    // opens others (for the model list) that must not take its place.
    fake.socket ??= socket;
    const server = socket.connectToServer();
    const reply = (id: number, result: unknown) =>
      socket.send(JSON.stringify({ jsonrpc: "2.0", id, result }));
    socket.onMessage((message) => {
      const call = typeof message === "string" ? JSON.parse(message) : null;
      const sim = (udid: string) => jobs.find((j) => j.simulator?.udid === udid)?.simulator;
      switch (call?.method) {
        case "project.list":
          if (fixtureProject) return reply(call.id, [{ name: "Fixture", path: "/fixture/project", selected_checkout: "/fixture/project" }]);
          return server.send(message);
        case "job.list":
          fake.socket = socket;
          return reply(call.id, jobs);
        case "sim.stream.start":
          fake.socket = socket;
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
        case "sim.act":
          fake.acts.push({ simulator: call.params.simulator, ...call.params.action });
          return reply(call.id, { simulator: sim(call.params.simulator), done: `did ${call.params.action.action}` });
        default:
          server.send(message);
      }
    });
    server.onMessage((message) => socket.send(message));
    done();
  });
  await page.goto(`${rigd.base}/#token=${rigd.token}`);
  await ready;
  await connected(page);
  return fake;
}

const preview = (page: Page) => page.getByRole("region", { name: "Project panel", exact: true });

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
  const mac = await page.evaluate(() => /mac|iphone|ipad/i.test(navigator.platform));
  await expect(preview(page).getByText(mac ? "⌘R" : "Ctrl+R", { exact: false })).toBeVisible();
  await shoot(page, "empty");
});

test("a building run shows a skeleton device, then its live screen, until it stops", async ({ page }) => {
  const job = run("1", "running");
  const fake = await open(page, [job]);
  const pane = preview(page);
  await expect(pane.getByText("Building…")).toBeVisible();
  await expect(page.getByRole("region", { name: "Project panel", exact: true }).getByText("Connecting")).toBeVisible();
  await expect.poll(() => fake.started).toEqual(["IOS-1"]);
  await shoot(page, "building");

  const png = appScreen(1206, 2622, 220);
  for (let i = 0; i < 4; i++) {
    await fake.socket.send(frame(i + 1, png));
    await page.waitForTimeout(150);
  }
  const screen = pane.getByRole("img", { name: /iPhone 17 Pro/ });
  await expect(screen).toHaveAttribute("src", /^blob:/);
  await expect(page.getByRole("region", { name: "Project panel", exact: true }).getByText(/^Live · [\d.]+ fps$/)).toBeVisible();
  await expect(pane.locator(".pv-device.pv-ios.pv-framed")).toBeVisible();
  const controls = page.getByRole("region", { name: "Project panel", exact: true });
  const frameToggle = controls.getByRole("button", { name: "Hide device frame" });
  await page.mouse.move(10, 400);
  const idleBackground = await frameToggle.evaluate(el => getComputedStyle(el).backgroundColor);
  expect(idleBackground).toBe("rgba(0, 0, 0, 0)");
  await frameToggle.hover();
  expect(await frameToggle.evaluate(el => getComputedStyle(el).backgroundColor)).not.toBe(idleBackground);
  await page.mouse.move(10, 400);
  await page.keyboard.press("Tab");
  await frameToggle.focus();
  await expect(frameToggle).toBeFocused();
  await expect(frameToggle).toHaveCSS("outline-style", "solid");
  // The device keeps the frame's proportions.
  const box = (await pane.locator(".pv-screen").boundingBox())!;
  expect(box.height / box.width).toBeCloseTo(2622 / 1206, 1);
  await shoot(page, "ios-live");

  await page.getByRole("region", { name: "Project panel", exact: true }).getByRole("button", { name: "Hide device frame" }).click();
  await expect(pane.locator(".pv-device.pv-bare")).toBeVisible();
  await shoot(page, "ios-bare");
  await page.getByRole("region", { name: "Project panel", exact: true }).getByRole("button", { name: "Show device frame" }).click();

  // Closing and reopening the side panel keeps the stream and current frame.
  const originalFrame = await screen.getAttribute("src");
  // Changing views keeps the live simulator mounted and streaming.
  await page.getByRole("tab", { name: "Files", exact: true }).click();
  await page.getByRole("tab", { name: "Changes", exact: true }).click();
  await page.getByRole("tab", { name: "Preview", exact: true }).click();
  await expect(screen).toHaveAttribute("src", originalFrame!);
  expect(fake.started).toEqual(["IOS-1"]);
  expect(fake.stopped).toEqual([]);
  await page.getByRole("button", { name: "Hide preview" }).click();
  await page.getByRole("button", { name: "Show preview" }).click();
  await expect(page.getByRole("tab", { name: "Preview", exact: true })).toHaveAttribute("aria-selected", "true");
  await expect(screen).toHaveAttribute("src", originalFrame!);
  expect(fake.started).toEqual(["IOS-1"]);
  expect(fake.stopped).toEqual([]);

  // The run ends: the stream stops and the last frame stays.
  await fake.socket.send(
    JSON.stringify({
      jsonrpc: "2.0",
      method: "job.done",
      params: { job_id: "1", status: "cancelled", duration_ms: 1000, errors: 0, warnings: 0 },
    }),
  );
  await expect(page.getByRole("region", { name: "Project panel", exact: true }).getByText("Stopped")).toBeVisible();
  await expect.poll(() => fake.stopped).toEqual([STREAM]);
  await expect(screen).toHaveAttribute("src", /^blob:/);
  await shoot(page, "ios-stopped");
});

test("preview tools remain reachable at minimum panel width", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await open(page, [run("1", "running")], undefined, true);
  // The preview, used last, stays beside the chat; the sidebar makes room.
  await page.setViewportSize({ width: 900, height: 780 });
  await chooseProject(page, "/fixture/project");
  await page.getByRole("button", { name: "Continue" }).click();
  const divider = page.getByRole("separator", { name: "Resize the preview" });
  await divider.focus();
  for (let i = 0; i < 12; i++) await page.keyboard.press("ArrowRight");
  await expect(divider).toHaveAttribute("aria-valuenow", "220");
  const panelBox = (await page.locator(".preview-header-slot").boundingBox())!;
  for (const name of ["Preview", "Files", "Changes"]) {
    const tab = page.getByRole("tab", { name, exact: true });
    await expect(tab).toBeVisible();
    const rect = (await tab.boundingBox())!;
    expect(rect.x, name).toBeGreaterThanOrEqual(panelBox.x);
    expect(rect.x + rect.width, name).toBeLessThanOrEqual(panelBox.x + panelBox.width);
  }
  const controls = page.getByRole("region", { name: "Project panel", exact: true });
  await expect(page.getByRole("button", { name: "Open palette" })).toBeVisible();
  const slot = (await controls.boundingBox())!;
  const tools = controls.locator(".pv-tool");
  await expect(tools).toHaveCount(4);
  for (const button of await tools.all()) {
    const box = (await button.boundingBox())!;
    expect(box.x).toBeGreaterThanOrEqual(slot.x);
    expect(box.x + box.width).toBeLessThanOrEqual(slot.x + slot.width);
    const target = await page.evaluate(({ x, y }) => document.elementFromPoint(x, y)?.closest("button")?.getAttribute("aria-label"), {
      x: box.x + box.width / 2, y: box.y + box.height / 2,
    });
    expect(target).toBe(await button.getAttribute("aria-label"));
  }
  await controls.getByRole("button", { name: "Hide device frame" }).click();
  await expect(controls.getByRole("button", { name: "Show device frame" })).toBeVisible();
});

test("several runs: a picker chooses the screen, and the stream follows", async ({ page }) => {
  const jobs = [run("3", "succeeded", iphone, 1000), run("2", "running", pixel, 60_000), run("1", "failed", iphone, 120_000)];
  const fake = await open(page, jobs);
  const pane = preview(page);
  const picker = pane.getByRole("combobox", { name: "Run to show" });
  // The newest running run, not the newest.
  await expect(picker).toHaveValue("2");
  await expect.poll(() => fake.started).toEqual(["emulator-5554"]);
  await fake.socket.send(frame(1, appScreen(1080, 2400, 140)));
  await expect(pane.locator(".pv-device.pv-android img")).toHaveAttribute("src", /^blob:/);
  await shoot(page, "android-live");

  await picker.selectOption("1");
  await expect.poll(() => fake.stopped).toEqual([STREAM]);
  await expect(pane.getByText("Run failed")).toBeVisible();
  await shoot(page, "picker-failed");
});

test("clicks on a live iOS screen tap the app, and keys type into it", async ({ page }) => {
  const fake = await open(page, [run("1", "running")]);
  const pane = preview(page);
  await expect.poll(() => fake.started).toEqual(["IOS-1"]);
  await fake.socket.send(frame(1, appScreen(1206, 2622, 220)));
  const screen = pane.getByRole("application", { name: /click to tap/ });
  await expect(screen).toBeVisible();

  const box = (await screen.boundingBox())!;
  await page.mouse.click(box.x + box.width * 0.5, box.y + box.height * 0.25);
  await expect.poll(() => fake.acts.length).toBe(1);
  const tap = fake.acts[0];
  expect(tap).toMatchObject({ simulator: "IOS-1", action: "tap", target: { relative: true } });
  expect(tap.target.x).toBeCloseTo(0.5, 2);
  expect(tap.target.y).toBeCloseTo(0.25, 2);
  await expect(pane.getByText("did tap")).toBeVisible();

  // Typed characters go together; Enter is a key of its own.
  await page.keyboard.type("Ada");
  await page.keyboard.press("Enter");
  await expect
    .poll(() => fake.acts.slice(1))
    .toEqual([
      { simulator: "IOS-1", action: "type", text: "Ada" },
      { simulator: "IOS-1", action: "press", key: "return" },
    ]);
});

test("clicks, keys and the wheel drive a live Android screen, in either rotation", async ({ page }) => {
  const fake = await open(page, [run("1", "running", pixel)]);
  await expect.poll(() => fake.started).toEqual(["emulator-5554"]);
  const pane = preview(page);
  const screen = pane.getByRole("application", { name: /click to tap/ });
  // The same corner of the picture, upright and then turned: fractions of
  // the frame shown, which rigd places on the screen as it is rotated.
  for (const [i, [width, height]] of [[1080, 2400], [2400, 1080]].entries()) {
    await fake.socket.send(frame(i + 1, appScreen(width, height, 140)));
    await expect.poll(() => pane.locator(".pv-device.pv-android img").evaluate((img: HTMLImageElement) => img.naturalWidth)).toBe(width);
    await expect.poll(async () => {
      const box = (await screen.boundingBox())!;
      return box.width > box.height;
    }).toBe(width > height);
    const box = (await screen.boundingBox())!;
    await page.mouse.click(box.x + box.width * 0.25, box.y + box.height * 0.75);
    await expect.poll(() => fake.acts.length).toBe(i + 1);
    expect(fake.acts[i]).toMatchObject({ simulator: "emulator-5554", action: "tap", target: { relative: true } });
    // To the pixel: clicks land on whole ones, and a phone on its side is
    // small here.
    expect(Math.abs(fake.acts[i].target.x - 0.25) * box.width).toBeLessThanOrEqual(1);
    expect(Math.abs(fake.acts[i].target.y - 0.75) * box.height).toBeLessThanOrEqual(1);
  }
  await page.keyboard.type("Ada");
  await page.keyboard.press("Backspace");
  await page.mouse.wheel(0, 120);
  await expect
    .poll(() => fake.acts.slice(2))
    .toMatchObject([
      { simulator: "emulator-5554", action: "type", text: "Ada" },
      { simulator: "emulator-5554", action: "press", key: "delete" },
      { simulator: "emulator-5554", action: "scroll", direction: "down" },
    ]);
});
