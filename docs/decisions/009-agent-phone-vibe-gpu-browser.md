# 009: agent-phone, Vibe and gpu-browser

Status: reviewed 2026-12-13 from READMEs and file layouts (none run yet).
Requested by William; the review was drafted on the Windows PC and checked
on the Mac (licenses, layout, requirements) before recording.

| Repository | License | Verdict | For |
| --- | --- | --- | --- |
| [govijr/agent-phone](https://github.com/govijr/agent-phone) | MIT | **Use as an optional tool**, borrow its command shape | v0.4 simulator input, snapshots, fast frames; later physical iPhones |
| [govijr/Vibe](https://github.com/govijr/Vibe) | MIT | **Borrow** two ideas (ACP agents, phone companion); reference only | Agent sessions after v0.1, phone remote |
| [govijr/gpu-browser](https://github.com/govijr/gpu-browser) | MPL-2.0 | **Reference** only | v0.4 video stream (IOSurface frames) |

## agent-phone

A single Rust binary that drives the iOS simulator for agents, with its
own MCP server:

- `snapshot` returns the accessibility tree with short refs
  (`button "General" [ref=e4]`); actions take a ref, visible text, an id
  or a point: tap, fill, type, press, swipe, scroll, `wait --text`.
- Input goes through SimulatorKit's HID path (as Simulator.app does), the
  tree through AccessibilityPlatformTranslation, and frames are read from
  the simulator's framebuffer IOSurface (tens of ms, against about 1 s for
  `simctl io screenshot`). All of these are private frameworks loaded from
  the user's Xcode behind an Objective-C shim. Tested on Xcode 27.2.
- A real iPhone works through macOS iPhone Mirroring (Vision OCR to read,
  CoreGraphics events to act); macOS 15+, Accessibility and Screen
  Recording permissions.
- **Requires an Apple silicon Mac.** Our test Mac (Intel, 2012) cannot run
  it, so nothing here is verified yet.

Why it matters for rig:

1. It is a ready model for v0.4's "simulator input", in a form agents use
   far better than coordinates on a screenshot.
2. Accessibility snapshots work even when the simulator draws black (the
   old-Mac limit in 006): an agent can still check that "Hello, rig!" is
   on screen and press the button.
3. IOSurface capture is the fix for "the live screen is screenshots, a few
   frames a second".
4. iPhone Mirroring is a path to physical iPhones without signing-heavy
   tooling.

Superseded in part by 014: rig now reads and drives the app through its
own in-app helper (public UIKit accessibility calls, any Mac, Intel
included), with the methods and MCP tools planned here. agent-phone stays
a candidate optional backend for real touches and system UI.

Plan (v0.4): the Mac node offers `sim.snapshot`, `sim.tap`, `sim.fill` and
`sim.wait` (node methods like `simctl.*`), and MCP gains `snapshot`, `tap`,
`fill` and `wait`. `rig-apple` calls the user's installed `agent-phone`
when it finds one (detected like Xcode, optional), rather than carrying
private-framework code itself: rig stays on public tools by default and
the breakage risk at each Xcode update stays in one place. Without it,
these methods say what to install. Re-review against the release current
then, on an Apple silicon Mac.

## Vibe

A native Rust (GPUI) development environment: editor, terminals, git,
coding agents, a browser agents drive over MCP, local iOS and Android
simulators, remote SSH. macOS, Windows and Linux. Closest to rig in
spirit, but its simulators are local; rig is a headless daemon that pairs
any OS with a Mac (and runs Android locally), with a web UI.

Borrow:

- **ACP** ([Agent Client Protocol](https://agentclientprotocol.com)):
  run Claude Code, Codex and OpenCode as structured agents, not only as
  terminals. A possible second mode beside rig's PTY sessions (002).
- **A phone companion** that pairs over Tailscale to follow and steer
  agents: the PRD's phone remote, with the same pairing model as nodes.

## gpu-browser

Servo drawing into IOSurfaces that a Metal renderer samples directly
(0.8 ms against 3.9 ms from paint to hand-off). Only relevant to the v0.4
video stream, as an example of zero-copy IOSurface frames on the Mac.

## Not relevant

The author's other repositories (react-native-rs, Ignite, zeroclaw,
authLambda, KafkaInRust, txn-rs, unilog_rs, playground-rs) do not touch
rig's scope.
