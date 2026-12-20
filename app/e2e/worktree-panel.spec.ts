// Real rigd and Git worktrees; Codex provider calls are inert fixtures.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "./panels";
import { startRigd, testRepo, type Rigd } from "./rigd";

// Files browsing is currently implemented only for Unix. Keep the real
// worktree integration test enabled on macOS and Linux until Windows has a
// safe file-opening implementation as well.
test.skip(process.platform === "win32", "Read-only worktree browsing is not yet supported on Windows");

let rigd: Rigd;
test.beforeAll(async () => { rigd = await startRigd(); });
test.afterAll(async () => { await rigd?.stop(); });

test("Files and Changes follow the active chat's real worktree", async ({ page }) => {
  const repo = testRepo(rigd.home);
  const worktrees: string[] = [];
  let thread = 0;
  await page.routeWebSocket(/\/rpc$/, socket => {
    const server = socket.connectToServer();
    const pending = new Set<number>();
    socket.onMessage(raw => {
      const request = JSON.parse(String(raw));
      const reply = (result: unknown) => socket.send(JSON.stringify({ jsonrpc: "2.0", id: request.id, result }));
      if (request.method === "codex.worktree.create") pending.add(request.id);
      if (request.method === "codex.start") return reply(null);
      if (request.method === "codex.account") return reply({ authenticated: true, auth_mode: "chatgpt" });
      if (request.method === "codex.models") return reply({ models: [{ id: "fixture", display_name: "Fixture" }], default_model: "fixture" });
      if (request.method === "codex.thread.start") return reply({ thread_id: `fixture-thread-${++thread}` });
      if (request.method === "codex.turn.start") {
        const turnId = `fixture-turn-${thread}`;
        reply({ turn_id: turnId });
        socket.send(JSON.stringify({ jsonrpc: "2.0", method: "codex.event", params: { kind: "completed", thread_id: request.params.thread_id, turn_id: turnId, text: null } }));
        return;
      }
      server.send(raw);
    });
    server.onMessage(raw => {
      if (typeof raw === "string") {
        const response = JSON.parse(raw);
        if (pending.delete(response.id) && response.result?.path) worktrees.push(response.result.path);
      }
      socket.send(raw);
    });
  });

  await page.setViewportSize({ width: 1400, height: 900 });
  await page.goto(`${rigd.base}/#token=${rigd.token}`);
  await page.getByPlaceholder("Add project").fill(repo);
  await page.getByPlaceholder("Add project").press("Enter");
  const project = page.locator(".sb-row", { has: page.locator(".project-name", { hasText: "demo" }) });
  await expect(project).toBeVisible();

  for (let i = 0; i < 2; i++) {
    await project.hover();
    await page.getByRole("button", { name: "New chat for demo" }).click();
    await expect(page.getByLabel("Choose a project")).toHaveAttribute("data-project-path", repo);
    await page.getByRole("button", { name: "Continue" }).click();
    await page.getByRole("tab", { name: "Files", exact: true }).click();
    await expect(page.getByText("Files will appear when this chat has a worktree.")).toBeVisible();
    await page.locator(".agent-chat:visible").getByRole("button", { name: "Connect Codex", exact: true }).click();
    const message = page.locator(".agent-chat:visible").getByLabel("Message", { exact: true });
    await expect(message).toBeEnabled();
    await message.fill(`Worktree fixture ${i + 1}`);
    await page.locator(".agent-chat:visible").getByRole("button", { name: "Send message" }).click();
    await expect.poll(() => worktrees.length).toBe(i + 1);
    if (i === 0) {
      await page.getByRole("tab", { name: "Changes", exact: true }).click();
      const clean = page.locator(".changes .panel-empty-header");
      await expect(clean).toContainText("No changes yet");
      await expect(clean).toContainText("Changes in this worktree will appear here.");
      await page.getByRole("tab", { name: "Preview", exact: true }).click();
      // The inactive Changes tab must not consume half of the flex layout.
      await expect(page.locator('#preview-pane [role="tabpanel"]').filter({ has: page.locator('.changes') })).toBeHidden();
      const previewEmpty = page.locator('#preview-pane [data-state="active"] .panel-empty-header');
      await expect(previewEmpty).toContainText("No app running");
      const previewBox = (await previewEmpty.boundingBox())!;
      const panelBox = (await page.locator('#preview-pane').boundingBox())!;
      expect(Math.abs(previewBox.y + previewBox.height / 2 - (panelBox.y + panelBox.height / 2))).toBeLessThan(3);
      await page.getByRole("tab", { name: "Files", exact: true }).click();
      const viewer = page.getByLabel("File viewer");
      const empty = viewer.locator(".panel-empty-header");
      await expect(empty).toContainText("No file selected");
      const outer = await viewer.boundingBox();
      const inner = await empty.boundingBox();
      expect(outer).not.toBeNull();
      expect(inner).not.toBeNull();
      expect(Math.abs((inner!.x + inner!.width / 2) - (outer!.x + outer!.width / 2))).toBeLessThan(3);
      expect(Math.abs((inner!.y + inner!.height / 2) - (outer!.y + outer!.height / 2))).toBeLessThan(3);
      let tree = (await page.getByLabel("Worktree files").boundingBox())!;
      expect(inner!.y).toBeGreaterThanOrEqual(tree.y + tree.height - 1);
      // A short window may need to shift the empty state down: it must remain
      // fully below the tree rather than overlapping the file list.
      await page.setViewportSize({ width: 720, height: 480 });
      const compact = (await empty.boundingBox())!;
      tree = (await page.getByLabel("Worktree files").boundingBox())!;
      expect(compact.y).toBeGreaterThanOrEqual(tree.y + tree.height - 1);
      await page.setViewportSize({ width: 1400, height: 900 });
      // Repeated navigation must not leave a hidden tab with layout geometry.
      await page.getByRole("tab", { name: "Changes", exact: true }).click();
      await page.getByRole("tab", { name: "Preview", exact: true }).click();
      for (const inactive of await page.locator('#preview-pane [role="tabpanel"][data-state="inactive"]').all()) {
        await expect(inactive).toBeHidden();
        expect(await inactive.boundingBox()).toBeNull();
      }
      const afterRepeat = (await previewEmpty.boundingBox())!;
      const panelAfterRepeat = (await page.locator('#preview-pane').boundingBox())!;
      expect(Math.abs(afterRepeat.y + afterRepeat.height / 2 - (panelAfterRepeat.y + panelAfterRepeat.height / 2))).toBeLessThan(3);
    }
    writeFileSync(join(worktrees[i], "README.md"), `demo\nunique-worktree-${i + 1}\n`);
    writeFileSync(join(worktrees[i], `only-${i + 1}.txt`), `File from chat ${i + 1}\n`);
  }

  expect(worktrees[0]).not.toBe(worktrees[1]);
  const tabs = page.getByRole("button", { name: "Chat · demo", exact: true });
  const changes = page.getByRole("tab", { name: "Changes", exact: true });
  const files = page.getByRole("tab", { name: "Files", exact: true });
  const diff = page.getByLabel("Diff of README.md");
  const viewer = page.getByLabel("File viewer");

  await changes.click();
  await expect(diff).toContainText("unique-worktree-2");
  await expect(diff).not.toContainText("unique-worktree-1");
  // Keep a real worktree diff and an unsent draft across all three layouts.
  const draft = page.locator(".agent-chat:visible").getByLabel("Message", { exact: true });
  await expect(draft).toBeEnabled();
  await draft.fill("Unsent draft while reviewing this diff");
  const workspaceSurface = page.locator(".workspace");
  await expect(workspaceSurface).toHaveAttribute("data-workspace-mode", "wide");
  if (process.env.RIG_RESPONSIVE_SHOTS) await page.screenshot({ path: join(process.env.RIG_RESPONSIVE_SHOTS, "workspace-wide.png") });
  await page.setViewportSize({ width: 900, height: 800 });
  await expect(workspaceSurface).toHaveAttribute("data-workspace-mode", "medium");
  await expect(diff).toContainText("unique-worktree-2");
  await expect(draft).toHaveValue("Unsent draft while reviewing this diff");
  if (process.env.RIG_RESPONSIVE_SHOTS) await page.screenshot({ path: join(process.env.RIG_RESPONSIVE_SHOTS, "workspace-medium.png") });
  await page.setViewportSize({ width: 600, height: 700 });
  await expect(workspaceSurface).toHaveAttribute("data-workspace-mode", "compact");
  await page.getByRole("button", { name: "Show preview" }).click();
  await expect(diff).toContainText("unique-worktree-2");
  if (process.env.RIG_RESPONSIVE_SHOTS) await page.screenshot({ path: join(process.env.RIG_RESPONSIVE_SHOTS, "workspace-compact.png") });
  await page.getByRole("button", { name: "Back to chat" }).click();
  await expect(draft).toHaveValue("Unsent draft while reviewing this diff");
  if (process.env.RIG_RESPONSIVE_SHOTS) await page.screenshot({ path: join(process.env.RIG_RESPONSIVE_SHOTS, "workspace-compact-chat.png") });
  await page.setViewportSize({ width: 1400, height: 900 });
  await expect(workspaceSurface).toHaveAttribute("data-workspace-mode", "wide");
  await expect(diff).toContainText("unique-worktree-2");
  await diff.getByRole("button", { name: "Open file at line 2" }).click();
  await expect(viewer).toContainText("unique-worktree-2");
  await expect(viewer.locator('[data-line="2"].files-line-target')).toHaveText("unique-worktree-2");
  await page.setViewportSize({ width: 600, height: 700 });
  await expect(workspaceSurface).toHaveAttribute("data-workspace-mode", "compact");
  await page.getByRole("button", { name: "Show preview" }).click();
  await expect(viewer.locator('[data-line="2"].files-line-target')).toHaveText("unique-worktree-2");
  await page.getByRole("button", { name: "Back to chat" }).click();
  await page.setViewportSize({ width: 1400, height: 900 });
  await expect(viewer.locator('[data-line="2"].files-line-target')).toHaveText("unique-worktree-2");
  await expect(page.getByLabel("Worktree files").getByRole("button", { name: "only-2.txt" })).toBeVisible();
  await expect(page.getByLabel("Worktree files").getByRole("button", { name: "only-1.txt" })).toHaveCount(0);

  await tabs.nth(0).click();
  await expect(viewer).not.toContainText("unique-worktree-2");
  await expect(page.getByLabel("Worktree files").getByRole("button", { name: "README.md" })).toBeVisible();
  await expect(page.getByLabel("Worktree files").getByRole("button", { name: "only-1.txt" })).toBeVisible();
  await expect(page.getByLabel("Worktree files").getByRole("button", { name: "only-2.txt" })).toHaveCount(0);
  await page.getByLabel("Worktree files").getByRole("button", { name: "README.md" }).click();
  await expect(viewer).toContainText("unique-worktree-1");
  await changes.click();
  await expect(diff).toContainText("unique-worktree-1");
  await expect(diff).not.toContainText("unique-worktree-2");

  await tabs.nth(1).click();
  await expect(diff).toContainText("unique-worktree-2");
  await expect(diff).not.toContainText("unique-worktree-1");
  await files.click();
  await expect(viewer).not.toContainText("unique-worktree-1");
  await page.getByRole("tab", { name: "Preview", exact: true }).click();
  await expect(page.getByText("No app running")).toBeVisible();
});
