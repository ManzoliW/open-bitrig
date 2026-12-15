# 012: iPhone Duo layout emulation, and simctl time limits

Date: 2026-12-14 · Builds on 006 (runs and the simulator view) and 010 (the UI)

## Why an approximation

Apple's foldable iPhone Duo has a 5.4" cover display and a 7.6" inner
display. Its simulator ships only with Xcode 27.1 and runs only on Apple
silicon, so most Macs rig users pair today (Intel Macs with Xcode 26, and
Apple-silicon Macs on Xcode 26) cannot show it at all.

Apple's own guidance makes an approximation useful: opening or closing a Duo
is a trait change (the horizontal size class goes compact ↔ regular) while
the process keeps running, and apps should lay out by size class, not by
device idiom (HIG, "Designing for iPhone Duo"). So the question "does my
layout work folded and unfolded?" is answered by running the same build on
two ordinary simulators whose size classes match the two displays, and
showing them in a foldable frame. That is what `run.start` with
`device: "iphone-duo"` does, on any Mac with Xcode 26, Intel included.

It is **layout only**, and the UI says so ("Emulated: … layout only"):

- Two processes, not one: state does not carry over when you fold; each
  display's app starts fresh. On a Duo the same process sees the trait
  change.
- iOS 27.1's Duo-only APIs cannot be emulated: `ReservedRegion`,
  `ArrangementView`, `onHingeChange`, side toolbars. rig sends no hinge
  events; posture is UI state in v1, with no hand-off between the two apps.
- The stand-ins' point sizes differ from the Duo's (375 × 667 and 744 × 1133
  against 466 × 678 and 669 × 951); size classes match, sizes do not. The
  UI letterboxes each stream into the Duo's true aspect rather than
  stretching it.
- "Open wide" (the inner display in landscape, 951 × 669) is not offered:
  it would need the iPad stand-in rotated.
- An app whose `TARGETED_DEVICE_FAMILY` is iPhone only runs on the iPad
  stand-in in iPhone compatibility mode, so it stays compact. examples/
  HelloRigDuo builds for both families (`1,2`).

## The Duo, as data

`crates/rig-proto/src/presets.rs` holds one `DevicePreset`, shaped after
flutter_device_preview's device specs: displays (id, name, size in points,
scale, size classes, corner radius, stand-in family and candidates), the
fold (`inner`, vertical axis, at 0.5) and postures with hinge angles. `cargo
test` writes it to `app/src/proto/devicePresets.ts` (with the ts-rs types),
so rigd's choice of simulators and the UI's frame use the same numbers.

| Display | Apple's size | Points @3x | Size classes (portrait) | Stand-ins, best first |
|---|---|---|---|---|
| Cover, 5.4" | 1398 × 2034 px | 466 × 678 | compact × regular | iPhone SE (3rd generation), iPhone 16e, iPhone 13 mini, then the smallest iPhone |
| Inner, 7.6" | 2007 × 2853 px (App Store shots) | 669 × 951 | regular × regular | iPad mini (A17 Pro), iPad mini (6th generation), iPad (A16), then the smallest iPad |

Postures, Apple's names: **Open tall** (default when unfolded, inner display,
180°), **Partially folded** (book, inner display, 120°: each half 30° from
flat), **Closed** (cover, 0°) and **Tent** (cover). Laptop and open wide are
not emulated.

Sources: apple.com/iphone-duo/specs (displays and resolutions),
developer.apple.com/design/human-interface-guidelines/designing-for-iphone-duo
(size classes, hinge at the centre of the inner display, postures),
developer.apple.com/help/app-store-connect/reference/screenshot-specifications
(2007 × 2853 inner screenshots).

## Choosing the stand-ins

On the node (`simctl.duo`, PC to node; `rig_apple::duo`), for each display:

1. an existing simulator named like one of the candidates, best candidate
   first; among the same name a booted one, then the newest runtime;
2. one rig made earlier (`rig Duo cover`, `rig Duo inner`);
3. otherwise rig creates one (`simctl create "rig Duo cover" <type>
   <runtime>`) of the best candidate type the newest available iOS runtime
   supports;
4. otherwise the smallest existing iPhone (iPad), by name (mini, SE and
   "e" models first; Pro, Air next; Plus, Max and 13-inch last).

The PC creates the job with both simulators in `JobInfo.duo` and the cover's
as `simulator` (older clients show the cover), then `simctl.run` gets
`displays: [{label: cover, udid}, {label: inner, udid}]`. The node builds
**once** for the cover's UDID (same Mac, same simulator architecture, so the
one `.app` installs on both), boots both while it builds, then installs and
launches on both at once. Output lines are prefixed `[cover]` / `[inner]`
(`rig: [inner] installing …` for rig's own lines; the `rig: launching` mark
stays as is, since clients look for it). A stop cancels both; when one app
fails, the other is stopped and the job fails naming the display; when both
exit, the job succeeds.

## simctl time limits and stop (found on a real Mac)

A `simctl terminate` that hung (CoreSimulator stuck) outlived `rig stop` and
blocked the next run for ten minutes. Every simctl call that waits on a
simulator now has a limit, after which the process is killed and the error
names the simulator and the way out ("… did not finish in 10 s on
simulator <udid>; it may be stuck. On the Mac, run `xcrun simctl shutdown
<udid>` …"):

| Call | Limit |
|---|---|
| `simctl list`, `list runtimes` | 60 s |
| `simctl create` | 120 s |
| `simctl bootstatus -b` (boot and wait) | 300 s |
| `simctl install` | 180 s |
| `simctl terminate` | 10 s |
| `simctl io screenshot` | 20 s |
| `plutil` (bundle id) | 10 s |

`simctl launch` runs as long as the app does, so it has no limit; on a stop
it gets `simctl terminate` (≤ 10 s) and then 5 s to end before it is killed.
Every simctl child is spawned with `kill_on_drop`, and a cancel drops the
future that owns it, so `run.stop` / `rig stop` kill an install or a boot
wait that is in progress; the boot tasks are aborted on every way out of a
run (before, a cancel while waiting for the boot left `simctl bootstatus`
running). The limit plumbing (`rig_apple::limit`) builds on every OS and is
tested with slow commands (`ping`/`sleep`) and with a shell that would
write a file if it outlived the timeout or the cancel.

## The UI

- Toolbar: the run target list gains **iPhone Duo (emulated)** when an iOS
  simulator target exists; Run sends `target: ios-sim, device: iphone-duo`.
- Preview: a run with `duo` loads `DuoPreview` on demand (shell/lazy.ts) and
  starts **both** streams (`sim.stream.start` per UDID). The pure posture
  machine is `features/preview/duo.ts` (postures, the display shown, hinge
  angles, toggle and pick transitions, easing, letterboxing), unit-tested
  with injected events. Fold / Unfold is a header button, the palette
  command "Fold / Unfold iPhone Duo" and **Ctrl+Shift+F** (⇧⌘F; Ctrl+F stays
  the log's search, and terminals keep the key). The hinge animates over
  600 ms, not at all with `prefers-reduced-motion`. Save and Copy act on
  the display shown.

## What we took from whom

- **mbdev3/react-mockframe** (MIT), `IPhoneDuo.tsx`: the idea of poses
  (closed, half-open, open), each half turned ~30° in 3D with shading, and a
  ~900 ms fold (we use 600 ms). Ideas only; our frame is our own CSS.
- **aloisdeniel/flutter_device_preview** (MIT): the device spec's shape
  (screen size, pixel ratio, safe areas, fold bounds, frame clip) for
  `DevicePreset`. No code copied.
- **Jetpack WindowManager window-testing**: test the posture state machine
  with injected inputs instead of a device (`duo.test.ts`).
- **vphone-windows**: one Fold/Unfold toggle with a shortcut, rather than an
  angle slider.
- Considered and **not used**: **x86sim** (GPL-3.0; its hinge model, 0 closed
  to 180 flat with ≤ 5° closed and a 600 ms move, is a common convention and
  we describe it in our own words, copying nothing), **anshpay/simbox** and
  vphone-windows' code (they run Apple's simulator or OS outside a Mac,
  which Apple's licence does not allow; see 006).

## Later: the real Duo

On an Apple-silicon Mac with Xcode 27.1, `simctl list devicetypes` lists an
"iPhone Duo" type. Then `simctl.duo` should prefer one real Duo simulator
over two stand-ins: `JobInfo.duo` would carry the same simulator twice (or a
`real: true` flag), the preview would stream one screen, and the fold toggle
would drive the simulator's own posture (if simctl exposes one) instead of
switching streams. The preset's numbers stay valid for the frame.
