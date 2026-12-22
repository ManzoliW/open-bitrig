// The emulated iPhone Duo preview against a real rigd, with the run faked
// at the socket like preview.spec.ts: Playwright answers `job.list`,
// `node.info`, `sim.stream.*` and `sim.screenshot`, and sends each of the
// two simulators' frames on its own stream. No Mac needed.
//
// DUO_SHOTS=<folder> also saves screenshots of each posture in both themes.

import { expect, test, type Page, type WebSocketRoute, connected, workspace } from "./panels";
import { join } from "node:path";
import { deflateSync } from "node:zlib";
import type { JobInfo } from "../src/proto/JobInfo";
import { startRigd, testRepo, type Rigd } from "./rigd";

let rigd: Rigd;

test.beforeAll(async () => {
  rigd = await startRigd();
});

test.afterAll(async () => {
  await rigd?.stop();
});

const SHOTS = process.env.DUO_SHOTS;

const cover = { udid: "COVER-1", name: "iPhone SE (3rd generation)", runtime: "iOS 26.2", state: "Booted", platform: "ios" };
const inner = { udid: "INNER-1", name: "iPad mini (A17 Pro)", runtime: "iOS 26.2", state: "Booted", platform: "ios" };
const STREAMS: Record<string, number> = { [cover.udid]: 81, [inner.udid]: 82 };

function duoRun(status: JobInfo["status"] = "running"): JobInfo {
  return {
    id: "7",
    kind: "run",
    project: "C:/src/HelloRigDuo",
    node: "mac-mini",
    title: "HelloRigDuo on iPhone Duo (emulated)",
    status,
    started_ms: Date.now(),
    errors: 0,
    warnings: 0,
    simulator: cover,
    duo: { cover, inner },
  };
}

// --- PNGs built here in Node (drawing in the page hangs on macOS CI) ---

const CRC = Array.from({ length: 256 }, (_, n) => {
  let c = n;
  for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  return c >>> 0;
});

function crc32(bytes: Buffer): number {
  let c = 0xffffffff;
  for (const b of bytes) c = CRC[(c ^ b) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

function chunk(type: string, data: Buffer): Buffer {
  const length = Buffer.alloc(4);
  length.writeUInt32BE(data.length);
  const body = Buffer.concat([Buffer.from(type, "ascii"), data]);
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(body));
  return Buffer.concat([length, body, crc]);
}

/** A fake app screen: a coloured top bar and `columns` panes (1 folded, 2 unfolded). */
function appScreen(width: number, height: number, rgb: [number, number, number], columns: number): Buffer {
  const row = Buffer.alloc(1 + width * 3);
  const rows: Buffer[] = [];
  for (let y = 0; y < height; y++) {
    const line = Buffer.from(row);
    for (let x = 0; x < width; x++) {
      const bar = y < height * 0.08;
      const divider = columns === 2 && Math.abs(x - width * 0.35) < 2;
      const [r, g, b] = bar ? rgb : divider ? [200, 200, 205] : [248, 248, 250];
      line.writeUInt8(r, 1 + x * 3);
      line.writeUInt8(g, 2 + x * 3);
      line.writeUInt8(b, 3 + x * 3);
    }
    rows.push(line);
  }
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width, 0);
  header.writeUInt32BE(height, 4);
  header.writeUInt8(8, 8); // bit depth
  header.writeUInt8(2, 9); // RGB
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk("IHDR", header),
    chunk("IDAT", deflateSync(Buffer.concat(rows))),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

function frame(stream: number, sequence: number, payload: Buffer): Buffer {
  const header = Buffer.alloc(16);
  header.writeUInt8(1, 0); // version
  header.writeUInt8(2, 1); // SimFrame
  header.writeUInt32BE(stream, 4);
  header.writeBigUInt64BE(BigInt(sequence), 8);
  return Buffer.concat([header, payload]);
}

type Fake = { socket: WebSocketRoute; started: string[]; stopped: number[]; shots: string[]; acts: any[] };

async function open(page: Page, jobs: JobInfo[]): Promise<Fake> {
  const fake = { started: [] as string[], stopped: [] as number[], shots: [] as string[], acts: [] as any[] } as Fake;
  const png = appScreen(8, 8, [0, 0, 0], 1);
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
    const reply = (id: number, result: unknown) => socket.send(JSON.stringify({ jsonrpc: "2.0", id, result }));
    const sim = (udid: string) => [cover, inner].find((s) => s.udid === udid);
    socket.onMessage((message) => {
      const call = typeof message === "string" ? JSON.parse(message) : null;
      switch (call?.method) {
        case "job.list":
          fake.socket = socket;
          return reply(call.id, jobs);
        case "node.info":
          // A paired Mac's target, so the toolbar offers the Duo.
          return reply(call.id, {
            name: "pc",
            version: "0.1.0",
            protocol_version: 1,
            os: "windows",
            arch: "x86_64",
            uptime_ms: 5000,
            targets: ["ios-sim"],
          });
        case "sim.stream.start":
          fake.socket = socket;
          fake.started.push(call.params.simulator);
          return reply(call.id, { stream: STREAMS[call.params.simulator], simulator: sim(call.params.simulator) });
        case "sim.stream.stop":
          fake.stopped.push(call.params.stream);
          return reply(call.id, null);
        case "sim.screenshot":
          fake.shots.push(call.params.simulator);
          return reply(call.id, { simulator: sim(call.params.simulator), png: png.toString("base64") });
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

const preview = (page: Page) => page.getByRole("region", { name: "Project panel" });

async function shoot(page: Page, name: string) {
  if (!SHOTS) return;
  for (const scheme of ["dark", "light"] as const) {
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
    await page.screenshot({ path: join(SHOTS, `duo-${name}-${scheme}.png`) });
  }
  await page.emulateMedia({ colorScheme: "dark", reducedMotion: "no-preference" });
}

test.use({ viewport: { width: 1200, height: 780 } });

test("a Duo run streams both simulators and folds between them", async ({ page }) => {
  const fake = await open(page, [duoRun()]);
  const pane = preview(page);
  await expect(pane.getByText("Emulated: iPhone SE 3 → cover · iPad mini → inner · layout only")).toBeVisible();
  await expect.poll(() => [...fake.started].sort()).toEqual([cover.udid, inner.udid]);
  await shoot(page, "connecting");

  // iPhone SE and iPad mini screens, at their own proportions (small, to
  // keep the test light; the frame letterboxes them).
  const phone = appScreen(75, 133, [52, 120, 246], 1);
  const pad = appScreen(113, 150, [52, 199, 89], 2);
  for (let i = 0; i < 3; i++) {
    await fake.socket.send(frame(STREAMS[cover.udid], i, phone));
    await fake.socket.send(frame(STREAMS[inner.udid], i, pad));
    await page.waitForTimeout(100);
  }

  // Unfolded by default: open tall, the inner display, the fold down the middle.
  const stage = pane.locator(".pv-duo-stage");
  await expect(stage).toHaveAttribute("data-display", "inner");
  await expect(pane.getByRole("img", { name: /iPad mini \(A17 Pro\) \(inner display\) screen/ })).toHaveAttribute(
    "src",
    /^blob:/,
  );
  await expect(pane.locator(".pv-duo-hinge")).toBeVisible();
  const book = (await pane.locator(".pv-duo-device").boundingBox())!;
  expect(book.height / book.width).toBeCloseTo((951 + 2 * 669 * 0.04) / (669 + 2 * 669 * 0.04), 1);
  await shoot(page, "open-tall");

  // Fold: the cover display, from the iPhone.
  await page.getByRole("region", { name: "Project panel", exact: true }).getByRole("button", { name: /^Fold iPhone Duo/ }).click();
  await expect(stage).toHaveAttribute("data-display", "cover");
  await expect(pane.getByRole("img", { name: /iPhone SE \(3rd generation\) \(cover display\) screen/ })).toHaveAttribute(
    "src",
    /^blob:/,
  );
  await expect(page.getByRole("region", { name: "Project panel", exact: true }).getByText("Cover display · iPhone SE (3rd generation)")).toBeVisible();
  await shoot(page, "closed");

  // Screenshots act on the display shown.
  await page.getByRole("region", { name: "Project panel", exact: true }).getByRole("button", { name: "Save screenshot" }).click();
  await expect.poll(() => fake.shots).toEqual([cover.udid]);

  // The shortcut unfolds again.
  await page.locator("body").click({ position: { x: 5, y: 400 } });
  await page.keyboard.press("ControlOrMeta+Shift+F");
  await expect(stage).toHaveAttribute("data-display", "inner");
  await page.getByRole("region", { name: "Project panel", exact: true }).getByRole("button", { name: "Save screenshot" }).click();
  await expect.poll(() => fake.shots).toEqual([cover.udid, inner.udid]);

  // Partially folded: the inner display as a book, each half turned.
  await pane.getByRole("combobox", { name: "Posture" }).selectOption("partially-folded");
  await expect(stage).toHaveAttribute("data-posture", "partially-folded");
  await expect
    .poll(() => pane.locator(".pv-duo-left").evaluate((el) => getComputedStyle(el).transform))
    .not.toBe("none");
  await shoot(page, "partially-folded");

  // Tent: the cover again.
  await pane.getByRole("combobox", { name: "Posture" }).selectOption("tent");
  await expect(stage).toHaveAttribute("data-display", "cover");
  await shoot(page, "tent");

  // The run ends: both streams stop.
  await fake.socket.send(
    JSON.stringify({
      jsonrpc: "2.0",
      method: "job.done",
      params: { job_id: "7", status: "cancelled", duration_ms: 1000, errors: 0, warnings: 0 },
    }),
  );
  await expect(page.getByRole("region", { name: "Project panel", exact: true }).getByText("Stopped")).toBeVisible();
  await expect.poll(() => [...fake.stopped].sort()).toEqual([81, 82]);
});

test("the toolbar offers the emulated iPhone Duo with an iOS target", async ({ page }) => {
  await open(page, []);
  // The run target is picked in the toolbar's Build settings, which show
  // with a tab open: a chat for a project.
  await page.getByPlaceholder("Add project").fill(testRepo(rigd.home));
  await page.getByPlaceholder("Add project").press("Enter");
  await workspace(page, "demo");
  const target = page.getByRole("combobox", { name: "Run target" });
  await expect(target.locator("option", { hasText: "iPhone Duo (emulated)" })).toHaveCount(1);
});

test("clicks on the Duo tap the display shown, through the letterbox", async ({ page }) => {
  const fake = await open(page, [duoRun()]);
  const pane = preview(page);
  await expect.poll(() => [...fake.started].sort()).toEqual([cover.udid, inner.udid]);
  const phone = appScreen(75, 133, [52, 120, 246], 1);
  const pad = appScreen(113, 150, [52, 199, 89], 2);
  for (let i = 0; i < 3; i++) {
    await fake.socket.send(frame(STREAMS[cover.udid], i, phone));
    await fake.socket.send(frame(STREAMS[inner.udid], i, pad));
    await page.waitForTimeout(100);
  }
  const stage = pane.locator(".pv-duo-stage");
  await expect(stage).toHaveAttribute("data-display", "inner");

  // Open tall: a point a quarter in from the left of the iPad's screen,
  // which sits letterboxed across both halves of the book.
  const img = pane.getByRole("img", { name: /inner display\) screen/ });
  const box = (await img.boundingBox())!;
  const scale = Math.min(box.width / 113, box.height / 150);
  const shown = { w: 113 * scale, h: 150 * scale };
  const left = box.x + (box.width - shown.w) / 2;
  const top = box.y + (box.height - shown.h) / 2;
  await expect(pane.getByRole("application", { name: /inner display/ })).toBeVisible();
  await page.mouse.click(left + shown.w * 0.25, top + shown.h * 0.75);
  await expect.poll(() => fake.acts.length).toBe(1);
  expect(fake.acts[0]).toMatchObject({ simulator: inner.udid, action: "tap", target: { relative: true } });
  expect(fake.acts[0].target.x).toBeCloseTo(0.25, 1);
  expect(fake.acts[0].target.y).toBeCloseTo(0.75, 1);

  // Typing goes to the display shown.
  await page.keyboard.type("hi");
  await expect.poll(() => fake.acts.at(-1)).toEqual({ simulator: inner.udid, action: "type", text: "hi" });

  // Folded: the cover's iPhone.
  await page.getByRole("region", { name: "Project panel", exact: true }).getByRole("button", { name: /^Fold iPhone Duo/ }).click();
  await expect(stage).toHaveAttribute("data-display", "cover");
  const phoneImg = pane.getByRole("img", { name: /cover display\) screen/ });
  const p = (await phoneImg.boundingBox())!;
  await page.mouse.click(p.x + p.width / 2, p.y + p.height / 2);
  await expect.poll(() => fake.acts.at(-1)?.simulator).toBe(cover.udid);
  expect(fake.acts.at(-1).target.x).toBeCloseTo(0.5, 1);
  expect(fake.acts.at(-1).target.y).toBeCloseTo(0.5, 1);

  // Partially folded: no flat screen to click.
  await pane.getByRole("combobox", { name: "Posture" }).selectOption("partially-folded");
  await expect(stage).toHaveAttribute("data-posture", "partially-folded");
  await expect(pane.getByRole("application")).toHaveCount(0);
});
