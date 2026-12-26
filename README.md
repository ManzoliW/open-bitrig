# rig

Code on any OS, build Apple apps on a paired Mac.

rig lets you write code and run coding agents on a Windows, Linux or macOS
computer while a Mac on your network builds and runs the iOS or macOS app,
with the simulator streamed back. See [docs/PRD.md](docs/PRD.md) for the plan.

> **Status:** v0.1 release candidate (milestone M7). Agents run in their own
> git worktrees; a paired Mac builds, runs and screens the app; coding agents
> drive it all through `rig mcp`.

## Install

rig has two programs: `rigd`, the daemon (one on every machine), and `rig`,
the command line and MCP server. Install both on the computer you code on
and on the Mac:

```sh
# macOS and Linux
curl -fsSL https://raw.githubusercontent.com/ManzoliW/open-bitrig/main/scripts/install.sh | sh
```

```powershell
# Windows (PowerShell)
irm https://raw.githubusercontent.com/ManzoliW/open-bitrig/main/scripts/install.ps1 | iex
```

The script takes the newest release (a release candidate until v0.1.0 is
out), checks its checksums, and says where the programs went: where they were
before, else `~/.local/bin`, on Windows `%LOCALAPPDATA%\Programs\rig`. **Run
it again to upgrade**; your settings stay. For a certain version or folder, see
`sh -s -- --help` in place of `sh`; the
[releases](https://github.com/ManzoliW/open-bitrig/releases) also have plain
archives.

The desktop app has its own installers on the release page
(`-setup.exe` on Windows, `.dmg` on macOS, `.deb`, `.rpm` or
`.AppImage` on Linux) with `rigd` inside: it starts `rigd` when none is
running and leaves it running when you quit, so agents keep working
(docs/decisions/011-packaging.md).

**On a server, for you and your friends:** [docs/SELF-HOSTING.md](docs/SELF-HOSTING.md)
goes from an empty VPS to a hub, with or without Docker.

The Mac needs Xcode (rig uses yours; it never downloads Xcode, SDKs or
simulators) and, to run apps, the iOS platform: Xcode › Settings ›
Components, or `xcodebuild -downloadPlatform iOS`.

## Set up

1. Start `rigd` on both machines and leave it running: in a terminal, or at
   every login with `rig service install` (see below). It stays on localhost
   until a machine is paired.
2. On the Mac: `rig pair`, which prints a one-time code.
3. On the computer you code on: `rig node add <mac name or IP> <code>`, then
   `rig node list` shows it connected.
4. Try it: `rig build path/to/app` and `rig run path/to/app` (see below), or
   `rig ui` for the app in your browser.

On a Mac that sleeps, run `rigd` under `caffeinate -i rigd` while you work, or
install it with `--keep-awake`.

### Start rigd at login

```sh
rig service install                # at every login, and now if none is running
rig service install --keep-awake   # a Mac build node: it does not sleep by itself
rig service status                 # whether it is set up and running, and its log
rig service install --at-boot      # Linux: also before you log in
rig service restart                # after an upgrade; stops its agents
rig service uninstall              # stops it, with its agents, and removes it
```

It needs no administrator rights: a LaunchAgent on macOS, a systemd user unit
on Linux, the user's Run key on Windows (no console window). On macOS and
Linux, install it from a terminal where your agents work: it copies that
terminal's `PATH` and Android, Java and Xcode variables, so run it again
(then `restart`) after changing them. API keys are not copied; add one with
`--env NAME`. A `rigd` that already runs is left alone, and the service waits
while another has the port. The log is `~/.rig/logs/rigd-service.log`. It is
new, and not yet tried on real logins: see
[docs/decisions/021-start-at-login.md](docs/decisions/021-start-at-login.md).

### Back up

```sh
rig backup                         # settings, pairing, tokens and chats, in one file here
rig restore rig-backup-<time>.tar.zst   # while rigd is stopped
```

It works while `rigd` runs. The file holds this machine's keys: keep it
private. Projects and agents' worktrees are not in it.

Testing the release candidate: see [docs/TESTERS.md](docs/TESTERS.md) (install, pair, try HelloRig and the agent tools, report problems).

## Coding agents (MCP)

`rig mcp` gives an agent the tools `build`, `run`, `screenshot`, `logs`,
`simulators`, `stop` and `audit`, and for the running app `snapshot`, `tap`,
`fill`, `type`, `scroll` and `wait`. Register it in the project's folder;
paths in arguments and errors are relative to it.

```sh
claude mcp add rig -- rig mcp                  # Claude Code
codex mcp add rig -- rig mcp                   # Codex
```

Other MCP clients: the command is `rig mcp` on stdio. A typical loop: the
agent edits Swift code, calls `build`, gets errors such as
`HelloRig/ContentView.swift:8:13: error: Cannot find 'Txt' in scope`, fixes
them, then calls `run` and `screenshot` to look at the result, and
`snapshot` and `tap` to try it (see "Driving the app" below). `rigd` must
be running and a Mac paired; the tools say so when not. For foldable
layouts, `run` takes `device: "iphone-duo"` and `screenshot` takes
`display: "cover"` or `"inner"` (see below).

### Skills

Task guides that teach an agent to work with these tools: port a screen
between SwiftUI and Jetpack Compose (both ways), or test an app from a
plain-language scenario.

```sh
rig skills list
rig skills install                             # this project, Claude Code and Codex
rig skills install --user --agent claude       # all your projects
```

They go to `.claude/skills` (Claude Code) and `.agents/skills` (Codex). Run it
again after updating rig; files you changed are kept unless you pass
`--force`.

## Build from source

You need Rust stable (install it with [rustup](https://rustup.rs)), and
Node.js 24 for the UI.

```sh
cargo build
cargo run -p rig-cli -- --help     # the `rig` CLI
cargo run -p rigd -- --version     # the daemon
```

Release binaries end up in `target/release/` after `cargo build --release`.

The web UI and desktop app live in `app/`:

```sh
cd app
npm ci
npm run build          # app/dist, which rigd serves at /
npm run tauri dev      # the desktop app, with live reload (builds a debug rigd to bundle)
npm run tauri build    # an installer with rigd inside, in app/src-tauri/target/release/bundle
```

The desktop app needs the platform's WebView: WebView2 on Windows (part of
Windows 11), WebKit on macOS, and on Linux `libwebkit2gtk-4.1-dev`,
`libgtk-3-dev` and `librsvg2-dev`.

On Windows a running program's file is locked, so stop `rigd` before
rebuilding, or install a copy for daily use with
`cargo install --path crates/rigd` and `cargo install --path crates/rig-cli`
(they go to `~/.cargo/bin`).

## Run

```sh
cargo run -p rigd           # start the daemon (Ctrl-C stops it)
cargo run -p rig-cli -- status
```

## Start a new app

```sh
rig new "My App" --id com.you.myapp                      # SwiftUI, in MyApp/
rig new "My App" --template android --id com.you.myapp   # Kotlin
rig run MyApp                                            # Android: --target android-emu
```

The folder must be new or empty (give another one after the name). rig makes
it a git repository unless it is inside one. See
[docs/decisions/022-templates-and-skills.md](docs/decisions/022-templates-and-skills.md).

## App and browser

Open the desktop app (it starts `rigd` if needed), or start `rigd` and run `rig ui` to open the same UI
in your browser, signed in (`rig ui --print` shows the address instead; it
holds your token).

The window has a toolbar (project, source, scheme, device, Debug/Release,
**Run**, **Build**, **Stop**), projects and their agents and builds on the
left, agent terminals and builds in tabs in the middle with a drawer of
issues and logs below, the running app's screen on the right, and this
machine and the paired Macs in the status bar.

On first launch, the macOS app checks for Git, Xcode and local agents.
You can choose Codex for chat, Claude Code for a terminal, or **Set up later**.
Official guides open in your browser. OpenBitRig never runs an installer.
Use **Settings → Reopen setup** (⌘, opens Settings) to change your choice
without closing projects. See [macOS setup and limits](docs/decisions/024-macos-first-launch.md).

- **Projects:** add a git repository with the folder button (the desktop app
  opens a folder picker; in a browser, paste its path).
- **Agents:** **+ Agent** starts Claude Code, Codex or a shell in its own
  worktree. Each agent's tab has **Terminal** and **Changes**: the diff of
  everything it did since it started, with **Commit**, **Merge into
  &lt;branch&gt;** (refused while either checkout has uncommitted changes; a
  conflict is aborted and its files listed), **Open PR** (with `gh`) and
  **Discard…**. **Stop** ends an agent's process; closing a tab only detaches.
- **Needs you:** an agent that rings the terminal bell, sends a notification,
  goes quiet after working, or exits gets a bell on its row and tab, a count
  in the window title, and (once turned on) a desktop notification.
- **Fix loop:** **Source** in the toolbar builds an agent's worktree instead
  of the main checkout, and **Fix with agent** on a failed build sends its
  errors to the agent's terminal (or starts Claude Code with them).
- **Build output:** issues grouped by file (click to open the line in VS
  Code), the build log and the app's own log, with search; Ctrl+J shows or
  hides the drawer, and it opens by itself when a build fails.
- **Files:** the chat's worktree (or, before it has one, the project's
  folder) in the right panel, read-only. Ctrl+P searches it: files by name
  and text in files, with match case and regular expressions. What git
  ignores is not searched
  ([docs/decisions/023-files-and-search.md](docs/decisions/023-files-and-search.md)).
- **Preview:** the newest run's simulator, live, in a device frame, with
  zoom, **Save** and **Copy**.
- **Keys:** Ctrl+K opens the command palette (everything above, plus theme,
  notifications, open at login and updates), Ctrl+R runs, Ctrl+Shift+B builds,
  Ctrl+. stops, Ctrl+P searches files (Cmd on a Mac).

Projects can also be managed from the CLI:

```sh
rig project open path/to/repo
rig project list
rig project close path/to/repo
```

## Pairing a Mac and syncing

Run `rigd` on both machines. On the Mac:

```sh
rig pair          # prints a one-time code, valid for 10 minutes
```

On the PC (or any other machine):

```sh
rig node add mac.local ABCD-EFGH-IJKL-MNOP   # host or IP, and the code
rig node list                                # link state, and Macs found on the LAN
rig sync                                     # push this repo; only changed files go
```

The Mac only opens its node port (TCP 7421, TLS) while a code waits or once a
machine is paired; allow it through the Mac's firewall if it is on. The code
carries part of the Mac's certificate fingerprint, so `rig node add` refuses
to talk to anything else; after pairing, the PC pins the full fingerprint.
Synced copies live on the Mac in `~/.rig/sync/<pc>/<project>/tree`. Files
ignored by `.gitignore` or `.rigignore` stay on the PC. Through Tailscale,
use the Mac's Tailscale name or IP as the host.

Any machine can be the other end: pair one with an Android SDK and its
emulators run your app too. A Mac with Xcode builds its own projects with
nothing paired. rig uses the only machine that can do the work; when several
can, name one with `--node` (this one by its own name). Each machine does one
Apple and one Android build at a time and the others wait their turn. See
[docs/decisions/026-android-on-other-machines.md](docs/decisions/026-android-on-other-machines.md).

## Building on the Mac

On the Mac, or from the PC with a Mac paired (the folder holds the
`.xcodeproj`, `.xcworkspace` or `Package.swift`, and from a PC is inside a
git repository):

```sh
rig project schemes examples/HelloRig    # xcodebuild -list, on the Mac
rig build examples/HelloRig              # sync, build, stream the log here
rig build . -s MyApp -d ios -c Release   # scheme, destination, configuration
```

`rig build` syncs what changed, runs the Mac's own `xcodebuild`, and prints
its log as it comes. Errors and warnings are read from the result bundle and
printed at the end as `path:line:col: error: message`, with paths on this
machine. Ctrl-C cancels the build on the Mac. The exit code is 0 only when
the build succeeded. Left out, the scheme is the only one (or the one named
like the project), the configuration is Debug, and the destination is any iOS
simulator if the iOS platform is installed in Xcode, else the Mac (`-d ios`
and `-d macos` are short for those).

In the app, **Build** (Ctrl+B) starts the same thing; each build opens in a
tab with its log, and its issues fill the drawer below. Builds started from
the CLI or by agents show up in the list too.

## Running on a simulator

```sh
rig sim list                            # simulators and emulators, and whose they are
rig run examples/HelloRig               # build, install, launch; stream its output
rig run . -d "iPhone 17" --detach       # pick a simulator; return once it launches
rig shot -o screen.png                  # PNG of the running simulator
rig logs -f                             # the newest build or run's log
rig stop                                # stop the run (or cancel the build)
```

`rig run` builds for an iOS simulator while booting it, then installs and
launches the app. The app's `print` output follows the build log. Ctrl-C
or `rig stop` stops the app (a stopped run is not an error: `rig run` exits
0); running the project again replaces the earlier run. Left
out, the simulator is a booted iPhone, else the newest iPhone. The Mac needs
the iOS platform: Xcode › Settings › Components, or
`xcodebuild -downloadPlatform iOS`.

For Android, `examples/HelloRigAndroid` is the matching sample app (see its README).

In the app, **Run** (Ctrl+R) does the same, and the preview pane shows the
simulator's screen live (a few frames a second, when it changes).

### Driving the app

rig reads the running app's screen as accessibility elements and acts
on them, from the CLI, from agents (MCP) and from the preview:

```sh
rig snapshot                            # one line per element, with refs
#   text "Hello, rig!" [ref=e1]
#   button "Tapped 0 times" [ref=e3]
#   textfield "Your name" id="name" [ref=e4]
rig tap e3                              # by ref, or by the text it shows:
rig tap "Tapped 0 times"
rig fill --id name --text Ada           # replace a field's text
rig press return                        # return, delete, tab, space, escape
rig type "more text"                    # into the focused field
rig scroll down                         # in the largest scroll view (or --in e7)
rig wait "Hello, Ada!" --timeout 10     # until it shows (or --gone)
```

In the app's preview, a click taps where it lands, typing goes to the
focused field and the wheel scrolls (on an iPhone Duo, in the display shown,
while it lies flat).

**iOS.** It works on any Mac, including an old
Intel one, and also where the simulator draws its screen black. rig loads
a small helper into the Debug app it runs, which does all this through
UIKit's accessibility calls (switching accessibility on, as UI tests do);
your code doesn't change. Limits: only
the app's own windows (no system alerts or keyboard), default actions
rather than touches (no long press or drag). Off with
`ui_control = false` under `[node]` on the Mac. See
[docs/decisions/014-sim-input.md](docs/decisions/014-sim-input.md).

**Android.** The same commands work on emulators and on phones plugged in
with USB debugging on, through your own `adb` (`uiautomator dump` and `input`),
with nothing added to the app. This is new and has not run on a real device
yet; please report what you see. What differs:

- It reads and drives whatever is in front, other apps and system dialogs
  included. A phone is only picked by itself when a run is going on it, and
  other machines can't see or use one unless the machine it is plugged into
  sets `share_phones = true` under `[node]`.
- `--id` is the view's resource id (`save` for `R.id.save`), `--at` is in
  pixels, as in `rig shot`, and `rig press back` goes back.
- Typing takes one line of plain ASCII: `José` or an emoji is refused.
- A snapshot takes a second or more, and fails while an animation plays.

`ui_control = false` under `[node]` on the machine they are on turns it off. See
[docs/decisions/020-android-ui-control.md](docs/decisions/020-android-ui-control.md).

### iPhone Duo layouts, on any Mac

Apple's foldable iPhone Duo can only be simulated with Xcode 27.1 on Apple
silicon. rig emulates its **layout** on any Mac with Xcode 26, Intel
included: `--duo` runs one build on two simulators at once, a small iPhone
for the cover display (compact width) and an iPad mini for the inner
display (regular width), picking them from the Mac's simulators or creating
`rig Duo cover` / `rig Duo inner`.

```sh
rig run examples/HelloRigDuo --duo      # both apps' output, prefixed [cover] / [inner]
rig shot --display inner -o open.png    # the unfolded screen (default: cover)
```

In the app, pick **iPhone Duo (emulated)** as the run target: the preview
shows a foldable frame with both streams; **Fold / Unfold** (Ctrl+Shift+F,
or the palette) switches between the cover and the inner display, and the
posture list adds partially folded and tent. Agents get the same through
MCP (`run` with `device: "iphone-duo"`, `screenshot` with `display`). It is
an approximation: size classes match, hinge events and the Duo-only iOS
27.1 APIs are not emulated. See
[docs/decisions/012-duo-emulation.md](docs/decisions/012-duo-emulation.md).

### Old Macs

On Macs too old for current macOS (such as a 2012 MacBook Pro with an Intel
HD 4000, running it through a patcher), the simulator runs apps but its
screen is black or garbled, on iOS 26 and iOS 17 alike: the GPU cannot drive
it. Turn on the **CPU-drawn preview** in that Mac's `~/.rig/config.toml`:

```toml
[node]
cpu_preview = true
```

Then restart its `rigd`. On each run, rig builds a small helper with that Mac's
Xcode (once) and loads it into the Debug app. Your code doesn't change. The
app draws its own windows on the CPU, and the preview, `rig shot` and MCP
screenshots show those frames, Duo runs included. Not shown: the status
bar, the keyboard and anything drawn with Metal (games, maps, video). See
[docs/decisions/013-cpu-preview.md](docs/decisions/013-cpu-preview.md).

## Checking a project before a store upload

```sh
rig audit examples/HelloRig   # or an Android project, or a folder with both
# examples/HelloRig/HelloRig.xcodeproj/project.pbxproj: error: the app has no app icon [ios.icon]
#   fix: ...
```

It reads the project's files on this machine, with no Mac and no store
account, for problems that commonly get an app refused at upload or rejected:
versions, IDs, icons, SDK levels, usage descriptions, the privacy manifest,
permissions, placeholder text and local URLs. It exits with 1 when there are
errors (`--strict`: warnings too) and 2 when it could not run; `--json`
prints the report. The web UI has it in the drawer's Audit tab. "No known
problems found" does not mean a store will accept the app. All checks and
their sources: [docs/decisions/019-project-audit.md](docs/decisions/019-project-audit.md).

## Agents

Each agent runs in a real terminal inside its own git worktree, so several
agents can work on one repository without touching each other's files.

```sh
cd path/to/your/repo
rig agent new --cmd claude                         # branch rig/claude-1
rig agent new --cmd codex --branch fix/login -a    # pick a branch, attach now
rig agent new --cmd claude -- --model opus         # arguments after --
rig agent list
rig agent attach 1                                 # Ctrl-] detaches
rig agent stop 1                                   # the worktree is kept
```

Worktrees go in `~/.rig/worktrees/<repo>-<hash>/<branch>`. A new branch starts
from `HEAD` (or `--base <commit>`); an existing branch is checked out. When an
agent's work is done, commit and merge it from its **Changes** view in the
app (or **Discard…** it, which removes the worktree and branch), or by hand:
merge its branch as usual and `git worktree remove <path>`. Stopping `rigd`
stops every agent.

Agents get `rigd`'s environment minus the markers of whatever tool `rigd` was
started in (Claude Code, Orca, VS Code, the terminal itself), so start `rigd`
wherever is convenient.

The desktop app checks for the Codex and Claude executables in `rigd`'s
environment; finding one does not mean it is signed in or that every model is
available. On macOS it also checks `~/.local/bin` and the standard Homebrew
directories. Installations outside these locations must be on the daemon's
`PATH`. On Windows, detection currently checks for `.exe` binaries; npm `.cmd`
shims are not yet supported by the automatic launcher.

## Tokens

The first start of `rigd` creates `~/.rig/local-token`, the token local
clients use to log in, and `~/.rig/tokens.toml`, which holds only hashes of
accepted tokens. Both are readable only by you. Delete them to issue a new
token.

## Protocol

Clients talk to `rigd` over one WebSocket at `ws://127.0.0.1:7420/rpc` using
JSON-RPC 2.0. The first message must be
`{"jsonrpc":"2.0","id":1,"method":"auth","params":{"token":"…"}}`; anything
else closes the socket. Binary messages carry a 16-byte header (see
`crates/rig-proto/src/frame.rs`). The Rust types in `crates/rig-proto` are the
source of truth; `cargo test` writes their TypeScript copies to `app/src/proto/`.

## Checks

The same checks run in CI on Windows, Linux and macOS, which also fails if
`app/src/proto/` differs from what `cargo test` generates:

```sh
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test

cd app
npm run typecheck && npm test && npm run build
npx playwright install chromium   # once
npm run e2e                       # real rigd + Chromium; needs `cargo build -p rigd`
```

## Configuration

`rig` and `rigd` read `~/.rig/config.toml` (on Windows, `%USERPROFILE%\.rig\config.toml`).
Set `RIG_HOME` to use another folder, or pass `--config <path>`. Every key is
optional; these are the defaults:

```toml
[daemon]
bind = "127.0.0.1"   # stays on localhost until a node is paired
port = 7420
# ui_dir = "..."     # built web UI; default: ui/ next to rigd, then app/dist

[node]
bind = "0.0.0.0"     # the node listener, for paired machines (TLS)
port = 7421
discovery = true     # mDNS: advertise this node, find others
cpu_preview = false  # Mac node: draw the app on the CPU for the preview (old GPUs)
ui_control = true    # let rig read and drive the app on this machine's simulators and Android devices
apple_builds = 1     # Apple builds at a time; others wait their turn
android_builds = 1   # the same for Android builds
queue_places = 5     # builds one other machine or member may have waiting here
queue_idle_secs = 120 # another machine first in line loses its place after this long doing nothing
share_phones = false # let other machines use phones plugged into this one; emulators always are shared

[log]
level = "info"       # RUST_LOG overrides this
```

## Layout

| Path | What it holds |
| --- | --- |
| `crates/rig-proto` | Protocol types and constants shared by every client |
| `crates/rig-core` | Config, logging, tokens, protocol client, git worktrees, projects, TLS identity, pairing codes, sync |
| `crates/rig-apple` | `xcodebuild`, `simctl`, `xcresulttool` wrappers (macOS only) |
| `crates/rig-agent` | Agent sessions in pseudo-terminals (ConPTY on Windows) |
| `crates/rig-chat` | Threads that members of a hub share with one agent: storage, queue, approvals, Codex and Claude Code |
| `crates/rig-mcp` | MCP stdio server for coding agents |
| `crates/rigd` | The daemon binary |
| `crates/rig-cli` | The `rig` binary |
| `skills` | Task guides for coding agents, built into `rig` (`rig skills`) |
| `examples` | Sample apps; HelloRig and HelloRigAndroid are also `rig new`'s templates |
| `app/src` | The web UI (React + xterm.js), shared by the desktop app and browsers: `shell/` lays out the window and holds shared state, `features/` has one folder per area (toolbar, sidebar, agents, build, drawer, preview, statusbar, palette, onboarding, fix, desktop) |
| `app/src/proto` | Generated TypeScript protocol types and method map (do not edit) |
| `app/src-tauri` | The desktop app's Tauri shell (its own Cargo workspace) |
| `app/e2e` | Browser end-to-end tests against a real `rigd` |

## License

[AGPL-3.0](LICENSE) (`AGPL-3.0-only`). You may use, change and host it, also
for money. If others use your modified version over a network, offer them its
source.

- `examples/`, which `rig new` copies into your project, is
  [MIT](examples/LICENSE), except the Gradle wrapper (Apache-2.0): the apps you
  make are yours to license.
- Versions and contributions from before this change were offered under
  MIT OR Apache-2.0, and remain available under those terms.
