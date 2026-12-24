# rig: PRD for v0.1 (remote Apple builds from any OS)

Dec 12, 2026 · @William Manzoli

## Summary

rig v0.1 lets you write and run coding agents on a Windows PC while a Mac on the network builds and runs the iOS/macOS app, with the simulator streamed back to the PC.

- **What rig is:** an open-source, cross-platform alternative to [Bitrig](https://bitrig.com), which requires macOS 26 and Apple silicon. rig runs on Windows, Linux and macOS and uses any Mac that can run Xcode 26 (macOS 15.6+) as a build node.
- **Why a Mac node:** Xcode and its SDKs only run on macOS, so the Mac stays the reliable base. Paths that skip the Mac (xtool, xcross) come later and stay optional.
- **Working name:** `rig` (daemon `rigd`). Rename before the first public release.

## Users and problem

The first user is a developer whose main computer is a Windows PC and whose only Mac is old (a 2012 MacBook Pro moving to Sequoia via OpenCore Legacy Patcher).

- Bitrig, Claude Desktop, Orca and Discord all dropped older macOS versions, so the Mac can't be the daily workstation.
- Xcode only runs on the Mac, so every build means walking over to it, copying code, and reading errors on a small, slow machine.
- Coding agents (Claude Code, Codex) run best on the fast PC, but they can't build or see the app they are changing.

rig fixes this by making the Mac a headless build server that the PC and its agents drive.

## Goals and non-goals for v0.1

**Goals**

1. From Windows, build an Xcode or SwiftPM project on a paired Mac with one command or one click.
2. Run the app on an iOS simulator on the Mac and watch it live on the PC.
3. Show build errors as clickable `file:line` diagnostics mapped to the PC's paths.
4. Run coding agents in terminals inside rig, each in its own git worktree.
5. Let agents trigger builds, runs and screenshots themselves through an MCP server.
6. Stay small: one Rust daemon, one light desktop app, no Electron.

**Non-goals (later versions)**

- Code signing, TestFlight and App Store uploads (v0.2).
- Tapping and typing into the simulator from the PC (v0.4).
- Physical iPhone install, AI testers, phone remote (v0.4).
- Android emulators and devices, iOS without a local Mac, Figma import (later: see Roadmap » Run targets on any node).
- Accounts, cloud sync or a hosted service: rig is local-first.

## Architecture

The same `rigd` binary runs on every machine; its role depends on what the machine can do. The code lives on the PC, a copy is synced to the Mac for each build, and results flow back.

- **Workstation (PC):** `rigd` holds projects and git worktrees, runs agents in terminals, serves the UI and the MCP server, and sends build jobs to a node.
- **Build node (Mac):** `rigd` with Xcode 26 receives synced files, runs `xcodebuild` and `simctl`, and streams logs and simulator frames back.
- **Clients:** the Tauri desktop app, any browser (same web UI, served by `rigd`), the `rig` CLI, and agents through `rig mcp`. All of them speak one protocol to the local `rigd`.
- **Link:** the PC's `rigd` connects to the Mac's `rigd` over a WebSocket on the LAN, or through Tailscale or an SSH tunnel when away from home.

&#91;embedded content: architecture · clients, workstation, build node\]

Every client talks only to the local rigd; only rigd talks to the Mac, so the Mac never needs to be reachable from the clients.

## Functional requirements (v0.1)

| ID | Requirement | Done when |
| --- | --- | --- |
| FR1 | `rigd` runs on Windows, Linux and macOS as a background process, configured by `~/.rig/config.toml` | Starts on all three in CI; `rig status` answers |
| FR2 | Pairing: `rig pair` on the Mac prints a one-time code; `rig node add <host> <code>` on the PC stores a token and the node's TLS fingerprint | PC connects only with a valid token; a wrong fingerprint is refused |
| FR3 | Nodes are found on the LAN by mDNS, or added by address | The Mac appears in `rig node list` without typing its IP |
| FR4 | Opening a project detects `.xcworkspace`, `.xcodeproj` or `Package.swift` and lists schemes and simulators | `rig project open` prints schemes from `xcodebuild -list -json` |
| FR5 | Incremental sync PC → Mac that respects `.gitignore`: manifest of path, size and BLAKE3 hash, then only changed files, zstd-compressed | Changing one file re-sends only that file |
| FR6 | Build: runs `xcodebuild` for a scheme and destination, streams the log live, and reports errors and warnings as structured diagnostics with paths mapped back to the PC | A syntax error shows as `Sources/App/View.swift:12:5` on the PC |
| FR7 | Run: boots a simulator, installs and launches the app (`simctl`), and streams its console log | `rig run` opens the app on the Mac's simulator and logs appear on the PC |
| FR8 | Simulator view: a stream of JPEG frames (target 5 fps) to the UI, plus `rig shot` to save a PNG | The PC shows the app screen updating live |
| FR9 | Agent sessions: start Claude Code, Codex or any CLI in a PTY inside a new git worktree; list, attach, stop | Two agents run side by side on two branches |
| FR10 | MCP server `rig mcp` (stdio) with tools `build`, `run`, `screenshot`, `logs`, `simulators` | Claude Code can build and screenshot the app by itself |
| FR11 | CLI: `rig node`, `rig project`, `rig build`, `rig run`, `rig shot`, `rig logs`, `rig agent` | Every UI action also works from the CLI |
| FR12 | Desktop app (Tauri v2): projects, agent terminals, build panel (log + diagnostics), simulator panel, node status | One window covers the whole v0.1 loop |
| FR13 | The same web UI is served by `rigd` on the LAN after login with the token | A phone browser shows build status and the simulator |
| FR14 | Node health: macOS and Xcode versions, free disk, available runtimes | The UI warns when Xcode is missing or the disk is nearly full |

## Protocol and API

Every client and every node speaks JSON-RPC 2.0 over one WebSocket per connection, with binary frames for file chunks and simulator images. Types live in one crate (`rig-proto`) shared by daemon, CLI and app, and are exported to TypeScript for the UI.

- **Endpoint:** `wss://<host>:7420/rpc` (port configurable). Local clients may use `ws://127.0.0.1:7420`.
- **Auth:** the first message is `auth { token }`; anything else closes the socket. Tokens are random 256-bit values, stored hashed. Node links use rustls with the fingerprint pinned at pairing.
- **Jobs:** long work (sync, build, run) returns a `job_id` at once, then sends notifications until `job.done { status, duration_ms }`.
- **Binary frames:** a 16-byte header (kind, job or stream id, sequence) followed by the payload: a file chunk or one JPEG frame.

| Area | Methods (request) | Notifications (pushed) |
| --- | --- | --- |
| Node | `node.info`, `node.health` | `node.status` |
| Project | `project.open`, `project.schemes` | — |
| Sync | `sync.manifest`, `sync.put` (binary), `sync.commit` | `job.progress` |
| Build | `build.start { project, scheme, destination, config }`, `build.cancel` | `job.log`, `job.diagnostic`, `job.done` |
| Simulator | `sim.list`, `sim.boot`, `sim.install`, `sim.launch`, `sim.screenshot`, `sim.stream.start`, `sim.stream.stop` | `sim.frame` (binary), `sim.log` |
| Agent | `agent.spawn { cmd, worktree }`, `agent.input`, `agent.resize`, `agent.kill`, `agent.list`, `agent.diff { id } → { base, files, patch, truncated }` | `agent.output`, `agent.exit` |

Diagnostics come from the result bundle (`xcodebuild -resultBundlePath`, read with `xcrun xcresulttool`), not from scraping log text; the live log is for people to watch.

## Tech stack and repo layout

Rust for everything that runs in the background, a small TypeScript UI inside Tauri v2.

| Part | Choice | Why |
| --- | --- | --- |
| Async runtime and server | `tokio`, `axum` (WebSocket) | Standard, fast, small |
| Serialization | `serde`, `serde_json`; `ts-rs` to export types to TypeScript | One source of truth for the protocol |
| TLS | `rustls`, `rcgen` (self-signed at first run) | No OpenSSL to install on Windows |
| File sync | `ignore` (gitignore rules), `blake3`, `zstd` | Fast hashing and compression |
| Terminals | `portable-pty` (ConPTY on Windows) | Agents in real terminals on every OS |
| Git worktrees | `git` CLI via `tokio::process` | Simpler and more complete than libgit2 for worktrees |
| Discovery | `mdns-sd` | Find the Mac on the LAN |
| MCP | `rmcp` (official Rust MCP SDK) | Agents call rig tools |
| CLI | `clap` | Familiar flags and help |
| Logging | `tracing`, `tracing-subscriber` | Structured logs |
| Desktop app | Tauri v2 + Vite + React + TypeScript, `xterm.js` for terminals | Light installer, web UI reused in the browser |
| Apple side | `xcodebuild`, `xcrun simctl`, `xcresulttool` (called, never bundled) | Uses the user's own Xcode |

```
rig/
  Cargo.toml              # workspace
  CLAUDE.md               # rules for Claude Code
  crates/
    rig-proto/            # JSON-RPC types, binary frame format, TS export
    rig-core/             # projects, sync, jobs, worktrees, config
    rig-apple/            # xcodebuild, simctl, xcresult parsing (macOS only)
    rig-agent/            # PTY sessions
    rig-mcp/              # MCP stdio server
    rigd/                 # daemon binary: axum server, node links
    rig-cli/              # `rig` binary
  app/                    # Tauri v2 shell + React UI (also served by rigd)
  examples/HelloRig/      # tiny SwiftUI app for tests and demos
  .github/workflows/      # CI: Windows, Linux, macOS
```

## Build plan for Claude Code

Work in this order; each milestone ends with something you can run, tests passing on CI, and a commit. Milestones M0 to M3 need no Mac, so they can start today on the PC.

1. **M0 — Skeleton.** Cargo workspace with the crates above, `clap` CLI stubs, `tracing`, config loading, CI on Windows, Linux and macOS (`cargo fmt`, `clippy -D warnings`, `cargo test`). *Done:* `rig --help` and `rigd --version` run on all three.
2. **M1 — Daemon and protocol.** `rig-proto` types and binary frame format; `rigd` with axum WebSocket, token auth, `node.info`; `rig status` talks to it; TS types exported. *Done:* integration test connects, authenticates and calls `node.info`.
3. **M2 — Agents.** `rig-agent` PTY sessions; `rig agent new --cmd claude` creates a git worktree and starts the command; output streams over the socket. *Done:* two sessions on two branches, from the CLI.
4. **M3 — Desktop app.** Tauri v2 shell; React UI with project list, xterm.js terminals for agents, node panel; the same build served by `rigd` at `/`. *Done:* agents usable from the app and from a browser.
5. **M4 — Pairing and sync (needs the Mac).** `rig pair`, TLS with pinned fingerprint, mDNS discovery, node-to-node link; `sync.*` with manifest, BLAKE3 and zstd. *Done:* editing one file on the PC re-sends only that file to the Mac.
6. **M5 — Build.** `rig-apple`: `xcodebuild -list -json`, build with `-resultBundlePath`, live log, diagnostics from `xcresulttool` mapped to PC paths; build panel in the UI. *Done:* `rig build` on Windows builds `examples/HelloRig` on the Mac and shows a planted error at the right line.
7. **M6 — Run and simulator view.** `simctl` boot, install, launch, console log; frame stream from repeated `simctl io <udid> screenshot` (JPEG, 5 fps target); `rig shot`. *Done:* the HelloRig screen updates live in the app on the PC.
8. **M7 — MCP and release.** `rig mcp` tools (`build`, `run`, `screenshot`, `logs`, `simulators`); installers (Tauri bundles, `cargo dist` for CLI and daemon); README with setup. *Done:* Claude Code on the PC fixes a planted bug by building and screenshotting through rig.

## Acceptance criteria and testing

v0.1 ships when this demo works end to end on the PC and the 2012 MacBook on the same Wi-Fi:

1. Install rig on both; run `rig pair` on the Mac and `rig node add` on the PC.
2. Open `examples/HelloRig` in the app on the PC and start Claude Code in a new worktree.
3. Ask the agent to change the app's title; it calls the MCP `build` and `run` tools.
4. The simulator view on the PC shows the new title; a planted compile error appears as a clickable diagnostic.

**Targets** (design goals to measure, not promises yet)

| Measure | Target |
| --- | --- |
| `rigd` idle memory | under 30 MB |
| `rigd` binary size | under 15 MB |
| Desktop installer size | under 15 MB |
| Sync after a one-file change, LAN | under 1 s |
| First simulator frame after launch | under 3 s |

**Tests**

- Unit: protocol encoding, frame header, sync manifest diff, path mapping, diagnostic parsing (using saved `xcresulttool` JSON).
- Integration on Linux and Windows CI: two `rigd` processes on one runner, with a fake build node that replays recorded logs.
- macOS CI: a real `xcodebuild` of `examples/HelloRig` on a GitHub macOS runner.
- Manual: the demo above, before each release.

## Risks and open questions

| Risk | Impact | Mitigation |
| --- | --- | --- |
| The Mac is still on Catalina | No Xcode 26, M4–M7 blocked | Finish the Sequoia install via OpenCore Legacy Patcher; M0–M3 need no Mac |
| 2012 Mac is slow (HD 4000, 8 GB RAM) | Slow builds and simulator | Upgrade to 16 GB RAM; use the lightest simulator; a cloud Mac or CI runner later |
| Screenshot polling is crude | Low frame rate | Good enough for v0.1; move to a real video stream in v0.4 |
| A daemon open on the LAN | Someone else on the network drives builds | Token auth, TLS with pinned fingerprint, bind to localhost unless paired |
| Apple changes `xcresulttool` output | Diagnostics break | Parse defensively; keep recorded fixtures in tests |

**Open questions**

- [ ] Final project name (check that the name is free on GitHub and crates.io).
- [ ] Will the Mac be reached from outside the home network (Tailscale, SSH tunnel)?
- [ ] React or a lighter UI library (Solid, Svelte) for the app?

## Roadmap after v0.1

&#91;embedded content: roadmap · 4 versions + later\]

Each version is usable on its own. v0.2 adds signing and uploads through the App Store Connect API; v0.4 replaces screenshot polling with a real video stream and adds simulator input. For v0.4, agents get the simulator's accessibility tree and act on its elements (`snapshot`, `tap`, `fill`, `wait`), which also works when an old Mac draws the screen black; rig's own helper in the app does this, on any Mac (built ahead of v0.4: decision 014, and 020 for Android; `agent-phone` stays a possible backend, decision 009). The no-Mac paths (xtool for SwiftPM apps, xcross for Flutter) stay optional.

### Run targets on any node (after v0.1)

Requested after M7: use the same rig protocol to run an app on whichever target fits, chosen per run: an Android emulator on macOS, Windows or Linux; iOS on a Mac, as now, viewed from any OS; and physical devices.

- **Targets in `node.info`.** Each `rigd` advertises what it can run: `ios-sim` (macOS only), `android-emu` (macOS, Windows, Linux), `ios-device` (USB or network, through a Mac), `android-device` (`adb` over USB or Wi-Fi, any OS). `rig run -d <target>`, the UI and the MCP `run` tool pick a node and a target; with one choice, they pick it.
- **Everything else is reused.** Builds and runs stay jobs; the frame stream, `rig shot`, logs, `stop` and the MCP tools work the same for every target. Only the node side changes per target.
- **Android on any OS.** The Android SDK's emulator and `adb` run natively on all three, so the PC itself (or any node) can run Android: Gradle builds, `adb install`, `am start`, `adb exec-out screencap` (later `screenrecord`) for frames, and `logcat` for output. Like Xcode, rig calls the user's own SDK and never ships it.
- **iOS from Windows or Linux means a Mac somewhere.** The iOS simulator runs only on macOS, and Apple's license allows macOS only on Apple hardware, so iOS keeps today's model: build and simulate on a Mac (at home, in the cloud, or a CI runner) and stream it to any OS. macOS VM paths (simbox and the like) stay research, not a promise.
- **Physical devices.** iOS through `devicectl` on the Mac node (install, launch, screenshot), which needs signing, so it follows v0.2; Android through `adb` from any node. Both extend the v0.4 devices item (quokka is the reference).
- **Order.** The Android emulator on the local node first (no new pairing work), then Android devices, then iOS devices once signing is in.

This makes "a Mac is required" true for Apple targets only: an Android-only user needs no Mac.

## Reference repositories

These projects inspired rig. Each one should be reviewed against this PRD before its milestone starts, and the verdict recorded in `docs/decisions/`: use it as a dependency, borrow its approach, or skip it. The one-line notes are starting points, not conclusions; "not reviewed" means nobody has read it yet.

| Repository | What it is | Likely relevant to |
| --- | --- | --- |
| [Bitrig](https://bitrig.com) | Mac app for building and shipping Swift apps with AI; the product rig is the open alternative to | Whole product, feature ideas |
| [stablyai/orca](https://github.com/stablyai/orca) | Workspace for running many coding agents in parallel git worktrees | M2, M3, v0.3 |
| [fastlane/fastlane](https://github.com/fastlane/fastlane) | Release automation for iOS and Android (signing, screenshots, uploads) | v0.2 |
| [anshpay/simbox](https://github.com/anshpay/simbox) | Runs Apple simulators and macOS VMs on Linux | M6, later no-Mac paths |
| [xtool-org/xtool](https://github.com/xtool-org/xtool) | Cross-platform Xcode replacement for SwiftPM iOS apps | v0.4, later no-Mac paths |
| [arxdeus/xcross](https://github.com/arxdeus/xcross) | Builds, runs and hot-reloads Flutter iOS apps from Windows or Linux | Later no-Mac paths |
| [pierridotite/mobile-agent-testers](https://github.com/pierridotite/mobile-agent-testers) | AI agents that test mobile apps | v0.4 AI testers |
| [rorkai/App-Store-Connect-CLI](https://github.com/rorkai/App-Store-Connect-CLI) | Command-line client for the App Store Connect API | v0.2 |
| [ionic-team/capacitor](https://github.com/ionic-team/capacitor) | Runs web apps as native iOS and Android apps | Project templates, later |
| [JasonColapietro/ios-app-dev-skills](https://github.com/JasonColapietro/ios-app-dev-skills) | Agent skills for iOS app development | M7, agent setup |
| [erkamyaman/rust-anything](https://github.com/erkamyaman/rust-anything) | Not reviewed | — |
| [dmtrKovalenko/fff](https://github.com/dmtrKovalenko/fff) | Fast file search | Code search in rigd (built without it: decision 023) |
| [chenglou/pretext](https://github.com/chenglou/pretext) | Fast text measurement and layout in JavaScript | UI performance (M3) |
| [tw93/Pake](https://github.com/tw93/Pake) | Turns web apps into small desktop apps with Tauri | M3 desktop shell |
| [storytold/craft-anything](https://github.com/storytold/craft-anything) | Not reviewed | — |
| [sharkdp/fd](https://github.com/sharkdp/fd) | Fast file finder in Rust | File walking for sync (M4) and search |
| [slint-ui/slint](https://github.com/slint-ui/slint) | Native declarative UI toolkit in Rust | Alternative to the web UI |
| [servo/webrender](https://github.com/servo/webrender) | GPU renderer for web content, in Rust | Rendering ideas, later |
| [EpicGames/lore](https://github.com/EpicGames/lore) | Version control for code plus large binary assets, in Rust | Sync design (M4), assets later |
| [RyanCodrai/turbovec](https://github.com/RyanCodrai/turbovec) | Vector index | Semantic code search, later |
| [dutradotdev/quokka](https://github.com/dutradotdev/quokka) | Rust CLI to inspect iPhones and Android phones over USB | v0.4 devices |
| [victorlucss/dict](https://github.com/victorlucss/dict) | Speech-to-text companion | Voice input for agents, later |
| [govijr/agent-phone](https://github.com/govijr/agent-phone) | iOS simulator and iPhone automation CLI for agents (accessibility snapshots, input, fast frames, MCP); Apple silicon only | v0.4 simulator input and video, devices (decision 009) |
| [govijr/Vibe](https://github.com/govijr/Vibe) | Native Rust development environment with agents and local simulators | ACP agents, phone remote (decision 009) |
| [govijr/gpu-browser](https://github.com/govijr/gpu-browser) | Servo with zero-copy IOSurface frames | v0.4 video stream (decision 009) |

**Review prompt for Claude Code** (run once before M0, then again before each milestone it lists):

```text
Read docs/PRD.md, especially "Reference repositories". For each repository listed,
open it (README, main source folders, recent commits) and decide, against this PRD:
- USE: add as a dependency or call it as a tool (say which milestone and how)
- BORROW: reuse its design or approach (say what, and where in our crates)
- SKIP: not useful for rig now (say why in one line)
Also flag anything in a repo that should change this PRD.
Write the results to docs/decisions/001-reference-repos.md as a table, then summarize
the top 5 findings for me. Don't write product code in this step.
```

## Kickoff in Claude Code

Create an empty folder `rig`, run `git init`, save this PRD as `docs/PRD.md` (Share › Export as Markdown), add the `CLAUDE.md` below, then start Claude Code there and paste the first prompt.

**`CLAUDE.md`**

```markdown
# rig

Open-source tool to code on any OS and build Apple apps on a paired Mac.
The full spec is docs/PRD.md. Read it before starting a milestone.

## Architecture
- One Rust daemon (rigd) on every machine; roles: workstation and Mac build node.
- Clients (Tauri app, browser, rig CLI, rig mcp) talk JSON-RPC 2.0 over WebSocket to the local rigd.
- Protocol types live only in crates/rig-proto; export TS types with ts-rs.
- Apple tools (xcodebuild, simctl, xcresulttool) are only called from crates/rig-apple, behind cfg(target_os = "macos").

## Rules
- Work one milestone at a time (PRD » Build plan). Finish with tests green and a commit.
- Before each commit: cargo fmt, cargo clippy --all-targets -- -D warnings, cargo test.
- Windows is a first-class target: use std::path / camino, never hard-code '/' paths or bash-only commands.
- No Electron, no OpenSSL; prefer small, well-maintained crates.
- rig calls the user's own Xcode; it never ships Xcode, SDKs or simulator runtimes.
- Security: token auth on every socket; rigd binds to 127.0.0.1 until a node is paired.
- Reference repos are listed in docs/PRD.md » Reference repositories; record what we take from each in docs/decisions/.
- Keep this file short; put decisions in docs/decisions/NNN-title.md.
```

**First prompt**

```text
Read CLAUDE.md and docs/PRD.md. Then implement milestone M0 (Skeleton):
- Cargo workspace with crates rig-proto, rig-core, rig-apple, rig-agent, rig-mcp, rigd, rig-cli
- clap CLI stubs for every command in FR11; rigd --version
- config loading from ~/.rig/config.toml with defaults
- tracing logs
- GitHub Actions on windows-latest, ubuntu-latest, macos-latest running fmt, clippy -D warnings and test
- README with build steps
Plan first, show me the plan, then build it. Stop when M0's "Done" check passes.
```
