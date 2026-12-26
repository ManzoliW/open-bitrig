// An invite link in a browser, on a real hub: join, land in the workspace,
// see the members, and lose the connection when removed.

import { expect, test } from "@playwright/test";
import { freePort, startRigd } from "./rigd";

/** Calls rigd as a program of its own machine, as `rig` does. */
async function local(base: string, token: string, method: string, params: unknown): Promise<any> {
  const socket = new WebSocket(`${base.replace("http", "ws")}/rpc`);
  const replies = new Map<number, (reply: any) => void>();
  socket.onmessage = (event) => {
    const reply = JSON.parse(String(event.data));
    replies.get(reply.id)?.(reply);
  };
  await new Promise((done) => (socket.onopen = done));
  const call = (id: number, method: string, params: unknown) =>
    new Promise<any>((done) => {
      replies.set(id, done);
      socket.send(JSON.stringify({ jsonrpc: "2.0", id, method, params }));
    });
  await call(1, "auth", { token });
  const reply = await call(2, method, params);
  socket.close();
  if (reply.error) throw new Error(`${method}: ${reply.error.message}`);
  return reply.result;
}

test("an invite link signs a member in until they are removed", async ({ page }) => {
  const port = await freePort();
  const rigd = await startRigd(`[hub]\nenabled = true\nlisten = "127.0.0.1:${port}"\n`);
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(e.message));
  try {
    const hub = (method: string, params: unknown) => local(rigd.base, rigd.token, method, params);
    await hub("org.create", { name: "Acme", owner: "Olga" });
    const { url } = await hub("invite.create", {});

    await page.goto(url);
    await expect(page.getByRole("heading", { name: /^Join the hub/ })).toBeVisible();
    expect(page.url(), "the code left the address bar").not.toContain("rig1");
    await page.getByLabel("Your name").fill("Ana");
    await page.getByRole("button", { name: "Join" }).click();
    await expect(page.locator(".workspace")).toBeVisible();
    expect(new URL(page.url()).pathname).toBe("/");

    await page.keyboard.press("ControlOrMeta+k");
    await page.getByPlaceholder("Search projects, agents").fill("members");
    await page.getByText("Members and machines").click();
    const dialog = page.getByRole("dialog", { name: "Acme" });
    await expect(dialog.getByText("Ana (you)")).toBeVisible();
    await expect(dialog.getByText("Olga")).toBeVisible();
    await expect(dialog.getByRole("button", { name: "Invite someone" })).toHaveCount(0);
    await page.screenshot({ path: test.info().outputPath("org.png") });

    // The same link again: it is spent.
    const other = await page.context().browser()!.newPage();
    await other.goto(url);
    await other.getByLabel("Your name").fill("Eve");
    await other.getByRole("button", { name: "Join" }).click();
    await expect(other.getByRole("alert")).toContainText("Ask for a new one");
    await other.close();

    await hub("member.remove", { member: "Ana" });
    await expect(page.getByText("access removed")).toBeVisible();
    expect(errors).toEqual([]);
  } finally {
    await rigd.stop();
  }
});
