// Shared threads (decision 025) against a hub in memory: no rigd, agent,
// account or provider.
import { expect, test, type Browser, type Page } from "@playwright/test";
import { createServer, type ViteDevServer } from "vite";
import { ann, bea, SharedHub } from "./fixtures/shared-hub";
import type { ChatMember } from "../src/proto/ChatMember";

if (process.env.RIG_TEST_CHROMIUM) test.use({ launchOptions: { executablePath: process.env.RIG_TEST_CHROMIUM } });

let server: ViteDevServer;
let base: string;
test.beforeAll(async () => {
  server = await createServer({ root: process.cwd(), server: { port: 0, host: "127.0.0.1" } });
  await server.listen();
  const address = server.httpServer!.address();
  if (!address || typeof address === "string") throw new Error("No fixture server");
  base = `http://127.0.0.1:${address.port}`;
});
test.afterAll(() => server?.close());

const chatOf = (page: Page) => page.getByRole("region", { name: "Shared chat", exact: true });
const composer = (page: Page) => chatOf(page).getByLabel("Message", { exact: true });
const conversation = (page: Page) => chatOf(page).getByLabel("Conversation");

async function enter(page: Page, hub: SharedHub, member: ChatMember) {
  await hub.connect(page, member);
  await page.goto(`${base}/#token=fixture-token`);
  await page.getByRole("button", { name: "Show sidebar" }).click();
}

async function join(page: Page, hub: SharedHub, member: ChatMember) {
  await enter(page, hub, member);
  await page.getByRole("button", { name: /Fix the login screen/ }).click();
  await expect(chatOf(page).getByRole("list", { name: "Here now" }).getByRole("img", { name: `${member.name} (you)` })).toBeVisible();
}

/** Two members, each in a browser of their own, in one thread. */
async function together(browser: Browser, hub: SharedHub) {
  const contexts = [await browser.newContext(), await browser.newContext()];
  const [a, b] = [await contexts[0].newPage(), await contexts[1].newPage()];
  await join(a, hub, ann);
  await join(b, hub, bea);
  return { a, b, close: () => Promise.all(contexts.map((context) => context.close())) };
}

async function send(page: Page, text: string) {
  await composer(page).fill(text);
  await composer(page).press("Enter");
}

test("two members see each other, their names and the agent's answer", async ({ browser }) => {
  const hub = new SharedHub();
  const { a, b, close } = await together(browser, hub);
  await expect(chatOf(a).getByRole("img", { name: "Bea Cruz" })).toBeVisible();
  await composer(a).pressSequentially("Why does");
  await expect(chatOf(b).getByRole("status", { name: "Typing" })).toHaveText("Ann Lee is typing…");
  await expect(chatOf(a).getByRole("status", { name: "Typing" })).toHaveText("");
  await send(a, "Why does login fail?");
  await expect(chatOf(b).getByRole("status", { name: "Typing" })).toHaveText("");
  await expect(conversation(a)).toContainText("Ann Lee (you)");
  await expect(conversation(b)).toContainText("Ann Lee");
  await expect(conversation(b)).not.toContainText("(you)");
  await expect(conversation(b)).toContainText("Why does login fail?");
  hub.tool("c1", "grep -rn login src", "running");
  hub.tool("c1", "grep -rn login src", "done", "src/login.ts:1");
  hub.stream("x", "The token ");
  hub.stream("x", "**expired**.");
  for (const page of [a, b]) {
    await expect(conversation(page).locator("strong", { hasText: "expired" })).toBeVisible();
    await expect(conversation(page).getByText("Working…")).toBeVisible();
  }
  hub.end();
  await expect(conversation(b).getByText("Working…")).toHaveCount(0);
  await close();
});

test("waiting messages show to all and change only by their author", async ({ browser }) => {
  const hub = new SharedHub();
  const { a, b, close } = await together(browser, hub);
  await send(a, "First");
  await expect(chatOf(b).getByRole("button", { name: "Stop", exact: true })).toBeVisible();
  await send(b, "Second");
  await send(b, "Third");
  const queue = (page: Page) => chatOf(page).getByRole("region", { name: "Queue" });
  await expect(queue(a)).toContainText("2 messages waiting");
  await expect(queue(a)).toContainText("Bea Cruz");
  await expect(queue(a).getByRole("button")).toHaveCount(0);
  await queue(b).getByRole("button", { name: "Edit waiting message" }).first().click();
  await queue(b).getByRole("textbox").fill("Second, but better");
  await queue(b).getByRole("button", { name: "Save" }).click();
  await expect(queue(a)).toContainText("Second, but better");
  await queue(b).getByRole("button", { name: "Remove from queue" }).last().click();
  await expect(queue(a)).toContainText("1 message waiting");

  // A stop by anyone holds the queue until someone sets it going.
  await chatOf(b).getByRole("button", { name: "Stop", exact: true }).click();
  await expect(conversation(a)).toContainText("Bea Cruz stopped the agent.");
  await expect(queue(a)).toContainText("paused");
  await expect(conversation(a)).not.toContainText("Second, but better");
  await queue(a).getByRole("button", { name: "Run queue" }).click();
  await expect(conversation(a)).toContainText("Second, but better");
  await expect(queue(a)).toHaveCount(0);
  await close();
});

test("one member's answer settles an approval for all", async ({ browser }) => {
  const hub = new SharedHub();
  const { a, b, close } = await together(browser, hub);
  await send(a, "Clean up");
  hub.ask("rm -rf build \u202e#");
  const card = (page: Page) => chatOf(page).getByRole("region", { name: "Approval: Run a command" });
  await expect(card(a)).toContainText("rm -rf build \\u{202e}#");
  await card(b).getByRole("button", { name: "Allow once" }).click();
  for (const page of [a, b]) {
    await expect(card(page)).toHaveCount(0);
    await expect(conversation(page)).toContainText("Bea Cruz allowed");
  }
  hub.ask("curl example.com");
  await card(a).getByRole("button", { name: "Deny" }).click();
  await expect(conversation(b)).toContainText("Ann Lee denied");
  await close();
});

test("what uses one member's access is allowed by them alone", async ({ browser }) => {
  const hub = new SharedHub();
  const { a, b, close } = await together(browser, hub);
  await send(a, "Run it on my Mac");
  hub.ask("Run on ann-mac", ann);
  const card = (page: Page) => chatOf(page).getByRole("region", { name: "Approval: Run a command" });
  await expect(card(b)).toContainText("This uses Ann Lee's access, so only they can allow it.");
  await expect(card(b).getByRole("button", { name: "Allow once" })).toBeDisabled();
  await expect(card(b).getByRole("button", { name: "Deny" })).toBeEnabled();
  await card(a).getByRole("button", { name: "Allow once" }).click();
  await expect(conversation(b)).toContainText("Ann Lee allowed");
  await close();
});

test("an open chat stays and goes on when only the main connection drops", async ({ page }) => {
  const hub = new SharedHub();
  await join(page, hub, ann);
  await send(page, "Go");
  hub.say("One");
  await expect(conversation(page)).toContainText("One");
  await composer(page).fill("Half a sentence");
  hub.up = false;
  hub.cutMain(ann);
  const banner = page.getByRole("status", { name: "Connection" });
  await expect(banner).toContainText("Not connected to rigd");
  hub.say("Two");
  await expect(conversation(page)).toContainText("Two");
  await expect(page.getByText("rigd is not reachable")).toHaveCount(0);
  hub.up = true;
  await banner.getByRole("button", { name: "Try now" }).click();
  await expect(banner).toHaveCount(0);
  await expect(composer(page)).toHaveValue("Half a sentence");
  await expect(conversation(page).getByText("One", { exact: true })).toHaveCount(1);
  // The workspace works again over the new connection.
  await page.getByRole("button", { name: "New shared chat" }).click();
  await expect(page.getByRole("dialog", { name: "New shared chat" }).getByLabel("Project")).toHaveValue("/fixture/demo");
});

test("without an open chat a lost connection shows the offline screen", async ({ page }) => {
  const hub = new SharedHub();
  await enter(page, hub, ann);
  await expect(page.getByRole("button", { name: /Fix the login screen/ })).toBeVisible();
  hub.up = false;
  hub.cutMain(ann);
  await expect(page.getByText("rigd is not reachable")).toBeVisible();
});

test("a member saves a key, signs out, and signs in through the CLI", async ({ page }, info) => {
  const hub = new SharedHub(null);
  await enter(page, hub, ann);
  await page.getByRole("button", { name: "New shared chat" }).click();
  await page.getByRole("dialog", { name: "New shared chat" }).getByRole("button", { name: "Sign in" }).click();
  const dialog = page.getByRole("dialog", { name: "Your agent sign-ins" });
  const state = dialog.getByRole("status", { name: "Sign-in state" });
  await expect(state).toHaveText("Not signed in.");
  await dialog.getByLabel("OpenAI API key").fill("sk-secret");
  await dialog.getByRole("button", { name: "Save key" }).click();
  await expect(state).toContainText("Signed in with an API key");
  await expect(dialog.getByLabel("OpenAI API key")).toHaveValue("");
  await expect(page.locator("body")).not.toContainText("sk-secret");
  await dialog.getByRole("button", { name: "Sign out" }).click();
  await expect(state).toHaveText("Not signed in.");

  await dialog.getByLabel("Agent").selectOption("claude");
  await dialog.getByRole("button", { name: "Sign in with Claude Code itself" }).click();
  await expect(dialog.getByRole("link", { name: "Open login.example" })).toHaveAttribute("href", "https://login.example/device?user=1");
  await info.attach("sign-in", { body: await page.screenshot({ path: info.outputPath("sign-in.png") }), contentType: "image/png" });
  // Escape goes to the CLI, not to the dialog.
  await page.keyboard.press("Escape");
  await expect(dialog).toBeVisible();
  await page.keyboard.type("1234");
  await page.keyboard.press("Enter");
  await expect(state).toContainText("personal subscription");
  await expect(dialog.getByRole("group", { name: "Sign-in terminal" })).toHaveCount(0);

  await dialog.getByRole("button", { name: "Sign in with Claude Code itself" }).click();
  await dialog.getByRole("button", { name: "Cancel sign-in" }).click();
  await expect(dialog.getByRole("alert")).toContainText("did not finish");
});

test("a dropped connection comes back and misses nothing", async ({ page }) => {
  const hub = new SharedHub();
  await join(page, hub, ann);
  await send(page, "Go");
  hub.say("One");
  await expect(conversation(page)).toContainText("One");
  const seen = hub.events.length;
  hub.up = false;
  hub.cut(ann);
  await expect(chatOf(page).getByText("Connection lost. Reconnecting…")).toBeVisible();
  hub.say("Two");
  await send(page, "Written offline");
  await expect(conversation(page)).toContainText("Will be sent when reconnected");
  hub.up = true;
  await expect(conversation(page)).toContainText("Two");
  await expect(chatOf(page).getByText("Connection lost. Reconnecting…")).toHaveCount(0);
  await expect(chatOf(page).getByRole("region", { name: "Queue" })).toContainText("Written offline");
  await expect(conversation(page).getByText("One", { exact: true })).toHaveCount(1);
  const opens = hub.calls.filter((call) => call.method === "chat.open");
  expect(opens.at(-1)!.params.after_seq).toBe(seen);
});

test("a message whose reply was lost is not sent twice", async ({ page }) => {
  const hub = new SharedHub();
  await join(page, hub, ann);
  hub.loseNextReply = true;
  await send(page, "Only once");
  await expect.poll(() => hub.calls.filter((call) => call.method === "chat.send").length).toBe(2);
  await expect(conversation(page).getByText("Sending…")).toHaveCount(0);
  await expect(conversation(page).getByText("Only once")).toHaveCount(1);
  const keys = hub.calls.filter((call) => call.method === "chat.send").map((call) => call.params.key);
  expect(keys[0]).toBe(keys[1]);
});

test("a personal subscription is its owner's alone", async ({ browser }) => {
  const hub = new SharedHub();
  hub.login = "subscription";
  const { a, b, close } = await together(browser, hub);
  await expect(composer(b)).toBeDisabled();
  await expect(chatOf(b)).toContainText("runs on Ann Lee's personal subscription, so only they can send");
  await send(a, "Mine");
  await expect(conversation(b)).toContainText("Mine");
  await close();
});

test("failures and restarts are explained", async ({ page }) => {
  const hub = new SharedHub();
  await join(page, hub, ann);
  await send(page, "Go");
  await expect(conversation(page)).toContainText("Go");
  hub.end("failed");
  await expect(conversation(page)).toContainText("no usage left");
  await send(page, "Again");
  await expect(conversation(page)).toContainText("Again");
  hub.end("interrupted");
  await expect(conversation(page)).toContainText("The hub restarted while the agent was working.");
});

test("a thread one may no longer see says so and stops trying", async ({ page }) => {
  const hub = new SharedHub();
  await join(page, hub, ann);
  hub.gone = true;
  hub.cut(ann);
  await expect(chatOf(page).getByText("This thread is not available")).toBeVisible();
  await expect(composer(page)).toBeDisabled();
});

test("a new shared chat opens in a tab, and closing the tab keeps it", async ({ page }) => {
  const hub = new SharedHub(null);
  await enter(page, hub, ann);
  await page.getByRole("button", { name: "New shared chat" }).click();
  const dialog = page.getByRole("dialog", { name: "New shared chat" });
  await dialog.getByLabel("Agent").selectOption({ label: "Claude Code" });
  await dialog.getByLabel("Title (optional)").fill("Plan the release");
  await dialog.getByRole("button", { name: "Create shared chat" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(chatOf(page).getByRole("heading", { name: "Plan the release" })).toBeVisible();
  await expect(chatOf(page)).toContainText("Claude Code");
  expect(hub.calls.find((call) => call.method === "chat.create")!.params).toEqual({ project: "/fixture/demo", provider: "claude", title: "Plan the release" });
  await page.getByRole("button", { name: "Close shared chat tab" }).click();
  await expect(chatOf(page)).toHaveCount(0);
  await expect(page.getByRole("button", { name: /Plan the release/ })).toBeVisible();
});

test("without a hub nothing of shared chat shows", async ({ page }) => {
  await page.routeWebSocket("**/rpc", (socket) => socket.onMessage((raw) => {
    const { id, method } = JSON.parse(String(raw));
    const results: Record<string, unknown> = { auth: { protocol_version: 1 }, "project.list": [], "agent.list": [], "job.list": [], "node.list": { paired: [], discovered: [] } };
    const reply = method === "chat.list" ? { error: { code: -32601, message: "unknown method" } } : { result: results[method] ?? null };
    socket.send(JSON.stringify({ jsonrpc: "2.0", id, ...reply }));
  }));
  await page.goto(`${base}/#token=fixture-token`);
  await page.getByRole("button", { name: "Show sidebar" }).click();
  await expect(page.locator(".sidebar")).toBeVisible();
  await expect(page.getByText("Shared chats")).toHaveCount(0);
});

for (const scheme of ["dark", "light"] as const) {
  test(`the thread fits a ${scheme} and a narrow window`, async ({ page }, info) => {
    await page.emulateMedia({ colorScheme: scheme });
    const hub = new SharedHub();
    await join(page, hub, ann);
    await send(page, "Why does login fail?");
    await expect(conversation(page)).toContainText("Why does");
    hub.tool("c1", "grep -rn login src", "done", "src/login.ts:1");
    hub.tool("c2", "npm test -- login", "failed", "1 failed");
    hub.say("The session token **expired** before the redirect. I will add a refresh in `src/login.ts`.");
    hub.append({ kind: "message", message: { id: "b1", turn: "x", author: bea, text: "Please keep the old behaviour for guests." } });
    await send(page, "Then write a test for it");
    hub.ask("npm test -- login --coverage");
    await expect(chatOf(page).getByRole("button", { name: "Allow once" })).toBeVisible();
    for (const width of [1280, 420]) {
      await page.setViewportSize({ width, height: 860 });
      await info.attach(`${scheme}-${width}`, { body: await page.screenshot({ path: info.outputPath(`${scheme}-${width}.png`) }), contentType: "image/png" });
      const wide = await chatOf(page).evaluate((element) => element.scrollWidth - element.clientWidth);
      expect(wide).toBeLessThanOrEqual(0);
    }
  });
}
