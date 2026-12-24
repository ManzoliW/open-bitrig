# 011: Packaging the desktop app (rigd inside, updates, releases)

Date: 2026-12-14 · After the UI overhaul (0.1.0-rc.5), stream E

## Goal

A tester downloads one installer, opens the app, and it works: no separate
rigd install, no token to paste.

## Decisions

### rigd is bundled with the app

- **A Tauri sidecar.** `bundle.externalBin: ["binaries/rigd"]` puts rigd
  next to the app's executable in every installer (Windows NSIS, macOS
  `.app`/`.dmg`, Linux AppImage/deb/rpm). Tauri wants it at
  `app/src-tauri/binaries/rigd-<target triple>[.exe]` (git-ignored).
- **`app/scripts/rigd-sidecar.mjs` (`npm run sidecar`) builds it.** Plain
  Node, no shell, so it works on Windows. It builds `crates/rigd` from the
  root workspace (release, with the web UI compiled in through
  `RIG_EMBED_UI` as the CLI release does, so the bundled rigd also serves
  the UI to `rig ui`), or debug when the Tauri CLI says so
  (`TAURI_ENV_DEBUG`), for the triple in `TAURI_ENV_TARGET_TRIPLE` (both
  Mac architectures joined with `lipo` for `universal-apple-darwin`).
  `RIGD_TARGET_DIR` optionally gives rigd its own Cargo target folder.
- **Wired into both Tauri commands.** `beforeBuildCommand` is
  `npm run build && npm run sidecar`, so `npm run tauri build` just works;
  `beforeDevCommand` is `npm run sidecar && npm run dev`, so **dev mode uses
  the sidecar too**: a debug rigd built from the working tree, copied next
  to `target/debug/rig-app.exe` by `tauri-build`. One code path for dev and
  installs; no special case for `target/debug/rigd.exe`.
- **Plain `cargo build`/`clippy`/`test` of `app/src-tauri` need no rigd.**
  `tauri-build` fails when a sidecar is missing, so `build.rs` writes an
  empty placeholder when there is none; the app reports an empty rigd as
  "this build of the app has no rigd" instead of trying to run it.

### The app starts rigd when nothing answers

`app/src-tauri/src/daemon.rs`, called from the UI's connection step
(`connection` then `start_rigd`, both Rust commands; the window gets no
shell or process permission):

1. If something accepts a TCP connection on `127.0.0.1:<daemon.port>`
   (from `~/.rig/config.toml`, 7420 by default), the app uses it: the
   user's own rigd, the one the CLI uses, or one an earlier app session
   started. **It never starts a second rigd.**
2. Otherwise it starts the bundled rigd with no arguments, so rigd reads the
   same config and rig home as always and binds where the config says
   (127.0.0.1 until a node is paired; token auth on every socket, as
   before). Its stdout and stderr go to **`<rig home>/logs/rigd.log`**
   (moved to `rigd.log.1` past 10 MB); its working folder is rig home.
3. The app polls the port every 100 ms for up to 20 s, then reads
   `local-token` as before. If rigd exits or does not answer, the error
   names the log and shows its last lines; the UI shows it with Retry.
   While waiting the UI says "Starting rigd…".

Detaching, per OS:

- **Windows:** `CREATE_NO_WINDOW` (rigd is a console program; with a hidden
  console its children, git, shells and agents, do not flash windows
  either), `CREATE_NEW_PROCESS_GROUP`, and `CREATE_BREAKAWAY_FROM_JOB` when
  the app's job object allows it (some launchers kill their job's processes
  when they close), else without.
- **Windows (and AppImage): rigd runs from a copy,
  `<rig home>/bin/rigd-<app version>.exe`.** Windows locks a running
  executable, so a rigd that outlives the app would block the next update
  and the uninstaller from replacing `rigd.exe`; an AppImage's files
  disappear when the app quits. The copy is per version, refreshed when the
  bundled file differs (a rebuilt dev rigd), and copies of other versions
  are deleted when not running. macOS and deb/rpm run the installed file.
- **macOS and Linux:** its own process group (a Ctrl+C in the terminal that
  ran `npm run tauri dev` does not stop it), and started through the user's
  login shell (`$SHELL -l -c 'exec "$0"' rigd`, for sh, bash, zsh, dash and
  ksh only) because an app started from the Dock or a launcher gets a bare
  `PATH`, and agents need the user's (Homebrew, `~/.local/bin`, claude).

### rigd keeps running when the app quits

**Decision: the app never stops rigd, including one it started.**

- Agents in rigd are the user's work: a coding agent half-way through a
  task, a build on the Mac, a run on the simulator. Closing a window must
  not kill them, any more than closing a browser tab that shows `rig ui`
  does.
- rigd is shared: the CLI, `rig mcp` (coding agents' tools) and browsers
  use the same one. The app cannot know whether they still need it.
- Reopening the app reattaches to everything still running (the UI already
  reattaches terminals with scrollback).
- The cost: a rigd process (a few MB of memory, idle) stays after the app
  closes. To stop it, end `rigd` in Task Manager / Activity Monitor /
  `pkill rigd`; it stops its agents on Ctrl+C. A "Stop rigd" command needs a
  shutdown call in the protocol; not added here.

### Updates

- **`tauri-plugin-updater` (2.14.1, rustls: no OpenSSL)**, endpoint
  `https://github.com/ManzoliW/open-bitrig/releases/latest/download/latest.json`,
  `requireSignedVersion: true` (the signature must name the version the
  feed announces, which blocks downgrade replays; every release is signed
  by the current CLI, so none predate it), Windows `installMode: passive`.
- **Rust commands, not the plugin's JS API.** `update_check` and
  `update_install` (`app/src-tauri/src/update.rs`); the plugin's own
  commands are not granted to the window, and no npm package is added.
- **UI:** a quiet check at startup; "Check for updates" in the palette;
  "Update available: Restart to update" in the status bar, which downloads,
  installs and restarts. rigd is not touched by an update (it runs from its
  own copy on Windows), so agents keep running; the new app uses the old
  rigd until rigd restarts. The status bar already shows rigd's version.
- **No key in the repository.** `plugins.updater.pubkey` is `""` in
  `tauri.conf.json`; with no key the app says "updates are not set up in
  this build" and never checks. `bundle.createUpdaterArtifacts` is `false`,
  so local `npm run tauri build` needs no private key;
  `src-tauri/tauri.updater.conf.json` turns it on in the release workflow
  only when the signing secret exists.

#### What the maintainer must do once to turn updates on

1. Generate the key pair (asks for a password; keep both safe, losing the
   private key means installed apps can never update again):

   ```sh
   cd app
   npm run tauri signer generate -- -w ~/.tauri/rig.key
   ```

   On Windows PowerShell: `npm run tauri signer generate -- -w "$env:USERPROFILE\.tauri\rig.key"`.
   It writes `rig.key` (private) and `rig.key.pub` (public).
2. Put the **contents of `rig.key.pub`** into `plugins.updater.pubkey` in
   `app/src-tauri/tauri.conf.json` and commit it. Apps built before this
   commit cannot update; the first signed release must be installed by
   hand.
3. Add two repository secrets (Settings » Secrets and variables » Actions,
   or `gh`):

   ```sh
   gh secret set TAURI_SIGNING_PRIVATE_KEY < ~/.tauri/rig.key
   gh secret set TAURI_SIGNING_PRIVATE_KEY_PASSWORD   # prompts for it
   ```
4. Optional, a signed local build: set `TAURI_SIGNING_PRIVATE_KEY` (the
   key's path or contents) and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`, then
   `npm run tauri build -- --config src-tauri/tauri.updater.conf.json`.

**Pre-releases get no updates from this feed.** GitHub's
`releases/latest` skips drafts and pre-releases, and dist marks `-rc` tags
as pre-releases. Testers on `0.1.0-rc.N` install each rc by hand until the
first non-rc release; after that, every stable release reaches them.

### Start at login

`tauri-plugin-autostart` (2.7.0; a registry Run key on Windows, a
LaunchAgent on macOS, an XDG autostart entry on Linux), off by default,
toggled by "Open rig at login" in the palette through an `autostart` Rust
command. It opens the app, which starts rigd if needed. Starting rigd itself
at login, without the app, is decision 021.

### Releases

- `release.yml` stays generated by dist (CLI and daemon archives); it
  creates the GitHub release for a `v*` tag. **`desktop-bundles.yml`** runs
  after it succeeds (or by hand for a tag) and uses
  `tauri-apps/tauri-action` (pinned to action-v1.0.0 by commit) to build
  NSIS (Windows), a universal `.app`/`.dmg` (macOS) and AppImage/deb/rpm
  (Linux), upload them to *that* release by id, with `.sha256` files and,
  when signed, the updater files and a merged `latest.json`. A second
  workflow creating its own (draft) release for the same tag would race
  dist's; and a draft is invisible to `releases/latest` anyway. To review
  before publishing, run dist with a draft setting or publish by hand.
- **No MSI.** `bundle.targets` lists `nsis`, not `msi`: WiX rejects
  versions such as `0.1.0-rc.5`, and one Windows installer keeps the
  updater feed unambiguous. NSIS installs per user (no admin prompt), like
  rig home.
- **Version.** `tauri.conf.json` sets no version, so Tauri uses
  `app/src-tauri/Cargo.toml`'s, which a test keeps equal to the root
  workspace's: bump both together. The tag, the installers' names and the
  updater's comparison then agree.

### App identity

`productName` `rig`, identifier `dev.rig.desktop`, window title `rig`.
The icons in `app/src-tauri/icons/` are placeholders to replace before a
public release (with `npm run tauri icon <1024px png>`). The installed
main binary keeps the crate's name, `rig-app.exe`, beside `rigd.exe` in
`%LOCALAPPDATA%\rig` (not on `PATH`), so it never shadows the `rig` CLI.

## Testing

- `app/src-tauri` unit tests: port probing, using an answering port without
  starting anything, copy naming and refresh, stale copies, log rotation
  and tail, the wait loop (ready, exit, timeout), login-shell choice, the
  updater key check, the shipped updater config, and the version check.
- By hand on Windows (see the stream E report): the NSIS installer with
  rigd inside, installed silently, starting rigd with no rigd running, the
  binding, the UI connecting, and rigd surviving the app.
- The release workflow is unverified until the first tag runs it.
