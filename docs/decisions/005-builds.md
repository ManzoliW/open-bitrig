# 005: Builds and jobs

Date: 2026-12-12 · Milestone: M5

## Flow

1. A client on the PC calls `build.start { path, node?, scheme?, destination?,
   configuration? }`. `rigd` makes a **job**, answers with it at once, and
   does the rest in a task.
2. The job syncs the repository holding `path` to the node (M4's sync), then
   calls `xcode.build` on the node with the project id, the folder inside it
   and the options. The PC chooses the job id, and the node tags its
   notifications with it. So the PC registers its route before asking, and
   nothing the node sends early is lost.
3. The node runs `xcodebuild` in its copy and pushes `job.log` (batches of
   whole lines), then one `job.diagnostic` per error or warning, then
   `job.done`. Notifications on one connection keep their order, so the log
   is complete before `job.done`.
4. The PC relays them to every local client, adding `path` (this machine's
   absolute path) to diagnostics whose `file` is inside the project.

`build.cancel` sends `xcode.cancel` to the node, which sends SIGTERM to
`xcodebuild` (it stops its compilers and prints `** BUILD INTERRUPTED **`).
If it is still running 10 s later, it gets SIGKILL. A PC that disconnects
cancels its builds the same way. If the node never confirms, the PC marks
the job cancelled after 20 s.

## Jobs on the PC

Every local connection gets every `job.*` notification, starting with
`job.started`. That is how the app shows builds that the CLI or an agent
started. `job.list` and `job.get` return the last 20 jobs, and each keeps the
last 1 MB of its log. Running jobs are never dropped. Job ids are counters,
like agent ids.

## Node side

- Each synced project gets `~/.rig/sync/<pc>/<project>/build/` next to its
  `tree/`. It holds `DerivedData/` (so rebuilds are incremental) and the
  last `result.xcresult`, which is removed before each build because
  `xcodebuild` refuses to overwrite it.
- One build per synced copy at a time.
- `xcode.*` methods are served only on the node listener, to paired machines.
  On a machine that is not a Mac they fail with "not a Mac".

## Choosing what to build

- **Container:** found in the folder itself: a `.xcworkspace`, else a
  `.xcodeproj`, else `Package.swift`. If there are several of one kind, the
  one named like the folder wins.
- **Scheme:** the one asked for (trusted as is, which saves the 3–5 s that
  `xcodebuild -list` takes on an older Mac). Otherwise the only scheme, or the
  one named like the container.
- **Destination:**
  - When given, it is used as is.
  - `ios` and `macos` are short for `generic/platform=iOS Simulator` and
    `platform=macOS`.
  - When left out, rig runs `xcodebuild -showdestinations` and takes the
    first available of: any iOS simulator, an iOS simulator device, this Mac
    (`platform=macOS,arch=<arch>`). On a Mac whose Xcode has no iOS platform
    yet (like ours before M6), the Mac wins, and HelloRig builds as a macOS
    app. `-showdestinations` only prints text, so rig parses its
    `{ key:value, ... }` lines, and only under "Available destinations".
- **Configuration:** Debug.

## Diagnostics

Diagnostics come from the result bundle, not from the log text:
`xcrun xcresulttool get build-results --path <bundle>` (Xcode 16+) prints
JSON with `errors`, `warnings` and `analyzerWarnings`. Each has a `message`,
an `issueType` and usually a `sourceURL` like
`file:///…/View.swift#StartingLineNumber=7&StartingColumnNumber=33&…`.

- **Numbers count from 0.** The compiler's log line for the same error says
  `:8:34`, so rig adds 1 to both.
- **Paths are not resolved.** A build in `/private/tmp/x` reports `/tmp/x`.
  rig compares paths with `/private/tmp` and `/private/var` written as `/tmp`
  and `/var`, and tries the root both as given and canonicalized. Paths
  inside the project become relative (`/` separators). Others, such as SDK
  headers, keep the Mac's absolute path.
- **Paths are percent-encoded** (spaces become `%20`).
- **Errors from before a bundle exists:** if `xcodebuild` fails before
  writing one (an unknown scheme or destination), its
  `xcodebuild: error: …` lines become the diagnostics.
- **Parsing is lenient:** a missing field leaves a gap. The fixtures in
  `crates/rig-apple/fixtures/` are real `xcresulttool` output from Xcode 26.3.

## Tests

- **Unit, every OS:** the parsers, using recorded `xcodebuild -list`,
  `-showdestinations` and `xcresulttool` output.
- **Integration, every OS** (`crates/rigd/tests/build.rs`): two `rigd`s are
  paired. The node's Xcode is `Xcode::Replay`, which plays back
  `fixtures/replay-app` (a log and a result bundle, with `@ROOT@` standing for
  the synced copy). The tests check:
  - the log streams back;
  - the planted error arrives at `ios/Sources/App/View.swift:12:5` with this
    machine's path;
  - cancel works;
  - a node with no Xcode says so;
  - local clients cannot call `xcode.*`.
- **macOS CI:** `cargo test -p rig-apple -- --ignored` builds
  `examples/HelloRig` with the runner's real Xcode. It plants an error and
  expects it at `HelloRig/ContentView.swift:8`.

## examples/HelloRig

A small SwiftUI app that builds for iOS, the iOS Simulator and macOS
(`SDKROOT = auto`), so it builds on a Mac with no simulator runtimes.

- **Project file:** `project.pbxproj` was written by hand. It uses Xcode 16's
  folder-synchronized groups, so adding a Swift file needs no project edit.
- **Signing:** none for development (`CODE_SIGN_IDENTITY = "-"`).
- **Scheme:** shared, so `xcodebuild -list` finds it on a fresh checkout.

## Reference repositories reviewed for M5

| Repository | Verdict | What and why |
| --- | --- | --- |
| [Bitrig](https://bitrig.com) | BORROW (ideas) | Closed source, so only the product is a reference: errors shown next to the live build, each one leading to its line. We show diagnostics above the log, and a click copies `path:line:col`. Opening it in an editor is for later. |
| [xtool-org/xtool](https://github.com/xtool-org/xtool) | SKIP for now | It builds SwiftPM apps without Xcode, which is a later no-Mac path (v0.4). Its diagnostics come from SwiftPM, not result bundles. |

No other listed repository is about building with Xcode.
