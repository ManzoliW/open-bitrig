# 006: Runs and the simulator view

Date: 2026-12-13 · Milestone: M6

## Flow

1. `run.start { path, node?, simulator?, scheme?, configuration? }` on the
   PC asks the node for its simulators (`simctl.list`) and picks one: the
   one named (UDID or name), else a booted iPhone, else any booted one, else
   the first iPhone of the newest iOS runtime. The job is created with that
   simulator in its `JobInfo`, so a client can show the screen at once.
2. The job syncs (as a build does), then calls `simctl.run` on the node with
   the job id and the simulator's UDID.
3. The node boots the simulator (`simctl bootstatus -b`) **while** it builds
   with `-destination platform=iOS Simulator,id=<udid>`. Both take a while
   on an old Mac, so starting them together saves most of the boot.
4. After a good build, the node finds the app in
   `DerivedData/Build/Products/<config>-iphonesimulator` (`<scheme>.app`,
   else the newest `.app` that is not a test runner), installs it, reads its
   bundle id with `plutil`, and runs
   `simctl launch --console-pty --terminate-running-process`. The app's
   stdout and stderr become the job's log. The PTY matters: through a pipe,
   `print` is block-buffered and lines would arrive late.
5. The job ends when the app exits (`succeeded`), or with `run.stop`
   (`cancelled`). Stopping sends `simctl terminate`, and kills
   `simctl launch` if it lingers 5 s. Diagnostics and the cancel path are
   M5's: `run.stop` and `build.cancel` are the same thing on the PC, and
   `xcode.cancel` stops either kind of node job.

A fresh install can have the iOS runtime but no simulator at all: Xcode
makes its default devices the first time it opens, and
`xcodebuild -downloadPlatform iOS` does not. When the node finds no iOS
simulator but an iOS runtime, it creates one (`simctl create`): an iPhone 17
on the newest runtime, else that runtime's first iPhone. Otherwise a PC user
would hit a dead end that only a terminal on the Mac could fix.

Running a project again stops its earlier run first and waits for it to
end. That is what "run" means in Xcode, and it keeps two builds out of one
synced copy.

## Screen stream

`sim.stream.start { simulator? }` (default: the booted one) returns a stream
id. Binary frames of kind `SimFrame` with that id follow, each one whole JPEG
image, until `sim.stream.stop` or the connection closes.

- The node loops `simctl io <udid> screenshot --type=jpeg <temp file>`, at
  most every 200 ms (5 fps). simctl's help says `-` writes to stdout, but
  Xcode 26 writes a file named `-` instead (CI caught it), so rig uses a
  temporary file and deletes it. It sends a frame
  only when the bytes changed, or every 2 s anyway, so a dropped frame never
  leaves a stale screen for long. A still app costs almost no bandwidth.
- **Back-pressure.** On the node, the stream waits for the link to take a
  frame before taking the next screenshot, so a slow link gets fewer, fresh
  frames, not a queue of old ones. On the PC, frames for a local client go
  through a bounded channel (2 frames) and are dropped when it is full.
  Replies and logs are always written before frames.
- The PC chooses the node-side stream id, and routes frames by (node,
  stream id) before it asks. The local client gets its own id, and the PC
  re-tags each frame's header.
- While the simulator boots, screenshots fail. The node retries each second
  and logs the first failure only.

`sim.screenshot` returns one PNG (base64 in JSON: a few hundred KB, once).
`rig shot` saves it.

## Clients

- CLI: `rig run [path] [-s scheme] [-c config] [-d simulator] [--detach]`
  prints the build and then the app's log. Ctrl-C stops the app.
  `--detach` returns once the node logs `rig: launching`, leaving the app
  running, for scripts and agents (M7's MCP `run` tool). `rig shot`,
  `rig sim list|boot`, and `rig logs [job] [-f]` (newest job by default).
- App: **Run on a simulator** next to **Build**. A run's tab shows the
  screen to the left of the log. It streams only while the run is going and
  the tab is visible, and keeps the last frame after. **Save PNG** downloads
  a screenshot.

## Tests

`Xcode::Replay` gained a simulator list (`sims.json`), screens
(`screen.png`, `screen.jpg`) and an app log (`app.log`). The fixture
`replay-run` holds a good build. `crates/rigd/tests/sim.rs` runs on every
OS and covers listing, booting and screenshots, frames (header, stream id,
payload, nothing after a stop), and a run that streams the app's output,
stops when asked, and is replaced by a second run. On macOS, CI runs
`runs_hellorig_on_a_simulator` (ignored elsewhere): a real build, boot,
launch, the app's `print` in the log, a JPEG and a PNG, then a stop.

## Reference review

- **anshpay/simbox** (runs Apple simulators and macOS VMs on Linux):
  **SKIP** for v0.1. rig drives the real Mac's `simctl`, as the PRD says.
  simbox does the opposite (simulators without a Mac), and its README
  warns that this breaks Apple's licence terms. It may be worth another look
  for the later no-Mac paths, with that caveat.
- **Bitrig**: **BORROW** the shape: run means build, install, launch and show,
  in one action, and running again replaces the last run.

## Not now

Tapping and typing into the simulator (PRD: v0.4); a real video stream
instead of screenshots (v0.4); running macOS apps (`rig run` is iOS
simulators only; `rig build -d macos` still builds them).

## Found on real hardware (Windows PC + 2012 Mac)

- The UI's content security policy allowed `data:` images but not `blob:`,
  so the browser blocked every streamed frame. `blob:` is now allowed (rigd and
  the Tauri app), and `app/e2e/csp.spec.ts` decodes a blob: image under rigd's
  real policy.
- `simctl launch` prints `<bundle id>: <pid>` through a pipe, so it arrived
  after the app stopped; it is left out of the log.
- The 2012 MacBook Pro (Intel HD 4000 / GT 650M, macOS 15 through a patcher)
  runs the iOS 26 simulator, but its screen is black, in `simctl io
  screenshot` too. CI's real run keeps its screenshot as an artifact, to see
  the app drawn on a current Mac.
- `rig stop [job]` stops a run or cancels a build without a terminal to Ctrl-C.
