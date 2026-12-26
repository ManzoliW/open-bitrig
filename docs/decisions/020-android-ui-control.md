# 020: Reading and driving an Android screen

Status: built 2026-12-24 (branch `feat/android-control`). **It has not run
on a real device or emulator yet**: the machine it was written on has no
Android SDK. The tests use a replayed app, a stand-in `adb` script and
uiautomator XML written by hand after the format of Android's own dumper.
Go through the list at the end before relying on it, then update this line.

## What it does

The UI control iOS has (decision 014) now works on Android emulators and on
phones `adb` sees, through the same methods (`sim.snapshot`, `sim.act`,
`sim.wait`), CLI commands, MCP tools and preview clicks. rig uses the
user's own `adb` and tools every device has; nothing is installed on the
device or added to the app.

- **Snapshot:** `uiautomator dump` to a file in `/data/local/tmp`, read back
  and deleted, in one `adb shell` call.
- **Actions:** `input tap`, `text`, `keyevent` and `swipe`.

The code is in `crates/rig-android`: `uidump.rs` (XML to elements), `ui.rs`
(targets and actions), `shell.rs` (quoting). `rigd` picks the device
(`android::ui_device`).

## Decisions

1. **Elements, not views.** The dump has every layout. rig lists what a
   screen reader stops at: things to act on, each labelled with the texts
   inside it (`button "Ada Lovelace, 2 messages"`), and other nodes that say
   something. Roles are the iOS ones; a switch's value is `1` or `0`; a
   password's text shows as dots. `id` is the resource id, without the
   prefix when it is the app's own (`save`); the whole one works too.
2. **Refs are checked on a fresh dump.** uiautomator gives a picture, not
   handles, so an action on an element reads the screen again and looks for
   the same element: the same class and id, with the same label if that is
   unique. One of several alike (a `Delete` button in each row) must also
   have the same neighbours, and so must anything in a list or pager
   (every scrolling view but a `ScrollView`; Compose does not say which it
   is), where the only `Delete` in sight may be the next row's by now. When
   unsure, the ref is refused with iOS's message (`e4 is gone (or from an
   older snapshot); take a new snapshot`).
   So a button whose label changed and that has no id needs a new snapshot,
   where iOS would still know it.
3. **Pixels.** Frames are device pixels with `scale` 1, as in a screenshot
   and in `input`. Clicks on the preview come as fractions of the frame
   shown; rig multiplies them by the display's current size (`cur=` in
   `dumpsys window displays`), which follows rotation and `wm size`. A click
   does not read the screen, so it is quick.
4. **Text can never be a command.** `adb shell` joins its arguments and the
   device's `sh` reads the line. Every word rig sends is quoted
   (`shell::quote`), including package and activity names from an APK,
   which were not before (an activity in a nested class has a `$`).
   `input text` turns `%s` into a space and cannot escape it, so spaces go
   as `%s` and a literal `%s` goes in two calls.
5. **ASCII, one line.** `input text` cannot type anything else: rig refuses
   it before touching the field. A line break is refused rather than sent
   as Return, which would submit a one-line field and type the rest
   elsewhere.
6. **`fill`** taps the field, deletes its length both ways (the tap puts the
   cursor anywhere), then types. Select-all needs Android 12's
   `keycombination`.
7. **`escape`** is Back when the keyboard shows, else the Escape key, so it
   never leaves the screen. `back` is an extra key, Android only.
8. **Limits.** Each adb call has one (30 s for a dump, 20 s for input). "Could
   not get idle state" is tried 3 times, then says an animation is playing.
   `sim.wait` has its own loop, so each look there is one try. Dumps of one
   device go one at a time, since two at once end each other.
9. **Whose screen.** On iOS only the app rig ran answers. Here it is
   whatever is in front, which is how permission dialogs can be answered,
   and also reaches a phone's other apps. So a phone is used only when a
   run is going on it or it is named, never as the default. `ui_control =
   false` under `[node]` turns it off on this machine.

## Physical phones

They were listed and could be run on already, but nobody had tried. Changed
on the way, all without a phone to check on:

- An unauthorized, offline or otherwise unusable phone says what to do, for
  a run (before the build, not after), the screen, the stream and UI
  control.
- `adb devices` lines whose serial holds spaces (Wi-Fi pairing) are read.
- The screen is woken before the launch; `am start -W` not answering (a
  locked phone) is not a failure by itself.
- `adb install`'s common refusals say what to do (another signature, a newer
  version, "Install via USB").
- A phone slow to answer (asleep, weak Wi-Fi) does not end the run. One
  that is gone, or whose `logcat` connection drops, does, and the log says
  so.
- Foldables' warning before the `screencap` picture is skipped.
- Xiaomi's extra switch for `input` ("USB debugging (Security settings)")
  is named when it is off.

## Limits

- Plain taps and swipes: no long press, drag or pinch.
- `type` and `press` do not check that something has the focus (iOS does):
  that would cost a dump for every key typed in the preview.
- An element under the keyboard is tapped where it is, so the tap hits the
  keyboard; `rig press escape` first.
- After a swipe the content may coast on, so `scroll` is not exactly most
  of a page, and at the end it still says `scrolled`.
- A screen with an endless animation or a video cannot be read. A
  WebView's or a game's content is there only as far as the app describes
  it to accessibility.
- `logcat --pid` and exit codes over adb need Android 7 or newer.
- On a paired machine's devices since decision 026.

## Not chosen

- **A helper app or an instrumentation server** (Appium's UiAutomator2,
  Maestro): fast, any text, no idle wait, but an APK to ship, install and
  keep working on every version. The next step if the dump proves too slow.
- **scrcpy's server** for input and video: the same, though it would also
  replace the screenshot stream.
- **`uiautomator dump /dev/tty`** to skip the file: not on every version.

## To check on a device

With an emulator, then a phone (`--target android-device`):

1. `rig run examples/HelloRigAndroid --target android-emu --detach`, then
   `rig snapshot`: the title, the subtitle and `button "Tapped 0 times"`.
2. `rig tap "Tapped 0 times"`: the log prints `tapped 1 times`. Then
   `rig snapshot` and `rig tap e3` (its ref): 2 times.
3. In the app's preview: click the button. Turn the device and click again.
4. Open Settings, tap its search: `rig type 'a%s b; $(id) "c"'` types exactly
   that. `rig type é` is refused. `rig fill <the text shown> --text wifi`
   replaces it. `rig press escape` hides the keyboard, `rig press back`
   goes back.
5. In a long list: `rig scroll down`, then `rig scroll up --in <a row>`.
   A ref from before the scroll taps the right row or says it is gone.
6. `rig wait "Settings" --timeout 5`, and `--gone`.
7. Play a video: `rig snapshot` says the screen keeps changing, in under a
   minute.
8. A phone only: refuse the USB debugging prompt, then `rig run`: it says to
   accept it. Run with the screen off, and locked. Unplug it during a run:
   the log says the device is lost. `rig stop` closes the app.
9. How long `rig snapshot` takes, on both. Save the XML of a few real
   screens as fixtures in place of the hand-written ones.
