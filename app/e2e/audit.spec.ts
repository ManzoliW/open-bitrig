// The drawer's Audit tab with a real rigd: known store problems of the
// project whose chat is shown, then a second audit after a fix.
// With SHOTS=<folder>, also saves a screenshot.

import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { expect, test, workspace } from "./panels";
import { startRigd, testRepo, type Rigd } from "./rigd";

const example = resolve(import.meta.dirname, "..", "..", "examples", "HelloRigAndroid", "app");
let rigd: Rigd;

test.beforeAll(async () => {
  rigd = await startRigd();
});

test.afterAll(async () => {
  await rigd?.stop();
});

test("the audit lists store problems with their fixes, and sees them fixed", async ({ page }) => {
  await page.setViewportSize({ width: 1500, height: 820 });
  const repo = testRepo(rigd.home);
  const main = join(repo, "app", "src", "main");
  mkdirSync(main, { recursive: true });
  const script = readFileSync(join(example, "build.gradle.kts"), "utf8");
  const gradle = join(repo, "app", "build.gradle.kts");
  writeFileSync(gradle, script.replace("targetSdk = 36", "targetSdk = 30"));
  writeFileSync(join(main, "AndroidManifest.xml"), readFileSync(join(example, "src", "main", "AndroidManifest.xml")));

  await page.goto(`${rigd.base}/#token=${rigd.token}`);
  await page.getByPlaceholder("Add project").fill(repo);
  await page.getByPlaceholder("Add project").press("Enter");
  await expect(page.locator(".project-name", { hasText: "demo" })).toBeVisible();
  await workspace(page, "demo");
  await page.locator("details.tb-configuration summary").click(); // closed again

  // Without any build, the tab is there and says what it does.
  const drawer = page.locator("section.drawer");
  await drawer.getByRole("tab", { name: "Audit" }).click();
  await expect(drawer).toContainText("only reads the project's files");
  await drawer.getByRole("button", { name: "Run audit" }).click();

  await expect(drawer.getByRole("status")).toHaveText("1 error, 1 warning, 2 notes");
  await expect(drawer.locator(".issue-file-name")).toHaveText(["build.gradle.kts", "AndroidManifest.xml"]);
  const first = drawer.locator(".issue").first();
  await expect(first).toContainText("the app targets API level 30");
  await expect(first).toContainText("Set targetSdk to 36 or higher");
  await expect(first.locator("a.issue-row")).toHaveAttribute("href", /^vscode:\/\/file\/.*app\/build\.gradle\.kts:12$/);
  await expect(drawer.locator(".issue.info")).toHaveCount(2);
  await expect(drawer.getByRole("button", { name: "Send 2 issues to agent" })).toBeVisible();
  if (process.env.SHOTS) await page.screenshot({ path: join(process.env.SHOTS, "audit.png") });

  writeFileSync(gradle, script);
  await drawer.getByRole("button", { name: "Audit again" }).click();
  await expect(drawer.getByRole("status")).toHaveText("1 warning, 2 notes");
  await expect(drawer).toContainText("a store can still refuse the app");
});
