# 003: Desktop app and web UI

Date: 2026-12-12 · Milestone: M3

## Decisions

- **One UI, three hosts.** `app/` is a Vite + React + TypeScript app. The
  same build (`app/dist`) runs in the Tauri window, is served by `rigd` at
  `/`, and runs under `npm run dev` (port 5173, which forwards `/rpc` to
  `rigd`). The UI only ever talks to `rigd`'s WebSocket; the Tauri shell has
  one command, `connection`, which returns the local URL and token.
- **rigd serves the UI from disk, not embedded.** `rigd` reads the folder
  named by `daemon.ui_dir`, else `ui/` next to its executable (the installed
  layout, M7), else the source tree's `app/dist`. Embedding would make every
  `cargo build` of `rigd` depend on Node; reading from disk also picks up
  `npm run build` without a restart. Without a built UI, `/` explains how to
  build it.
- **Tokens in the browser.** `rig ui` opens `http://127.0.0.1:7420/#token=…`.
  The fragment never reaches a server or a log; the page moves it to
  `localStorage` and removes it from the address bar. The served page never
  contains the token, so another site cannot read it. Anyone who can run
  programs as you can read `~/.rig/local-token` anyway.
- **DNS rebinding guard.** While `rigd` listens on loopback, every HTTP
  request (UI and `/rpc`) must be addressed to `127.0.0.1`, `localhost` or
  `[::1]`; anything else gets 403. Pages also get a strict CSP (scripts,
  styles and sockets from `rigd` only), `nosniff`, `no-referrer` and
  `frame-ancestors 'none'`.
- **Projects** are git repositories in a list saved to
  `~/.rig/projects.toml` (`project.open`, `project.list`, `project.close`,
  and `rig project open|list|close`). Opening any folder inside a repository
  stores the repository's main folder, the same path agents report as `repo`,
  so the UI groups agents under projects by plain string equality. M5 adds
  Xcode schemes to projects.
- **Typed calls from Rust.** `cargo test` writes `app/src/proto/methods.ts`,
  which maps every method name to its params and result types (and every
  notification to its params), next to the ts-rs types. The UI's
  `client.call("agent.spawn", …)` is checked against it, and CI fails if it
  is stale.
- **Terminals.** `@xterm/xterm` 6 with the fit and unicode11 addons, 5000
  lines of scrollback, DOM renderer. Each open tab keeps its terminal
  mounted; hidden tabs are not measured. Resizes are debounced (120 ms)
  because a reflow rescans the scrollback, and only real size changes reach
  `agent.resize`.
- **Replayed scrollback is never answered.** xterm.js answers queries it
  parses (cursor position, device attributes, colours). On attach, the
  scrollback is written with input switched off until xterm has parsed it,
  so replies to old queries are not typed into the live agent. Output that
  arrives before the attach reply is held and written after the scrollback.
- **Agent list by polling** every 2 s. A change notification would be
  nicer; it can come with the M4 node links, which need the same kind of
  push.
- **Separate Cargo workspace for the Tauri crate** (`app/src-tauri`, its own
  `Cargo.lock`): it needs WebView system libraries and a built UI, which the
  daemon crates and their CI must not depend on. CI builds it in its own job
  on all three OSes.
- **Folder picker** (UI overhaul, stream D): in the Tauri window "Add
  project" opens the system's folder dialog through the official
  `tauri-plugin-dialog` (crate and `@tauri-apps/plugin-dialog`, pinned to
  match Tauri 2.13; capability `dialog:allow-open` only). The page detects
  the window by `__TAURI_INTERNALS__` and loads the plugin on demand, so a
  browser keeps the typed-path input and never fetches it.
- **No StrictMode.** React's doubled effects in development would open two
  `rigd` connections and attach every terminal twice.

## Testing

- `crates/rigd/tests/web.rs`: UI serving, client routes, path traversal,
  the host check, and the project list (including agent `repo` matching).
- `app/e2e/agents.spec.ts` (Playwright + Chromium against a real `rigd`):
  token handoff, adding a project, starting a shell agent, typing, reloading
  and reattaching with scrollback, stopping; a wrong token is refused. Runs
  in CI on Windows, Linux and macOS.

## Reference repositories reviewed for M3

| Repository | Verdict | What we take |
| --- | --- | --- |
| [stablyai/orca](https://github.com/stablyai/orca) (MIT, Electron) | BORROW | Project → worktree sidebar with terminals in tabs; debounced fit-on-resize; never answering terminal queries found in replayed output. Later: headless-emulator snapshots for reattach instead of raw scrollback, WebGL renderer with DOM fallback, parking hidden terminals, chunked pastes. |
| [tw93/Pake](https://github.com/tw93/Pake) (GPL-3.0: ideas only, no code) | BORROW | Small release profile (`lto`, `codegen-units = 1`, `strip`, `opt-level = "s"`), `withGlobalTauri: false`, drag-and-drop off, a window background colour that avoids a white flash. Later (M7 installers): macOS overlay title bar, WebView2 bootstrapper in the Windows installer, `panic = "abort"` off macOS only. |
| [chenglou/pretext](https://github.com/chenglou/pretext) | SKIP | It measures and lays out text outside the DOM; all of our heavy text is inside xterm.js, which measures its own cell grid. Worth a look only if a long virtualized message list appears. |
