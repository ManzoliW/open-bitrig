# 014: Reading and driving the app's screen

Status: built 2026-12-15 (branch `sim-input`). Tried from the Windows PC on
the 2012 MacBook Pro (Intel HD 4000, iPhone SE 3rd gen on iOS 17.5, with
the CPU-drawn preview):

- `rig snapshot` listed HelloRig's four elements.
- Two taps (by ref and by text) and a tap by point each counted, and the app
  printed `tapped N times`.
- `rig fill --id name --text Ada` showed "Hello, Ada!".
- `rig press return` printed `submitted Ada`.
- The CPU-drawn screenshot matched.

## The problem

An agent could build an app, run it and take a screenshot, but could not
press a button. Neither could a person looking at the preview: it was a
picture. The PRD's v0.4 asks for simulator input. Decision 009 adds
accessibility snapshots (`button "Save" [ref=e4]`), which agents use far
better than coordinates on a screenshot, and which still work where the
simulator's screen draws black (013).

## Why not agent-phone (decision 009's plan)

Decision 009 planned to call the user's own `agent-phone` when installed.
It drives the simulator from outside, through private frameworks
(SimulatorKit's HID path for touches, AccessibilityPlatformTranslation for
the tree), and it needs an Apple silicon Mac. The Mac rig is tested on is a
2012 Intel MacBook Pro, and old Intel Macs are who decision 013 is for.
idb has the same shape (private frameworks, a companion to install).

## What rig does instead

rig already loads a helper into the Debug app it runs (013). The helper now
also serves **UI control**, built from public UIKit and accessibility calls
plus one private switch (see 3):

1. **One helper, two jobs.** `crates/rig-apple/src/helper.m` (was
   `cpu_preview.m`). rigd builds it once per source with the user's Xcode
   into `$TMPDIR/rig-helper/<hash>/righelper.dylib`, and `simctl launch`
   loads it with `SIMCTL_CHILD_DYLD_INSERT_LIBRARIES`. `RIG_DIR` names the
   run's folder. `RIG_FRAMES=1` turns on the CPU-drawn frames (node setting
   `cpu_preview`, off by default). `RIG_CONTROL_TOKEN` turns on UI control
   (node setting `ui_control`, **on** by default).
2. **A tiny server in the app.** After launch, the helper listens on
   127.0.0.1 at a port the system picks, and writes the port to
   `$RIG_DIR/control.json`. One request per connection: a JSON line in,
   which must carry the run's token (48 hex characters, made by rigd for
   each run, held only in rigd's memory and the app's environment), and a
   JSON line out. The work runs on the main thread, since UIKit needs it.
   The folder is emptied when the run ends, so a call afterwards says no app
   is running.
3. **The snapshot.** It walks the foreground scene's visible windows, back
   to front, collecting accessibility elements as VoiceOver would:
   `isAccessibilityElement`, else `accessibilityElements`, else subviews.
   SwiftUI appears through its hosting view's elements, but only while
   accessibility is on: on the Mac, the first snapshot of HelloRig was
   empty. When it loads, the helper calls `_AXSSetAutomationEnabled(1)` (and
   `_AXSApplicationAccessibilitySetEnabled`) from the simulator's
   `/usr/lib/libAccessibility.dylib`, the switch XCTest and KIF use, looked
   up with `dlsym`. Where it is missing, the run goes on with UIKit's
   elements only. Each element gets a
   ref (`e1`, `e2`…), a role from its traits (`button`, `text`, `textfield`,
   `switch`…), its label, value, accessibility identifier, frame in screen
   points, and whether it is enabled, selected or focused. Refs are held
   weakly until the next snapshot, so a ref to a view that went away is
   reported as gone rather than acted on.
4. **Actions.** A target is a ref, the text an element shows (its whole
   label or value first, then part of it, front-most window first), an
   accessibility identifier, or a point (in points, or as fractions of the
   screen for clicks on the preview).
   - `tap`: a text field takes focus; a switch toggles; SwiftUI and custom
     elements get `accessibilityActivate`; a `UIControl` gets
     `sendActionsForControlEvents:TouchUpInside`; table and collection rows
     get their delegate's did-select.
   - `fill`: focus, select all, `insertText:`, as typing over the text
     would. Delegates, SwiftUI bindings and change notifications all see it.
   - `type` and `press` (`return`, `delete`, `tab`, `space`, `escape`) act
     on the first responder. `return` on a `UITextField` goes through
     `textFieldShouldReturn:`, so SwiftUI's `onSubmit` runs.
   - `scroll` moves the target's `UIScrollView` (or the one under a point,
     or the largest on screen) by 80% of a page, clamped to the content.
5. **Protocol.** On the PC: `sim.snapshot`, `sim.act` (with a tagged
   `UiAction`) and `sim.wait`. Left out, the simulator is the newest run's,
   then the booted one. rigd passes them to the node as `simctl.snapshot`
   and `simctl.act`. `sim.wait` polls snapshots on the PC every 300 ms
   (default 10 s, at most 120 s), and on timeout says what the screen has.
6. **Clients.**
   - CLI: `rig snapshot`, `rig tap`, `rig fill`, `rig type`, `rig press`,
     `rig scroll`, `rig wait`.
   - MCP: `snapshot`, `tap`, `fill`, `type` (text or key), `scroll`, `wait`.
     After an action, MCP waits 0.5 s and returns the new snapshot, saving
     the agent a round trip.
   - The preview: on a live iOS run, a click taps where it lands, typed
     keys go to the focused field (batched), paste types, and the wheel
     scrolls the view under the pointer. On an emulated iPhone Duo, input
     goes to the display shown (cover or inner).

`Xcode::Replay` answers from `fixtures/replay-run/ui.json`, so the whole
path (CLI and MCP to the PC's rigd, then over a paired link to a replayed
node) is tested on Windows and Linux. The real-simulator test on macOS CI
runs HelloRig with the helper and checks four things:

- it taps the counter button, which prints `tapped 1 times` and shows
  "Tapped 1 times";
- it fills the name field, which shows "Hello, Ada!";
- it presses return, which prints `submitted Ada`;
- once the run stops, UI calls say no app is running.

## Limits

- **Only the app's own windows.** System UI (permission alerts, the
  keyboard, the home screen, other apps) is out of reach.
- **Default actions, not touches.** Gestures (long press, drag, pinch, a
  swipe that is not a scroll) are not made. A view whose only response is
  to raw touches, with no accessibility action, control or row under it,
  says so instead.
- **Accessibility quality shows.** Elements without labels appear as
  `element`; an app that hides its UI from accessibility is opaque to rig,
  as it is to VoiceOver.
- **Debug runs by rig only.** The helper is loaded through `simctl launch`;
  an app opened by hand, or a Release build with library validation, has no
  helper.
- **iOS only.** Android goes another way, with `uiautomator dump` and `adb
  shell input`, behind the same methods: see
  [020](020-android-ui-control.md).
- **The Duo preview takes clicks only while flat.** Closed, open tall or
  tent, a click is mapped through the stand-in's letterboxed screen (across
  both halves when open) to the display shown. Partly folded or mid-turn,
  the halves are turned in 3D and clicks are ignored.

## Security

The server listens on loopback only, takes one line per connection, and
refuses requests without the run's token. The token never touches disk.
The port file sits in the user's own temp folder. Paired PCs reach it only
through `simctl.snapshot` and `simctl.act`, which the node accepts only on
its authenticated, TLS-pinned node link, like the other `simctl.*` methods.
`ui_control = false` under `[node]` turns it off, and no helper is loaded
unless `cpu_preview` is on.

## Not chosen

- **agent-phone, idb.** Private frameworks, a second tool to install, and
  (agent-phone) Apple silicon only. Either could become an optional
  backend later, for real touches and system UI on Macs that can run them.
- **XCUITest** (a UI test bundle driving the app). It needs a test target
  in the user's project or a generated one, signing, and `xcodebuild test`
  for each session; too slow and invasive for "tap this now".
- **Synthesized `UITouch` events.** These are private API in the app, and
  break between iOS versions.
- **`simctl io` input.** simctl has no tap or type.
