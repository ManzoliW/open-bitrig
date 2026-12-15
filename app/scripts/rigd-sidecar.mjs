#!/usr/bin/env node
// Builds rigd (crates/rigd in the root workspace) and copies it to
// app/src-tauri/binaries/rigd-<target triple>[.exe], where Tauri's
// `bundle.externalBin` expects it. See docs/decisions/011-packaging.md.
//
// `npm run tauri build` and `npm run tauri dev` run it (beforeBuildCommand,
// beforeDevCommand); it also runs on its own: `npm run sidecar`.
//
// - Profile: release, unless the Tauri CLI says this is a debug build
//   (TAURI_ENV_DEBUG=true: `tauri dev`, `tauri build --debug`) or
//   `--debug` is passed.
// - Target: TAURI_ENV_TARGET_TRIPLE (set by the Tauri CLI for --target),
//   else `--target <triple>`, else the host's. For universal-apple-darwin
//   it builds both Mac architectures and joins them with `lipo`.
// - Release builds compile the web UI (app/dist) into rigd, as the CLI
//   release does (RIG_EMBED_UI, decision 007), so the bundled rigd also
//   serves the UI to browsers (`rig ui`).
//
// - RIGD_TARGET_DIR, when set, is the Cargo target folder for rigd (the
//   app's own build may use another one through CARGO_TARGET_DIR).
//
// Plain Node, no shell: it runs the same on Windows, macOS and Linux.

import { execFileSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, statSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const appDir = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const rootDir = resolve(appDir, "..");
const binariesDir = join(appDir, "src-tauri", "binaries");

const args = process.argv.slice(2);
const flag = (name) => args.includes(name);
const option = (name) => {
  const i = args.indexOf(name);
  return i >= 0 ? args[i + 1] : undefined;
};

const debug = flag("--debug") || (!flag("--release") && process.env.TAURI_ENV_DEBUG === "true");
const profile = debug ? "debug" : "release";
const host = hostTriple();
const triple = option("--target") || process.env.TAURI_ENV_TARGET_TRIPLE || host;
const cargoEnv = { ...process.env };
if (process.env.RIGD_TARGET_DIR) cargoEnv.CARGO_TARGET_DIR = process.env.RIGD_TARGET_DIR;

function run(cmd, cmdArgs, env = cargoEnv) {
  console.log(`> ${cmd} ${cmdArgs.join(" ")}`);
  execFileSync(cmd, cmdArgs, { cwd: rootDir, stdio: "inherit", env });
}

function hostTriple() {
  const out = execFileSync("rustc", ["-vV"], { encoding: "utf8" });
  const line = out.split(/\r?\n/).find((l) => l.startsWith("host: "));
  if (!line) throw new Error("`rustc -vV` printed no host triple");
  return line.slice("host: ".length).trim();
}

function targetDir() {
  const out = execFileSync("cargo", ["metadata", "--format-version", "1", "--no-deps"], {
    cwd: rootDir,
    env: cargoEnv,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  return JSON.parse(out).target_directory;
}

const exe = (t) => (t.includes("windows") ? ".exe" : "");

/** Builds rigd for one target triple; returns the binary's path. */
function build(t) {
  const cargoArgs = ["build", "-p", "rigd", "--locked"];
  if (!debug) cargoArgs.push("--release");
  // An explicit --target puts the output under target/<triple>/; leave it
  // out for the host so the build shares target/<profile>/ with `cargo build`.
  if (t !== host) cargoArgs.push("--target", t);
  const env = { ...cargoEnv };
  const dist = join(appDir, "dist");
  if (!debug) {
    if (!existsSync(join(dist, "index.html"))) {
      throw new Error(`${dist} has no index.html: run \`npm run build\` first`);
    }
    env.RIG_EMBED_UI = dist;
  }
  run("cargo", cargoArgs, env);
  const dir = t === host ? join(targetDir(), profile) : join(targetDir(), t, profile);
  return join(dir, "rigd" + exe(t));
}

mkdirSync(binariesDir, { recursive: true });
const out = (t) => join(binariesDir, `rigd-${t}${exe(t)}`);

if (triple === "universal-apple-darwin") {
  const parts = ["aarch64-apple-darwin", "x86_64-apple-darwin"].map((t) => {
    const bin = build(t);
    // Tauri builds each architecture separately before joining them, and
    // each of those builds looks for its own sidecar.
    copyFileSync(bin, out(t));
    return bin;
  });
  run("lipo", ["-create", "-output", out(triple), ...parts]);
} else {
  copyFileSync(build(triple), out(triple));
}

const size = (statSync(out(triple)).size / 1024 / 1024).toFixed(1);
console.log(`rigd (${profile}) -> ${out(triple)} (${size} MB)`);
