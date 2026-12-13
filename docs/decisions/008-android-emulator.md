# 008: The Android emulator target

Date: 2026-12-13 · Roadmap: Run targets on any node (first step)

The same protocol and UI that run an iOS app on a Mac's simulator now run an
Android app on an emulator (or a device) on the local machine: no node, no
pairing, no sync. `crates/rig-android` drives the user's own SDK (`emulator`,
`adb`, `aapt2`) and the project's Gradle wrapper; rig never ships the SDK.

## Protocol

- **Targets in `node.info`.** `NodeInfo.targets` lists what a `rigd` can run
  on: `ios-sim` (a Mac with Xcode), `android-emu` and `android-device` (an
  Android SDK was found). Older `rigd`s send none (`serde` default). Clients
  offer the union over this machine and the connected nodes.
- **Android devices are simulators.** `Simulator.platform` is `ios` (the
  default, so old JSON reads the same) or `android`. An Android device's
  `udid` is its id: the adb serial (`emulator-5554`), or `avd:<name>` for
  an emulator that is not running. So `sim.list`, `sim.boot`,
  `sim.screenshot`, `sim.stream.start`, `JobInfo.simulator`, the UI's screen
  and the MCP tools needed no new methods.
- **`run.start` takes `target`** (`ios-sim`, `android-emu`,
  `android-device`). Left out: Android when `simulator` names an Android
  device (`emulator-*`, `avd:*`, or a device's name), else `ios-sim` when a
  Mac is paired, else `android-emu` when there is an SDK, else an error that
  says how to get either. For Android, `scheme` names the Gradle module.
- **`sim.list` takes `platform`** (`ios`, `android`); by default it returns
  the Mac's simulators, then this machine's Android devices.
- **Frames are PNG or JPEG.** iOS frames stay JPEG; Android frames are the
  PNG that `adb exec-out screencap -p` gives (re-encoding would cost more
  CPU than it saves on a loopback link). The UI tells them apart by the
  first bytes (`89 50 4E 47` against `FF D8`).

## In rigd

`sim.*` calls go to `crates/rigd/src/android.rs` when they name this machine
or an Android device, or when no Mac is paired. An Android run:

1. picks the device (`Android::choose`, among emulators or physical devices
   by target), creates the job (node: this machine's name, kind `run`),
2. boots an AVD **while** Gradle builds, as iOS does, with the boot's lines
   in the job's log,
3. builds (`Android::build`; lines to the log, diagnostics made relative to
   the job's project like iOS ones, with this machine's `path`),
4. reads the package (`aapt2`), logs `LAUNCH_MARK` + package (so `rig run
   --detach` and the MCP `run` wait the same way), installs and launches,
5. puts the app's logcat lines in the log until the app ends (`succeeded`)
   or `run.stop` (`am force-stop`, `cancelled`).

Reused, not copied: the jobs and their cancel, "running a project again
replaces its earlier run" (`sim::spawn_run`, now shared by both platforms),
the screenshot loop with change detection and back-pressure
(`sim::screen_loop`, now shared by the node's simulator stream and the local
Android stream), and the log batching (`build::pump_into`).

## Clients

- CLI: `rig run [path] [-t ios-sim|android-emu|android-device] [-d device]`;
  `rig sim list` has a platform column (`--platform` filters); `rig shot`
  defaults to the running run's device; `rig status` prints targets.
- MCP: `run` takes `target`; `simulators` lists both platforms; `screenshot`
  works for Android (its black-screen hint drops the old-Mac advice).
- App: a Target select (Automatic, plus each advertised target) next to
  Build/Run, targets in the node panel, and PNG-aware frames.

## Tests

`Android::Replay` stands in for the SDK (two devices, a canned Gradle log, a
failure when the project holds `REPLAY_FAIL`, a small PNG, and an app that
prints `HelloRig started` until stopped). `crates/rigd/tests/android_run.rs`
covers `node.info` targets, listing, booting an AVD, screenshots, PNG
frames, a run to its launch mark and output then `run.stop`, replacement
by a second run, and a failed build's diagnostic. The tests' other servers
use `with_android(None)` so the machine's own SDK never leaks in.

## Not now

Android devices on a paired node (the link would need `adb.*` methods like
`simctl.*`), `screenrecord` video instead of screenshots, iOS devices.
