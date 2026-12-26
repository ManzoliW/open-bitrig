# 026: Android on other machines, iOS on this one, and a build queue

Date: 2026-12-26

iOS work always went to a paired Mac and Android work always stayed here
(decision 008). Now both go to whichever machine can do them: a laptop with
no Android SDK uses the emulators of a paired machine, and a Mac with Xcode
builds and runs its own projects with nothing paired.

## Which machine

`rigd/src/machines.rs` decides, from the `targets` of `node.info`: this
machine, then the connected nodes.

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
- `JobInfo.queued` is how many builds are ahead, and `job.queued` says when
  it changes. `status` stays `running`: a new status would have broken every
  older client's parser.

## Limits

- **Not run on real hardware yet.** The tests pair two `rigd`s with replayed
  SDKs (`tests/android_nodes.rs`, `tests/local_ios.rs`).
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
