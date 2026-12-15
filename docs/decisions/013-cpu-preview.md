# 013: CPU-drawn preview for Macs whose GPU can't show the simulator

Date: 2026-12-14 · Builds on 006 (runs and the simulator view) and 012 (Duo)

## The problem

On a 2012 MacBook Pro (Intel HD 4000, macOS 15 through a patcher, Xcode
26.3) the simulator boots and runs apps, but its screen can't be used. On
iOS 26.3 and iOS 17.5 alike, once SpringBoard takes over, `simctl io
screenshot` is black or garbled (the GPU path draws broken geometry). On the
iPad stand-in, system apps also crash
(`__UIKIT_DID_NOT_RECEIVE_A_REMOTE_CACONTEXT_FROM_COREANIMATION…`,
`+[CADisplay displays]` aborting). The app itself still lays out and draws its
layers: HelloRigDuo logged its layout on both Duo stand-ins.

So these Macs, which are exactly the ones a "build on the Mac you already
have" tool should serve, could build and run but not preview.

## What rig does

The node setting `node.cpu_preview = true` (off by default):

1. **A helper, built on the node.** `crates/rig-apple/src/cpu_preview.m`
   (since 014, `helper.m`, which also serves UI control) is about 100
   lines of Objective-C, embedded in rigd. It is built on
   first use with the user's own Xcode (`xcrun --sdk iphonesimulator clang
   -dynamiclib`, x86_64 + arm64) into
   `$TMPDIR/rig-cpu-preview/<hash of the source>/rigcpu.dylib`. rig ships
   no Apple binaries, and a changed source is built again.
2. **Loaded into the app.** `simctl launch` passes
   `SIMCTL_CHILD_DYLD_INSERT_LIBRARIES` (the helper) and
   `SIMCTL_CHILD_RIG_FRAMES_DIR` (`$TMPDIR/rig-frames/<udid>`) to the app
   (since 014: `RIG_DIR`, with `RIG_FRAMES=1`). Without `RIG_FRAMES_DIR`
   the helper does nothing. If it fails to build,
   the run goes on without it and logs why.
3. **The app draws itself.** After launch, a timer on the main run loop (5
   a second, in common modes so scrolling doesn't stop it) does the
   following:
   - it draws every visible window of the foreground scene, ordered by
     window level, with `-[CALayer renderInContext:]` at the screen's scale;
   - it writes the PNG to `frame.png`, only when it changed, writing a temp
     file and then renaming it.

   This uses the CPU only: no GPU and no render server.
4. **rigd shows it.** While a run with the setting lasts,
   `Xcode::screenshot` returns that frame in place of `simctl io
   screenshot`. So the live preview, `rig shot`, MCP screenshots and both
   Duo displays all use it unchanged; the UI already tells PNG and JPEG
   frames apart by their bytes. The frame is deleted when the run ends,
   so screenshots go back to the simulator's own screen.

Verified on the 2012 MacBook Pro: HelloRigDuo on the iPhone SE (iOS 17.5)
gave a correct 750 × 1334 frame (navigation bar, SF Symbol, title and
subtitle). At the same moment, `simctl io screenshot` was mostly black with a
broken triangle of the app. CI runs the same test on macOS
(`runs_hellorig_on_a_simulator`, with `--ignored`): it builds the helper,
loads it and gets a PNG frame.

## Limits

- **Only what the app draws on the CPU.** `renderInContext:` draws the model
  layer tree: UIKit and SwiftUI views, text, images and shapes. Metal,
  `CAMetalLayer`, video, maps and some visual effects (blur) come out blank
  or flat.
- **Only the app's own windows.** There's no status bar or home indicator
  (SpringBoard draws those), and no keyboard (it lives in another process).
  System alerts and permission prompts are missing too.
- **Only Debug runs that rig launches.** The helper is not in the app
  bundle and is never shipped.
- **It costs the app CPU time:** about 5 frames a second of main-thread
  drawing. That's why it is opt-in rather than always on.
- **Input** (taps from the preview) still goes through the simulator as
  before; only what you see comes from the app.
- **It can't help when the simulator's render server hangs.** The app's own
  Core Animation commits go through that server too, so the app never gets
  a frame to draw. See below.

## iPad simulators on an HD 4000: not usable

The Duo's inner stand-in, an iPad mini (6th generation) on iOS 17.5, does
not work on the 2012 MacBook Pro, with or without the helper.

- **The render server stalls.** backboardd's render-server thread waits
  forever in `CA::OGL::MetalContext::flush` → `-[_MTLCommandBuffer
  waitUntilScheduled]`: the host's SimMetalHost never schedules its first
  Metal command buffer.
- **Every app launch stalls with it.** Every Core Animation commit in
  SpringBoard blocks on that server, so SpringBoard logs "Received request
  to open …" and then nothing.
- **It happens even after a fresh boot,** with three minutes to settle and
  the helper left out.
- **It is the same fault as the earlier crashes.** The iPad's system apps
  aborted with "did not receive a remote CAContext" and in `+[CADisplay
  displays]`; that was the crash form of the same failure.
- **Once, the app did start on this iPad,** without the helper; that was
  probably timing.

The iPhone SE stand-in gets past this. So on such a Mac the Duo's cover
works, with its layout line and its CPU-drawn preview, and the inner
display cannot run. An iPhone cannot stand in for it either: only iPads
have a regular horizontal size class in portrait.

Two guards came out of this, both in `simctl::launch`:

- **A launch that never happens fails.** If the app has printed nothing
  after `limits::START` (2 minutes), rig asks the simulator's `launchctl
  list` whether it runs. If not, the run fails and says so. Before, it
  waited forever: 30 minutes, until stopped by hand.
- **The simulator is restarted.** The stuck open request stays queued in
  the simulator's CoreSimulatorBridge and blocks every later request, even
  `simctl terminate`, until it restarts. So rig shuts it down and boots it
  again, and the next try starts clean.

## Not chosen

- **Peach (peachsim.com)** draws a clean-room copy of UIKit and SwiftUI in
  the browser, so a layout that looks right there doesn't prove it's right
  on iOS. It is closed, needs an account, and doesn't mention foldables.
  It could become an optional "approximate preview" later.
- **simbox / x86sim** (Darling on Linux) is GPL and runs Apple's frameworks
  outside Apple's terms.
- **`drawViewHierarchyInRect:afterScreenUpdates:`** goes through the
  render server, which is what fails on these Macs.
- **Detecting a black screen and turning the preview on by itself:**
  that's a follow-up. It would need a test frame from the simulator first,
  and a garbled screen isn't black.
