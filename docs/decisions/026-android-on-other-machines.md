# 026: Android on other machines, iOS on this one, and a build queue

Date: 2026-12-26

iOS work always went to a paired Mac and Android work always stayed here
(decision 008). Now both go to whichever machine can do them: a laptop with
no Android SDK uses the emulators of a paired machine, and a Mac with Xcode
builds and runs its own projects with nothing paired.

## Which machine

`rigd/src/machines.rs` decides, from the `targets` of `node.info`: this
machine, then the connected nodes.

- **Machines of the organization** count when the caller may use them. One
  that asks its owner first has to be named, so that looking for a machine
  sends nobody a request.
- **One fits:** it is used. **None:** the error says what each one lacks.
- **Several fit:** the caller names one (`--node`, the app's Machine list);
  the error lists them. This machine goes by its own name. Not chosen: "this
  machine first", which would quietly use a laptop where a build box was
  meant.
- **A simulator named alone** is looked up: the run going on it first, then
  every machine's list. Android ids repeat (`emulator-5554` is the first
  emulator of every machine), so `Simulator` now says its `node`, and the
  app passes it with every preview call.
- **Nothing named:** the newest run's screen, else the booted iOS simulator,
  else the running emulator.
- **`run.start` with no target** goes by the folder: an Xcode project is
  iOS, a Gradle one Android. Both or neither: iOS when a machine can.
- **A phone is never picked unasked**, for a screenshot or a boot either
  now. It takes its name, a run on it, or target `android-device`, which
  also finds the one machine that has a phone plugged in.

**Phones are private.** With the hub, a machine is used by people its owner
may hardly know, and a phone holds a whole life. So for another machine a
physical device does not exist unless `share_phones = true` is set under
`[node]`: it is not listed, a run on it does not lead there, and naming it,
even by its exact serial, is refused with what the owner can change. The
machine that has the phone checks this, on every `android.*` call and on the
device a run ends up with; the caller's `rigd` is not trusted with it. An
emulator is known by its adb serial (`emulator-…`); everything else,
Genymotion and `adb connect` included, counts as a phone. `ui_control = false`
holds for other machines as it does here. Local use is unchanged: that is a
program of the machine's own user, on it. Members who use the hub, its owner
from another device included, count as another machine (`Asker::of`).

Xcode counts when its developer folder has `xcodebuild`; a Mac with only the
command line tools no longer offers `ios-sim`.

## Protocol

Node-only methods, next to `simctl.*`: `android.list`, `boot`, `screenshot`,
`stream.start`, `snapshot`, `act`, `run`, and `queue.enter`. The node picks
the device and answers with it. `simctl.stream.stop` and `xcode.cancel` stop
Android streams and runs too. `Simulator` gained `physical` and `node`,
`JobInfo` gained `queued`, all left out when empty.

The functions behind them are the ones this machine's own calls use. A local
job sends itself the `job.*` notifications a node would send, so both are
followed by the same code; only the sync is skipped, and the project is
built in place (`~/.rig/builds/<project>` holds an iOS build's derived data).
Diagnostics cross the link relative to the project and get the caller's path
there.

**Older `rigd`s.** A node that lacks a method gives "runs an older rigd that
does not know android.list; update rig on it". One that lacks `queue.enter`
is used as before. An older caller does not enter the queue; its build waits
on the node all the same, saying so in its log.

## The queue

A machine does one Apple and one Android build at a time (`apple_builds` and
`android_builds` under `[node]`), its own and other machines' together; the
rest wait in order (`rigd/src/queue.rs`).

- The place is taken **before** the sync (`queue.enter`), so files do not
  change under another build of the same project. It is given back when the
  build ends: a running app holds nobody up.
- A cancel, a failed sync or a dropped link gives the place up.
- A place that is **first in line but idle** is given up after
  `queue_idle_secs` (120): no build came for it, and no upload is going on.
  Every 64 KiB received starts the time again, so that a trickle does not
  hold a lane, and the time this machine spends on the sync itself does not
  count. A build that comes later than that waits at the end of the line.
- One machine, or on a hub one member with all their machines, may have
  `queue_places` (5) builds **waiting**, both lanes together; one more is
  refused, with the reason. What is being built does not count, nor do this machine's own jobs.
- `JobInfo.queued` is how many builds are ahead, and `job.queued` says when
  it changes. `status` stays `running`: a new status would have broken every
  older client's parser.

## Limits

- **Not run on real hardware yet.** The tests pair two `rigd`s with replayed
  SDKs (`tests/android_nodes.rs`, `tests/local_ios.rs`).
- A machine that keeps uploading at more than a trickle and never builds
  keeps its place. That takes a paired machine that means harm; unpair it.
- `queue_idle_secs` also covers the caller's own scan of the project, which
  the node cannot see. A first scan that takes longer costs the place, not
  the build.
- Files git ignores are not synced: a `google-services.json` or keystore kept
  out of git has to be put into the node's copy by hand. A `local.properties`
  that *is* in git names the wrong SDK there.
- Calls on one link are answered in order, so `rig sim boot` of a cold
  emulator holds up other calls to that node until it is up. A run boots in
  the background and does not.
- An Apple and an Android build of one project may overlap on one machine,
  and the second one's sync then writes to the copy the first is reading.
- A `gradlew` checked out with CRLF on Windows is run with the line ends
  fixed; other scripts with CRLF are not.
