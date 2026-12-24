// The Files panel's search with a real rigd: files by name and text in
// files, on the project's folder of a chat that has no worktree yet.
// With SHOTS=<folder>, also saves screenshots.

import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test, workspace } from "./panels";
import { startRigd, testRepo, type Rigd } from "./rigd";

let rigd: Rigd;
test.beforeAll(async () => { rigd = await startRigd(); });
test.afterAll(async () => { await rigd?.stop(); });

test("finds files by name and text, and opens them at the line", async ({ page }) => {
  await page.setViewportSize({ width: 1500, height: 860 });
  const repo = testRepo(rigd.home);
  for (const folder of ["src/screens", "build"]) mkdirSync(join(repo, folder), { recursive: true });
  writeFileSync(join(repo, ".gitignore"), "build/\n");
  writeFileSync(join(repo, "build", "LoginView.txt"), "let title = \"Sign in\"\n");
  const filler = Array.from({ length: 80 }, (_, i) => `// line ${i + 1}`).join("\n");
  writeFileSync(join(repo, "src", "screens", "LoginView.swift"), `${filler}\n    let title = "Sign in" // 🎉 sign in\n`);
  writeFileSync(join(repo, "src", "App.swift"), "// Shows LoginView first\nprint(\"SIGN IN\")\n");

  await page.goto(`${rigd.base}/#token=${rigd.token}`);
  await page.getByPlaceholder("Add project").fill(repo);
  await page.getByPlaceholder("Add project").press("Enter");
  await expect(page.locator(".project-name", { hasText: "demo" })).toBeVisible();
  await workspace(page, "demo");
  await page.locator("details.tb-configuration summary").click(); // closed again

  // The shortcut opens the panel, its tab and the box.
  await page.getByRole("button", { name: "Hide preview" }).click();
  await page.keyboard.press(process.platform === "darwin" ? "Meta+p" : "Control+p");
  const box = page.getByRole("textbox", { name: "Search files" });
  await expect(box).toBeFocused();
  const tree = page.getByLabel("Worktree files");
  await tree.getByRole("button", { name: "src" }).click();
  await expect(tree.getByRole("button", { name: "App.swift" })).toBeVisible();

  await box.fill("loginview");
  const results = page.getByLabel("Search results");
  const names = results.getByRole("region", { name: "Files by name" });
  const text = results.getByRole("region", { name: "Text in files" });
  await expect(names.getByRole("button")).toHaveText(["src/screens/LoginView.swift"]); // not the ignored one
  await expect(names.locator("mark")).toHaveText("LoginView");
  await expect(text.getByRole("status")).toHaveText("1 line in 1 file");
  await expect(tree).toBeHidden();

  await box.fill("sign in");
  await expect(text.getByRole("status")).toHaveText("2 lines in 2 files");
  const login = text.getByRole("group", { name: "src/screens/LoginView.swift" });
  await expect(login.locator("mark")).toHaveText(["Sign in", "sign in"]);
  if (process.env.SHOTS) await page.screenshot({ path: join(process.env.SHOTS, "files-search.png") });

  // Down goes to the first result, Enter opens it at its line.
  await box.press("ArrowDown");
  await page.keyboard.press("ArrowDown");
  await expect(login.getByRole("button")).toBeFocused();
  await page.keyboard.press("Enter");
  const viewer = page.getByLabel("File viewer");
  const target = viewer.locator('[data-line="81"].files-line-target');
  await expect(target).toContainText("let title");
  await expect(target).toBeInViewport();
  await expect(viewer.locator(".files-numbers")).toHaveText(/^1\n2\n[\d\n]+\n81$/);
  const [number, line] = await Promise.all([viewer.locator(".files-numbers").boundingBox(), target.boundingBox()]);
  // The number 81 is the last one, on the height of its line.
  expect(Math.abs(number!.y + number!.height - (line!.y + line!.height))).toBeLessThan(4);
  if (process.env.SHOTS) await page.screenshot({ path: join(process.env.SHOTS, "files-search-open.png") });

  await results.page().getByRole("button", { name: "Match case" }).click();
  await expect(text.getByRole("status")).toHaveText("1 line in 1 file");
  await page.getByRole("button", { name: "Regular expression" }).click();
  await box.fill("sign (in");
  await expect(text.getByRole("alert")).toContainText("Not a valid regular expression: unclosed group");
  await box.fill("S[iI][gG][nN] [iI][nN]");
  await expect(text.getByRole("status")).toHaveText("2 lines in 2 files");
  await box.fill("nowhere to be found");
  await expect(text.getByRole("status")).toHaveText("No matching text");

  // Escape shows the tree again, as it was.
  await box.press("Escape");
  await expect(box).toHaveValue("");
  await expect(tree.getByRole("button", { name: "App.swift" })).toBeVisible();
});
