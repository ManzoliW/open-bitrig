// The shared chat (decision 027) on a real hub, in the browser of a member
// and on a machine that joined. Claude Code is a stand-in: no model is asked.

import { chmodSync, mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { expect, test, type Page } from "@playwright/test";
import { freePort, local, startRigd, testRepo } from "./rigd";

test.skip(process.platform === "win32", "the stand-in is a shell script");

const CLAUDE = `#!/bin/sh
say() { printf '%s\\n' "$1"; }
case "$1 $2" in
"auth status")
  if [ -f "$CLAUDE_CONFIG_DIR/signed-in" ]; then say '{"loggedIn":true,"authMethod":"claude.ai"}'; else say '{"loggedIn":false}'; fi
  exit 0 ;;
"auth login")
  say 'Open https://login.example/device'
  printf 'Paste the code: '
  read -r code
  [ "$code" = 1234 ] && touch "$CLAUDE_CONFIG_DIR/signed-in"
  exit 0 ;;
"auth logout") rm -f "$CLAUDE_CONFIG_DIR/signed-in"; exit 0 ;;
--version*) say '2.1.358 (Claude Code)'; exit 0 ;;
esac
IFS= read -r init; IFS= read -r prompt
say '{"type":"system","subtype":"init","session_id":"s-1","permissionMode":"default"}'
say '{"type":"assistant","message":{"id":"msg_1","content":[{"type":"tool_use","id":"toolu_1","name":"Bash","input":{"command":"touch made.txt"}}]},"parent_tool_use_id":null}'
say '{"type":"control_request","request_id":"r-1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"touch made.txt"},"tool_use_id":"toolu_1"}}'
IFS= read -r answer
say '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"made","is_error":false}]},"parent_tool_use_id":null}'
say '{"type":"assistant","message":{"id":"msg_2","content":[{"type":"text","text":"The file is there."}]},"parent_tool_use_id":null}'
say '{"type":"result","subtype":"success","is_error":false,"session_id":"s-1"}'
cat > /dev/null
`;

const chatOf = (page: Page) => page.getByRole("region", { name: "Shared chat", exact: true });

test("a member signs in and chats, and a joined machine shows the same chat", async ({ page, browser }) => {
  test.setTimeout(120_000);
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(e.message));
  const user = mkdtempSync(join(tmpdir(), "rig-e2e-user-"));
  const bin = join(user, ".local", "bin");
  mkdirSync(bin, { recursive: true });
  writeFileSync(join(bin, "claude"), CLAUDE);
  chmodSync(join(bin, "claude"), 0o755);

  const port = await freePort();
  const hub = await startRigd(`[hub]\nenabled = true\nlisten = "127.0.0.1:${port}"\npublic_url = "http://127.0.0.1:${port}"\n`, { HOME: user });
  const laptop = await startRigd();
  try {
    const onHub = (method: string, params: unknown) => local(hub.base, hub.token, method, params);
    await onHub("project.open", { path: testRepo(hub.home) });
    await onHub("org.create", { name: "Acme", owner: "Olga" });
    await page.goto((await onHub("invite.create", {})).url);
    await page.getByLabel("Your name").fill("Ana");
    await page.getByRole("button", { name: "Join" }).click();
    await page.getByRole("button", { name: "Show sidebar" }).click();

    // Signing in through the CLI's own flow, then with a key instead.
    await page.getByRole("button", { name: "Your agent sign-ins" }).click();
    const dialog = page.getByRole("dialog", { name: "Your agent sign-ins" });
    const state = dialog.getByRole("status", { name: "Sign-in state" });
    await dialog.getByLabel("Agent").selectOption("claude");
    await expect(state).toHaveText("Not signed in.");
    await dialog.getByRole("button", { name: "Sign in with Claude Code itself" }).click();
    await expect(dialog.getByRole("link", { name: "Open login.example" })).toBeVisible();
    await page.keyboard.type("1234");
    await page.keyboard.press("Enter");
    await expect(state).toContainText("personal subscription");
    await dialog.getByRole("button", { name: "Sign out" }).click();
    await expect(state).toHaveText("Not signed in.");
    await dialog.getByLabel("Anthropic API key").fill("sk-ant-stand-in");
    await dialog.getByRole("button", { name: "Save key" }).click();
    await expect(state).toContainText("Signed in with an API key");
    await dialog.getByRole("button", { name: "Close" }).click();

    await page.getByRole("button", { name: "New shared chat" }).click();
    const create = page.getByRole("dialog", { name: "New shared chat" });
    await create.getByLabel("Agent").selectOption("claude");
    await create.getByLabel("Title (optional)").fill("Make a file");
    await create.getByRole("button", { name: "Create shared chat" }).click();
    await chatOf(page).getByLabel("Message", { exact: true }).fill("Please make it");
    await chatOf(page).getByLabel("Message", { exact: true }).press("Enter");
    const card = (on: Page) => chatOf(on).getByRole("region", { name: "Approval: Bash" });
    await expect(card(page)).toContainText("touch made.txt");

    // Someone else's machine joins; its own page has the hub's chat.
    const { code } = await onHub("invite.create", {});
    await local(laptop.base, laptop.token, "hub.join", { code, name: "Bea" });
    const other = await (await browser.newContext()).newPage();
    await other.goto(`${laptop.base}/#token=${laptop.token}`);
    await other.getByRole("button", { name: "Show sidebar" }).click();
    await other.getByRole("button", { name: /Make a file/ }).click();
    await expect(chatOf(other)).toContainText("Please make it");
    await expect(chatOf(page).getByRole("img", { name: "Bea", exact: true })).toBeVisible();
    await card(other).getByRole("button", { name: "Allow once" }).click();
    for (const one of [page, other]) {
      await expect(chatOf(one)).toContainText("Bea allowed");
      await expect(chatOf(one)).toContainText("The file is there.");
    }
    expect(errors).toEqual([]);
  } finally {
    await laptop.stop();
    await hub.stop();
  }
});
