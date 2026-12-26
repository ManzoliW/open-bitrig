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

## Long-lived children on Windows

The emulator and the adb server outlive the call that starts them. On
Windows, `std::process::Command` creates every child with
`bInheritHandles = TRUE`, so any inheritable handle in the caller (its own
stdout/stderr pipes included, even with the child's stdio set to null)
leaks into that child and stays open as long as it runs. The first live
test only ended when the emulator was killed, because the emulator held
`cargo test`'s output pipe; `rigd`'s pipes would be held the same way.

So on Windows `rig-android` starts the emulator, and `adb start-server`
when nothing listens on 5037 (or `ANDROID_ADB_SERVER_PORT`), through
PowerShell `Start-Process -WindowStyle Hidden`, which inherits nothing.
The cost: the emulator's own output is not kept on Windows (on Unix it goes
to a file in the temp folder). Marking `rigd`'s std handles non-inheritable
at startup would fix it at the root, but needs `unsafe` (forbidden here).
Gradle's daemon has the same leak, and it cannot take the same way out,
since rig reads Gradle's output. Measured on Windows 11: a test drove a
`rigd` whose stdout and stderr were pipes through an Android build, then
killed `rigd`. The build's Gradle daemon (`GradleDaemon`, which idles for
3 hours) still held both pipes 10 s later, so neither reached end of file.
From a terminal this is harmless, since `rigd`'s output is the console
itself. Anything that pipes or redirects `rigd`'s output (a service
wrapper, `rigd > rigd.log`, CI, a test harness) waits for that daemon, or
finds the log file locked, until it exits or `gradlew --stop` ends it.
The fix, taken (William agreed to the exception): at `rigd`'s start on
Windows, `crates/rigd/src/std_handles.rs` clears `HANDLE_FLAG_INHERIT` on
its three std handles with `SetHandleInformation` (`windows-sys`, already in
the dependency tree through tokio). Children that share `rigd`'s console
still get it, since `Stdio::inherit` makes its own inheritable duplicate per
spawn. It is the workspace's one `unsafe`: the lint went from `forbid` to
`deny`, and the module has the only `#[allow(unsafe_code)]`, with SAFETY
notes. Measured again, same harness and build: with the Gradle daemon still
running, `rigd`'s stdout and stderr reached end of file 20 ms after the
kill (before: still open 10 s later).

Not taken: spawning with an explicit handle list
(`PROC_THREAD_ATTRIBUTE_HANDLE_LIST`, nightly-only in std), or a shorter
daemon idle timeout (`org.gradle.daemon.idletimeout`, which only shortens
the wait). The emulator's PowerShell `Start-Process` stays: `rig-android`
also runs outside `rigd` (its own tests), where the caller's handles are
not cleared.

## The JDK, and the console's code page

Gradle needs a JDK, and without one `gradlew.bat` fails with its own
batch-file messages plus `cmd.exe` errors, which on a non-English Windows
come in the console's OEM code page (on pt-BR, cp850: `não é reconhecido`
arrived as `n�o � reconhecido`). So before Gradle, `rig-android` looks for
a JDK the way the wrapper would, and fails at once with what to do and
where it looked when there is none:

1. `JAVA_HOME`, which must hold `bin/java[.exe]` (a wrong one is named);
2. `java` on `PATH`, left to the wrapper: it is not made into a
   `JAVA_HOME`, since on Windows it can be a launcher shim (Oracle's
   `javapath`);
3. Android Studio's bundled JDK (`jbr`), passed to Gradle as `JAVA_HOME`.

It does not check the version: AGP reports a too-old JDK clearly itself.

Child output is still decoded as UTF-8 (lossily), not with the OEM code
page. On a pt-BR Windows 11 machine, everything that reaches the log once a
JDK is found is UTF-8 already: Kotlin's errors with non-ASCII names
(`Unresolved reference 'açãoView'`) arrived intact, and AGP refuses a
project under a non-ASCII path on Windows before compiling anything. The
garbled text came only from `cmd.exe`, which the JDK check now keeps out of
the way. Decoding with `GetOEMCP` would need `windows-sys` and `unsafe` (or
a code-page table crate), for no case seen in practice; revisit if a log
shows `�` again.

## Known rough edges

Seen on the first real runs (Windows 11, `Medium_Phone_API_37.0`, API 37,
JDK 21, AGP 9.5.3, Gradle 9.6.1); for the testers' "Known limits" once
Android ships to them:

- The log showed everything logcat has for the app's process, the framework's
  lines included (`HWUI: Davey!`, `Choreographer: Skipped N frames`). Now
  the framework's lines below `W` are left out: a fixed list of its tags
  (`HWUI`, `Choreographer`, `Zygote`, `libprocessgroup`, …), view roots
  (`VRI[…]`) and the runtime's tag, which is the process name cut to its
  last 15 characters. Warnings, errors and crashes always show, and so does
  every other tag at any level. On the first run with the filter, the lines
  after the launch went from 39 to 10. `RIG_LOGCAT_ALL=1` in `rigd`'s
  environment keeps everything.
- On a cold boot, Android can show "System UI isn't responding" over the
  app; "Wait" clears it.
- Gradle is slow while the emulator runs on the same machine (48–100 s
  against 14 s for the same build), since both want the CPU.
- A Kotlin typo gives several errors on the same line (5 for the planted
  `Txt(`), all reported.

## Not now

(Android devices on a paired node came with decision 026, which also changed
which machine a call goes to.) `screenrecord` video instead of screenshots, iOS devices.
