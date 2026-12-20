import { expect, test } from "@playwright/test";
import { createServer, type ViteDevServer } from "vite";
import { chooseProject } from "./project-picker";

let server: ViteDevServer;
let base: string;
test.beforeAll(async () => {
  server = await createServer({ root: process.cwd(), server: { port: 0, host: "127.0.0.1" } });
  await server.listen();
  const address = server.httpServer!.address();
  if (!address || typeof address === "string") throw new Error("No fixture server");
  base = `http://127.0.0.1:${address.port}`;
});
test.afterAll(async () => { await server?.close(); });

test("workspace keeps chat usable and restores wide preferences across responsive modes", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.setViewportSize({ width: 1600, height: 800 });
  await page.addInitScript(() => {
    localStorage.setItem("rig.panel.sidebar", "open");
    localStorage.setItem("rig.panel.preview", "open");
  });
  await page.goto(`${base}/e2e/fixtures/visual.html?fixtureResponsive`);
  const workspace = page.locator(".workspace");
  await expect(workspace).toHaveAttribute("data-workspace-mode", "wide");
  await chooseProject(page, "/fixture/open-bitrig");
  await page.getByRole("button", { name: "Continue" }).click();
  const chat = page.locator(".agent-chat:visible");
  await chat.getByRole("button", { name: "Connect Codex" }).click();
  const draft = chat.getByLabel("Message", { exact: true });
  const send = chat.getByRole("button", { name: "Send message" });
  for (let index = 0; index < 5; index++) {
    await draft.fill(`Message ${index}: ${"long conversation content ".repeat(30)}`);
    await send.click();
    await expect(draft).toBeEnabled();
    await expect(chat.getByText("Fixture response:", { exact: false })).toHaveCount(index + 1);
  }
  await draft.fill("A draft to preserve while resizing");
  await page.getByRole("tab", { name: "Files", exact: true }).click();
  await expect(page.getByRole("tab", { name: "Files", exact: true })).toHaveAttribute("data-state", "active");

  // A narrower window leaves the most recently used panel visible without
  // persisting the automatic closure of the other one.
  await page.setViewportSize({ width: 900, height: 800 });
  await expect(workspace).toHaveAttribute("data-workspace-mode", "medium");
  await expect(page.locator("#preview-pane")).toBeVisible();
  await expect(page.getByRole("button", { name: "Show sidebar" })).toBeVisible();
  expect((await page.locator(".main").boundingBox())!.width).toBeGreaterThanOrEqual(520);
  await expect(draft).toHaveValue("A draft to preserve while resizing");
  await expect(chat.getByRole("button", { name: "Model", exact: true })).toBeVisible();
  await expect(chat.getByRole("button", { name: "Send message" })).toBeVisible();
  await page.getByRole("button", { name: "Show sidebar" }).click();
  await expect(page.getByRole("button", { name: "Hide sidebar" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Show preview" })).toBeVisible();
  await page.getByRole("button", { name: "Show preview" }).click();
  await expect(page.getByRole("button", { name: "Show sidebar" })).toBeVisible();
  await expect(page.getByRole("tab", { name: "Files", exact: true })).toHaveAttribute("data-state", "active");

  await page.setViewportSize({ width: 720, height: 480 });
  await expect(workspace).toHaveAttribute("data-workspace-mode", "compact");
  await expect(workspace).toHaveAttribute("data-compact-view", "chat");
  await expect(draft).toBeVisible();
  const history = chat.getByLabel("Conversation", { exact: true });
  const scrollTop = await history.evaluate(element => {
    element.scrollTop = Math.max(1, (element.scrollHeight - element.clientHeight) / 2);
    return element.scrollTop;
  });
  expect(scrollTop).toBeGreaterThan(0);
  const openPreview = page.getByRole("button", { name: "Show preview" });
  await openPreview.click();
  await expect(workspace).toHaveAttribute("data-compact-view", "preview");
  await expect(page.getByRole("tab", { name: "Files", exact: true })).toHaveAttribute("data-state", "active");
  for (const name of ["Preview", "Files", "Changes"]) {
    const box = await page.getByRole("tab", { name, exact: true }).boundingBox();
    expect(box).not.toBeNull();
    expect(box!.x).toBeGreaterThanOrEqual(0);
    expect(box!.x + box!.width).toBeLessThanOrEqual(720);
  }
  await expect(page.getByRole("button", { name: "Back to chat" })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(workspace).toHaveAttribute("data-compact-view", "chat");
  await expect(openPreview).toBeFocused();
  await expect(draft).toHaveValue("A draft to preserve while resizing");
  expect(await history.evaluate(element => element.scrollTop)).toBeCloseTo(scrollTop, 0);
  await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth)).toBe(true);
  const openSidebar = page.getByRole("button", { name: "Show sidebar" });
  await openSidebar.click();
  await expect(workspace).toHaveAttribute("data-compact-view", "sidebar");
  await page.keyboard.press("Escape");
  await expect(workspace).toHaveAttribute("data-compact-view", "chat");
  await expect(openSidebar).toBeFocused();

  await page.setViewportSize({ width: 1600, height: 800 });
  await expect(workspace).toHaveAttribute("data-workspace-mode", "wide");
  await expect(page.getByRole("button", { name: "Hide sidebar" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Hide preview" })).toBeVisible();
  await expect(page.getByRole("tab", { name: "Files", exact: true })).toHaveAttribute("data-state", "active");
  await expect(draft).toHaveValue("A draft to preserve while resizing");
  expect(await page.evaluate(() => [localStorage.getItem("rig.panel.sidebar"), localStorage.getItem("rig.panel.preview")])).toEqual(["open", "open"]);
});

test("narrowing keeps the last used sidebar and an oversized panel opens alone", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.setViewportSize({ width: 1400, height: 800 });
  await page.addInitScript(() => {
    localStorage.setItem("rig.panel.sidebar", "open");
    localStorage.setItem("rig.panel.preview", "open");
  });
  await page.goto(`${base}/e2e/fixtures/visual.html`);
  const workspace = page.locator(".workspace");
  await expect(workspace).toHaveAttribute("data-workspace-mode", "wide");
  // Interaction inside the panel, not just its toggle, counts as use.
  await page.locator(".workspace-side-panel--sidebar").getByText("Projects", { exact: true }).click();
  await page.setViewportSize({ width: 900, height: 800 });
  await expect(workspace).toHaveAttribute("data-workspace-mode", "medium");
  await expect(page.getByRole("button", { name: "Hide sidebar" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Show preview" })).toBeVisible();
  await page.setViewportSize({ width: 750, height: 700 });
  await expect(workspace).toHaveAttribute("data-workspace-mode", "medium");
  await page.getByRole("button", { name: "Show preview" }).click();
  await expect(workspace).toHaveAttribute("data-workspace-mode", "compact");
  await expect(workspace).toHaveAttribute("data-compact-view", "preview");
  await page.getByRole("button", { name: "Back to chat" }).click();
  await expect(workspace).toHaveAttribute("data-workspace-mode", "medium");
  await page.setViewportSize({ width: 1400, height: 800 });
  await expect(page.getByRole("button", { name: "Hide sidebar" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Hide preview" })).toBeVisible();
});

test("compact composer remains operable at 320 by 480", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.setViewportSize({ width: 320, height: 480 });
  await page.goto(`${base}/e2e/fixtures/visual.html?fixtureResponsive`);
  await expect(page.locator(".workspace")).toHaveAttribute("data-workspace-mode", "compact");
  await chooseProject(page, "/fixture/open-bitrig");
  await page.getByRole("button", { name: "Continue" }).click();
  const chat = page.locator(".agent-chat:visible");
  await chat.getByRole("button", { name: "Connect Codex" }).click();
  const message = chat.getByLabel("Message", { exact: true });
  await message.fill("Compact draft");
  const controls = [message, chat.getByRole("button", { name: "Model", exact: true }), chat.getByRole("button", { name: "Send message" })];
  for (const control of controls) {
    await expect(control).toBeVisible();
    const box = await control.boundingBox();
    expect(box).not.toBeNull();
    expect(box!.x).toBeGreaterThanOrEqual(0);
    expect(box!.x + box!.width).toBeLessThanOrEqual(320);
    expect(box!.y).toBeGreaterThanOrEqual(0);
    expect(box!.y + box!.height).toBeLessThanOrEqual(480);
  }
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth)).toBe(true);
  await controls[1].click();
  await page.keyboard.press("Escape");
  await controls[2].click();
  await expect(chat.getByText("Fixture response:", { exact: false })).toBeVisible();
});

test("resizing returns focus to chat when it hides the focused panel", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.setViewportSize({ width: 1400, height: 800 });
  await page.addInitScript(() => {
    localStorage.setItem("rig.panel.sidebar", "open");
    localStorage.setItem("rig.panel.preview", "open");
  });
  await page.goto(`${base}/e2e/fixtures/visual.html?fixtureResponsive`);
  await chooseProject(page, "/fixture/open-bitrig");
  await page.getByRole("button", { name: "Continue" }).click();
  const chat = page.locator(".agent-chat:visible");
  await chat.getByRole("button", { name: "Connect Codex" }).click();
  const message = chat.getByLabel("Message", { exact: true });
  await message.fill("Focus and draft stay in chat");

  await page.locator(".workspace-side-panel--sidebar").getByRole("button", { name: "Search" }).focus();
  await page.setViewportSize({ width: 600, height: 700 });
  await expect(message).toBeFocused();
  await expect(message).toHaveValue("Focus and draft stay in chat");
  await page.setViewportSize({ width: 1400, height: 800 });
  await page.getByRole("tab", { name: "Files", exact: true }).focus();
  await page.setViewportSize({ width: 600, height: 700 });
  await expect(message).toBeFocused();
  await page.setViewportSize({ width: 1400, height: 800 });
  await expect(message).toBeFocused();
  await page.getByRole("separator", { name: "Resize the sidebar" }).focus();
  await page.setViewportSize({ width: 600, height: 700 });
  await expect(message).toBeFocused();
  await page.setViewportSize({ width: 1400, height: 800 });

  // Closing preview is an explicit wide preference. Opening it temporarily in
  // compact mode must not leave focus in its hidden controls on expansion.
  await page.getByRole("button", { name: "Hide preview" }).click();
  await page.setViewportSize({ width: 600, height: 700 });
  await page.getByRole("button", { name: "Show preview" }).click();
  await page.getByRole("tab", { name: "Files", exact: true }).focus();
  await page.setViewportSize({ width: 1400, height: 800 });
  await expect(page.getByRole("button", { name: "Show preview" })).toBeVisible();
  await expect(message).toBeFocused();
  await expect(message).toHaveValue("Focus and draft stay in chat");
});
