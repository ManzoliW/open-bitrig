// Starts the workspace's debug rigd with its own home folder and port.

import { spawn, execFileSync, type ChildProcess } from "node:child_process";
import { mkdtempSync, readFileSync, writeFileSync, mkdirSync, existsSync, realpathSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createServer } from "node:net";

const root = resolve(import.meta.dirname, "..", "..");
const exe = process.platform === "win32" ? "rigd.exe" : "rigd";

export type Rigd = { base: string; token: string; home: string; stop: () => Promise<void> };

export function freePort(): Promise<number> {
  return new Promise((done, fail) => {
    const server = createServer();
    server.listen(0, "127.0.0.1", () => {
      const address = server.address();
      server.close(() =>
        typeof address === "object" && address ? done(address.port) : fail(new Error("no port")),
      );
    });
  });
}

/** `extra` is added to the end of its config.toml, `env` to its environment. */
export async function startRigd(extra = "", env: Record<string, string> = {}): Promise<Rigd> {
  // RIGD_BIN points at a rigd built elsewhere (for example the main
  // checkout's, from a git worktree that has not built its own).
  const binary = process.env.RIGD_BIN || join(root, "target", "debug", exe);
  if (!existsSync(binary)) {
    throw new Error(`${binary} is missing; run \`cargo build -p rigd\``);
  }
  // The long form: on Windows the temp folder can be a short 8.3 name
  // (RUNNER~1), and rigd reports paths in full.
  const home = realpathSync.native(mkdtempSync(join(tmpdir(), "rig-e2e-")));
  const port = await freePort();
  const ui = join(root, "app", "dist");
  // TOML basic strings take backslashes as escapes; literal strings do not.
  writeFileSync(
    join(home, "config.toml"),
    `[daemon]\nbind = "127.0.0.1"\nport = ${port}\nui_dir = '${ui}'\n[node]\nbind = "127.0.0.1"\ndiscovery = false\nport = ${await freePort()}\n${extra}`,
  );
  const child: ChildProcess = spawn(binary, ["--config", join(home, "config.toml")], {
    env: { ...process.env, ...env, RIG_HOME: home, RUST_LOG: "info" },
    stdio: ["ignore", "ignore", "pipe"],
  });
  let log = "";
  child.stderr?.on("data", (chunk) => (log += chunk));
  const base = `http://127.0.0.1:${port}`;
  for (let i = 0; ; i++) {
    if (child.exitCode !== null) throw new Error(`rigd exited:\n${log}`);
    try {
      if ((await fetch(base + "/")).ok) break;
    } catch {
      // Not listening yet.
    }
    if (i > 100) throw new Error(`rigd did not start:\n${log}`);
    await new Promise((r) => setTimeout(r, 100));
  }
  const token = readFileSync(join(home, "local-token"), "utf8").trim();
  return {
    base,
    token,
    home,
    stop: () =>
      new Promise((done) => {
        if (child.exitCode !== null) return done();
        child.once("exit", () => done());
        child.kill(process.platform === "win32" ? "SIGTERM" : "SIGINT");
      }),
  };
}

/** Calls rigd as a program of its own machine, as `rig` does. */
export async function local(base: string, token: string, method: string, params: unknown): Promise<any> {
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

/** A git repository with one commit. */
export function testRepo(home: string): string {
  const dir = join(home, "repos", "demo");
  mkdirSync(dir, { recursive: true });
  const git = (...args: string[]) =>
    execFileSync("git", ["-C", dir, "-c", "commit.gpgsign=false", "-c", "user.name=rig e2e", "-c", "user.email=e2e@example.invalid", ...args]);
  git("init", "-q");
  writeFileSync(join(dir, "README.md"), "demo\n");
  git("add", ".");
  git("commit", "-q", "-m", "init");
  return dir;
}
