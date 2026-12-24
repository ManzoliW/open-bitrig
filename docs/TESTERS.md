# Testing rig v0.1 (release candidate)

Thank you for trying rig before its first release. This guide takes about 30
minutes the first time: install on two machines, pair them, build and run a
small iOS app, then let a coding agent do the same.

rig lets you code on Windows, Linux or macOS while a Mac on your network
builds and runs the iOS app, with the simulator shown on your computer.

## What you need

- **The computer you code on:** Windows 10 or 11 (x64), macOS, or Linux
  (x64 or arm64).
- **A Mac** on the same network (or reachable through Tailscale) with
  Xcode 26 installed and opened once, and the iOS platform: Xcode ›
  Settings › Components, or `xcodebuild -downloadPlatform iOS` (about 8 GB).
  rig uses your Xcode; it never downloads Xcode, SDKs or simulators.
- Optional: [Claude Code](https://claude.com/claude-code) or Codex, to try
  the agent tools.

## 1. Install

Each machine needs both programs: `rigd`, the daemon, and `rig`, the
command line (it is also the MCP server for agents). The installers put
them in `~/.cargo/bin` (on Windows `%USERPROFILE%\.cargo\bin`) and add it
to your `PATH`.

**Upgrading from an earlier rc:** if `rigd` starts at login, run the
installers, then `rig service restart`. Otherwise stop `rigd` first (Ctrl-C in its
terminal), then run both installers again, and the desktop app's
installer if you use it (it closes the running app by itself). Your pairing and `~/.rig` are
kept. On Windows a running `rigd.exe` cannot be replaced, and the `rigd`
installer fails while the `rig` one succeeds, leaving two versions.

**macOS or Linux:**

```sh
curl -LsSf https://github.com/ManzoliW/open-bitrig/releases/download/v0.1.0-rc.5/rigd-installer.sh | sh
curl -LsSf https://github.com/ManzoliW/open-bitrig/releases/download/v0.1.0-rc.5/rig-cli-installer.sh | sh
```

**Windows (PowerShell):**

```powershell
irm https://github.com/ManzoliW/open-bitrig/releases/download/v0.1.0-rc.5/rigd-installer.ps1 | iex
irm https://github.com/ManzoliW/open-bitrig/releases/download/v0.1.0-rc.5/rig-cli-installer.ps1 | iex
```

Open a new terminal and check with `rig --version` and `rigd --version`
(both say `0.1.0-rc.5`). Terminals and editors that were already open do
not see `rig` until you restart them.

<details>
<summary>Without the installers: the archives by hand</summary>

The [release page](https://github.com/ManzoliW/open-bitrig/releases/tag/v0.1.0-rc.5)
has an archive per program and machine:

| Machine | `rig` and `rigd` archives |
| --- | --- |
| Windows | `rig*-x86_64-pc-windows-msvc.zip` |
| Mac with Apple silicon | `rig*-aarch64-apple-darwin.tar.xz` |
| Intel Mac | `rig*-x86_64-apple-darwin.tar.xz` |
| Linux x64 / arm64 | `rig*-x86_64-unknown-linux-gnu.tar.xz` / `rig*-aarch64-unknown-linux-gnu.tar.xz` |

**macOS or Linux** (run it in the folder with the archives):

```sh
mkdir -p ~/.local/bin /tmp/rig-unpack
for f in rig*.tar.xz; do tar -xJf "$f" -C /tmp/rig-unpack; done
find /tmp/rig-unpack -type f \( -name rig -o -name rigd \) -exec cp {} ~/.local/bin/ \;
xattr -d com.apple.quarantine ~/.local/bin/rig ~/.local/bin/rigd 2>/dev/null
rig --version && rigd --version
```

If `rig` is not found, add `~/.local/bin` to your `PATH` (for zsh:
`echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.zshrc`, then open a new
terminal).

**Windows** (PowerShell, in the folder with the archives):

```powershell
$bin = "$env:LOCALAPPDATA\rig\bin"; New-Item -ItemType Directory -Force $bin | Out-Null
Get-ChildItem rig*.zip | ForEach-Object { Expand-Archive $_ -DestinationPath "$env:TEMP\rig-unpack" -Force }
Get-ChildItem "$env:TEMP\rig-unpack" -Recurse -Include rig.exe, rigd.exe, rig-login.exe | Copy-Item -Destination $bin
[Environment]::SetEnvironmentVariable("Path", [Environment]::GetEnvironmentVariable("Path", "User") + ";$bin", "User")
```

Open a new terminal (already-open ones do not see `rig` until restarted),
then check with `rig --version` and `rigd --version`.

</details>

**Desktop app (optional).** The same release has installers for it:
`.msi` or `-setup.exe` on Windows, `.dmg` on macOS, `.deb`, `.rpm` or
`.AppImage` on Linux. They are not code-signed yet:

- Windows SmartScreen: **More info › Run anyway**.
- macOS: right-click the app › **Open**, then **Open** again (or run
  `xattr -dr com.apple.quarantine /Applications/rig.app`).

The app talks to `rigd`, so start `rigd` first (step 2); opened before,
it says `rigd is not reachable`. Without the app, `rig ui` opens the same
interface in your browser.

## 2. Start and pair

1. On **both** machines, start the daemon in a terminal and leave it open:
   `rigd` (on the Mac: `caffeinate -i rigd`, so the Mac stays awake). If
   macOS asks whether `rigd` may accept incoming connections, choose
   **Allow**. After rc.5 you can instead run `rig service install` (on the
   Mac, with `--keep-awake`), which starts `rigd` now and at every login;
   `rig service status` shows it.
2. On the **Mac**: `rig pair`. It prints a code, valid for 10 minutes, and
   the command to use.
3. On **your computer**: `rig node list` shows the Macs it finds on the
   network, with their addresses. Pair with the Mac's IP address:
   `rig node add 192.168.1.20 ABCD-EFGH-IJKL-MNOP` (or its Tailscale
   address). An IP is safer than the name: macOS sometimes renames itself
   (`my-mac-2.local`). Then `rig node list` should say `connected`.

## 3. Build and run HelloRig

Get the example app (it is in this repository) on your computer:

```sh
git clone https://github.com/ManzoliW/open-bitrig
cd open-bitrig
rig sim list                      # the Mac's simulators
rig build examples/HelloRig       # syncs, builds on the Mac, prints errors as file:line
rig run examples/HelloRig         # builds for a simulator, launches, shows its output
```

`rig run` prints `HelloRig started` once the app is up. In another
terminal: `rig shot -o ~/screen.png` saves its screen outside the clone. Ctrl-C, or `rig stop`, stops it.

To see it live: in `rig ui` (or the desktop app), add the `open-bitrig`
folder as a project (its full path), click **Build** next to it, type
`examples/HelloRig` as the **Folder**, then **Run** (Target: **Automatic**
or **iOS Simulator**).

Then try a mistake: change `Text("Hello, rig!")` to `Txt("Hello, rig!")` in
`examples/HelloRig/HelloRig/ContentView.swift` and run `rig build
examples/HelloRig` again. The error should point at that line. Undo it
afterwards.

## Android emulator (optional, new in rc.2)

rig can also build an Android app and run it on an emulator on **your own
computer** (no Mac needed). You need the Android SDK with an emulator
system image (Android Studio's SDK Manager) and a JDK 17 or newer; rig uses
yours and never ships them. Gradle must find the JDK: set `JAVA_HOME`,
have `java` on your `PATH`, or use Android Studio's bundled JDK, which rig
finds by itself (without one, `rig run` says where it looked). `rigd`
passes its environment to Gradle, so start `rigd` (or run `rig service
install`, then `rig service restart`) from a terminal opened after
installing the JDK. Then, from the clone:

```sh
rig sim list                                              # Android emulators are listed too
rig run examples/HelloRigAndroid --target android-emu    # boots one, builds, installs, launches
```

The first build downloads Gradle and the Android Gradle Plugin, which takes
a few minutes. It prints `HelloRig started`; `rig shot` and the web UI
work the same way (in the UI, choose **Android emulator** as the target).

You can drive the app too: click and type in the preview, or

```sh
rig snapshot                 # the screen's elements, each with a ref
rig tap "Tapped 0 times"     # prints `tapped 1 times` in the run's output
```

A phone works the same with `--target android-device`: turn on USB
debugging in its Developer options, plug it in, and accept the prompt on
its screen. Nobody has tried the driving part or a phone on real hardware
yet, so reports are very welcome; the short list to go through is in
[decision 020](decisions/020-android-ui-control.md).

To see an error come back, from the clone (the same in PowerShell):

```sh
git apply examples/HelloRigAndroid/planted-error.patch
rig run examples/HelloRigAndroid --target android-emu   # MainActivity.kt:8:43: error: Unresolved reference 'Txt'
git apply -R examples/HelloRigAndroid/planted-error.patch
```

## 4. Let an agent do it (optional)

In the project folder, register rig's tools once:

```sh
claude mcp add rig -- rig mcp      # Claude Code
codex mcp add rig -- rig mcp       # Codex
```

Then plant the same `Txt` mistake and ask the agent something like: *"This
iOS app does not build. Use the rig tools to build it on the Mac, fix it,
then run it on a simulator and take a screenshot."* It should call `build`,
fix the line, build again, `run` and `screenshot`. Remove the tools later
with `claude mcp remove rig`.

## 5. Your own project

Point `rig build` and `rig run` at the folder that holds your `.xcodeproj`,
`.xcworkspace` or `Package.swift`. Useful flags: `-s <scheme>`,
`-c Release`, and for `rig run`, `-d "iPhone 17"` (which simulator). Files ignored by `.gitignore`
or `.rigignore` stay on your computer.

## Known limits of this version

- Apple: iOS simulators only (no physical iPhones). Taps and typing reach
  only the app's own windows, not system alerts.
- The live screen is screenshots, a few frames a second (a real video
  stream is planned).
- Older Macs (for example a 2012 MacBook Pro on a patched macOS) run the
  iOS 26 simulator but draw its screen black. Building and running still
  work.
- Before rc.5, each `rigd` start made macOS rename the Mac on the network
  (`my-mac-2.local`, `my-mac-3.local`, ...); rc.5 fixes it. If yours was
  renamed, set it back once you run rc.5: System Settings › General ›
  Sharing › Local hostname › Edit.
- Up to rc.5 `rigd` does not start by itself. After it, `rig service
  install` starts it at login (not at boot: a Mac must be logged in). This
  is new and has only been tested with a simulated system, so please try it
  and report: does `rigd` run after you log in again, with no window
  opening, and do your agents work in it? `rig service uninstall` undoes it.
- The installers are not code-signed (see step 1).
- Android: emulators and phones on your own computer only (not on a paired
  machine). Phones, and tapping and typing on Android, are not tested on a
  real device yet; typing takes plain ASCII only. The log leaves out Android's own chatter from the
  app's process (warnings and errors still show; `RIG_LOGCAT_ALL=1` before
  starting `rigd` keeps everything). A cold boot can show "System
  UI isn't responding" over the app; **Wait** clears it. Gradle is slow
  while the emulator runs beside it (about 1–2 minutes a build).

## Reporting problems

Please open an issue in this repository (Issues › New issue), one problem
per issue, with:

- what you did and what you expected, and what happened instead;
- `rig --version`, your OS on both machines, the Mac model and Xcode version;
- the output of `rig node list`, and of the failing command;
- the `rigd` terminal's last lines on both machines, or those of
  `~/.rig/logs/rigd-service.log` if it started at login (for more detail, start
  it as `RUST_LOG=debug rigd`, or in PowerShell `$env:RUST_LOG="debug"`
  then `rigd`);
- for build or run problems, `rig logs` (the newest job's log).

Screenshots help. Remove anything private (paths, project names) you do
not want to share. Ideas and rough edges are welcome too.
