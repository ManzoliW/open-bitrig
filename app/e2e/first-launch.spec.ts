// Run the real app entry point with an in-memory daemon and Tauri IPC fixture.
import { expect, test, type Page } from "@playwright/test";
import { createServer, type ViteDevServer } from "vite";
import type { DesktopFixture } from "./fixtures/visual";
import { chooseProject } from "./project-picker";

test.use({
  userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15",
  viewport: { width: 1200, height: 780 },
});
if (process.env.RIG_TEST_CHROMIUM) test.use({ launchOptions: { executablePath: process.env.RIG_TEST_CHROMIUM } });

let server: ViteDevServer;
let url: string;
test.beforeAll(async () => {
  server = await createServer({ root: process.cwd(), server: { host: "127.0.0.1", port: 0 } });
  await server.listen();
  const address = server.httpServer!.address();
  if (!address || typeof address === "string") throw new Error("No fixture server");
  url = `http://127.0.0.1:${address.port}/e2e/fixtures/visual.html`;
});
test.afterAll(async () => { await server?.close(); });

const button = (page: Page, name: string) => page.getByRole("button", { name, exact: true });
const radio = (page: Page, name: string) => page.getByRole("radio", { name, exact: true });
const heading = (page: Page, name: string) => page.getByRole("heading", { name, exact: true });
const draft = (page: Page) => page.getByLabel("Describe what you want to build");
const calls = (page: Page, name: string) =>
  page.evaluate(method => window.fixtureCalls.filter(call => call.method === method), name);

async function launch(page: Page, fixture: DesktopFixture = {}) {
  await page.addInitScript(options => {
    Object.defineProperty(navigator, "platform", { value: "MacIntel" });
    window.fixtureDesktop = options;
  }, fixture);
  await page.goto(url);
}

async function start(page: Page, fixture?: DesktopFixture) {
  await launch(page, fixture);
  await expect(heading(page, "Welcome to OpenBitRig")).toBeVisible();
  await button(page, "Get started").click();
  await expect(heading(page, "Your Mac")).toBeVisible();
}

async function chooseAgent(page: Page) {
  await button(page, "Continue").click();
  await expect(heading(page, "Choose your agent")).toBeVisible();
}

async function finish(page: Page) {
  await expect(heading(page, "Setup complete")).toBeVisible();
  const actions = await page.evaluate(() => window.fixtureCalls.map(call => call.method));
  expect(actions.filter(method => /^(codex\.|agent\.spawn|open_codex_login|plugin:notification\|request)/.test(method))).toEqual([]);
  await button(page, "Open workspace").click();
  await expect(draft(page)).toBeVisible();
}

test("skip via keyboard and stay in the workspace on relaunch", async ({ page }) => {
  await launch(page);
  await expect(heading(page, "Welcome to OpenBitRig")).toBeVisible();
  await expect(draft(page)).toHaveCount(0);
  const skip = button(page, "Set up later");
  for (let i = 0; i < 10; i++) {
    await page.keyboard.press("Tab");
    if (await skip.evaluate(element => element === document.activeElement)) break;
  }
  await expect(skip).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(draft(page)).toBeVisible();
  expect(await calls(page, "open_mac_settings")).toHaveLength(0);
  expect(await calls(page, "open_provider_guide")).toHaveLength(0);
  expect(await calls(page, "codex.start")).toHaveLength(0);
  await page.reload();
  await expect(draft(page)).toBeVisible();
  await expect(heading(page, "Welcome to OpenBitRig")).toHaveCount(0);
});

test("existing projects bypass setup and reconfiguration preserves the selected project and draft", async ({ page }) => {
  await launch(page, { existingProject: true });
  await expect(draft(page)).toBeVisible();
  await chooseProject(page, "/fixture/open-bitrig");
  await draft(page).fill("Keep this idea");
  await button(page, "Settings").click();
  await button(page, "Reopen setup").click();
  await expect(heading(page, "Welcome to OpenBitRig")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(heading(page, "Welcome to OpenBitRig")).toHaveCount(0);
  await expect(draft(page)).toHaveValue("Keep this idea");
  await expect(button(page, "Choose a project")).toHaveAttribute("data-project-path", "/fixture/open-bitrig");
  expect(await calls(page, "project.close")).toHaveLength(0);
});

test("the minimum window supports appearance choices, interrupted setup and no installed agent", async ({ page }) => {
  await page.setViewportSize({ width: 720, height: 480 });
  await page.emulateMedia({ colorScheme: "light", reducedMotion: "reduce" });
  await launch(page);
  const appearance = page.getByRole("radiogroup", { name: "Appearance" });
  await expect(appearance.getByRole("radio", { name: "System" })).toBeChecked();
  await radio(page, "Light").click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
  await radio(page, "System").click();
  await expect(page.locator("html")).not.toHaveAttribute("data-theme", /./);
  await radio(page, "Dark").click();
  await button(page, "Get started").click();
  await expect(heading(page, "Your Mac")).toBeVisible();
  await page.reload();
  await expect(heading(page, "Your Mac")).toBeVisible();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  await expect(button(page, "Continue")).toBeInViewport({ ratio: 1 });
  await chooseAgent(page);
  await expect(radio(page, "Codex")).toBeDisabled();
  await expect(radio(page, "Claude Code")).toBeDisabled();
  await expect(button(page, "Skip for now")).toBeInViewport();
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(720);
  await button(page, "Open Codex guide").click();
  expect(await calls(page, "open_provider_guide")).toEqual([{ method: "open_provider_guide", params: { provider: "codex" } }]);
  await button(page, "Skip for now").click();
  await finish(page);
  await page.reload();
  await expect(draft(page)).toBeVisible();
});

test("a rejected Settings link can be retried, and returning rechecks the Mac", async ({ page }) => {
  await start(page, { denySettings: true });
  const settings = button(page, "Open Files & Folders settings");
  await settings.click();
  await expect(page.getByRole("alert")).toBeVisible();
  await page.evaluate(() => { window.fixtureDesktop!.denySettings = false; });
  await settings.click();
  await expect(page.getByRole("alert")).toHaveCount(0);
  expect((await calls(page, "open_mac_settings")).map(call => call.params)).toEqual([{ pane: "files" }, { pane: "files" }]);
  const before = (await calls(page, "mac_setup_status")).length;
  expect(before).toBeGreaterThan(0);
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect.poll(async () => (await calls(page, "mac_setup_status")).length).toBeGreaterThan(before);
  await button(page, "Check again").click();
  await expect.poll(async () => (await calls(page, "mac_setup_status")).length).toBeGreaterThan(before + 1);
});

test("detection failure can be retried and an unversioned Claude installation works alone", async ({ page }) => {
  await start(page, { failDetection: true, providers: { codex: false, claude: true } });
  await chooseAgent(page);
  await expect(page.getByRole("alert")).toBeVisible();
  await page.evaluate(() => { window.fixtureDesktop!.failDetection = false; });
  await button(page, "Check again").click();
  await expect(radio(page, "Codex")).toBeDisabled();
  await expect(radio(page, "Claude Code")).toBeEnabled();
  await expect(page.getByText(/version (unknown|unavailable)|unknown version/i)).toBeVisible();
  await radio(page, "Claude Code").click();
  await button(page, "Continue").click();
  await finish(page);
  await expect(button(page, "Model")).toContainText("Claude");
  expect(await calls(page, "codex.start")).toHaveLength(0);
  await page.reload();
  await expect(button(page, "Model")).toContainText("Claude");
});

test("both versions are shown and the preferred agent can be changed", async ({ page }) => {
  await start(page, { providers: { codex: true, codex_version: "0.123.4", claude: true, claude_version: "2.1.42" } });
  await chooseAgent(page);
  await expect(page.getByText("0.123.4", { exact: false })).toBeVisible();
  await expect(page.getByText("2.1.42", { exact: false })).toBeVisible();
  await radio(page, "Claude Code").click();
  await expect(radio(page, "Claude Code")).toBeChecked();
  await radio(page, "Codex").click();
  await expect(radio(page, "Codex")).toBeChecked();
  await expect(radio(page, "Claude Code")).not.toBeChecked();
  await button(page, "Continue").click();
  await finish(page);
  expect(await calls(page, "codex.start")).toHaveLength(0);
  await button(page, "Connect Codex").click();
  await expect(button(page, "Model")).toContainText("Fixture model");
  expect(await calls(page, "codex.start")).toHaveLength(1);
});

test("an unavailable project list never preloads an agent", async ({ page }) => {
  await launch(page, { stallProjects: true });
  await expect(heading(page, "Welcome to OpenBitRig")).toBeVisible();
  await button(page, "Set up later").click();
  await expect(draft(page)).toBeVisible();
  expect(await calls(page, "codex.start")).toHaveLength(0);
});

test("tool access denied stays unknown and recovers without a permission prompt", async ({ page }) => {
  await start(page, { denyTools: true });
  await expect(page.getByRole("alert")).toContainText("Couldn’t check");
  await expect(button(page, "Git unknown. Open guide")).toBeEnabled();
  await page.evaluate(() => { window.fixtureDesktop!.denyTools = false; });
  await button(page, "Check again").click();
  await expect(page.getByRole("alert")).toHaveCount(0);
  await expect(page.getByText("Detected", { exact: true })).toBeVisible();
  expect(await calls(page, "open_mac_settings")).toHaveLength(0);
});

test("a pending recheck keeps the selection and a removed agent is not saved on resume", async ({ page }) => {
  await start(page, { providers: { codex: true, claude: true } });
  await chooseAgent(page);
  await radio(page, "Codex").focus();
  // Radix moves focus in the next task and checks the held key on focus.
  await page.keyboard.down("ArrowDown");
  await expect(radio(page, "Claude Code")).toBeFocused();
  await page.keyboard.up("ArrowDown");
  await expect(radio(page, "Claude Code")).toBeChecked();
  await page.evaluate(() => { window.fixtureDesktop!.holdDetection = true; });
  await button(page, "Check again").click();
  await expect(button(page, "Continue")).toBeDisabled();
  await expect(radio(page, "Claude Code")).toBeChecked();
  await page.reload();
  await expect(radio(page, "Claude Code")).toBeChecked();
  await button(page, "Continue").click();
  await expect(heading(page, "Setup complete")).toBeVisible();
  const reopened = await page.context().newPage();
  await page.close();
  await launch(reopened, { providers: { codex: false, claude: false } });
  await expect(reopened.getByRole("status").filter({ hasText: "couldn’t verify" })).toBeVisible();
  await finish(reopened);
  await expect(button(reopened, "Model")).not.toContainText("Claude");
  expect(await calls(reopened, "codex.start")).toHaveLength(0);
});
