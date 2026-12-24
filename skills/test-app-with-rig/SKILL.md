---
name: test-app-with-rig
description: Tests a mobile app like a human tester, with rig's MCP tools. Turns a plain-language scenario into steps (run, snapshot, tap, fill, wait, screenshot, logs) and reports pass or fail with evidence. Use when asked to test, try, check or reproduce something in an iOS or Android app that rig runs.
---

# Test an app with rig

Act as a tester. Use the app as a person would, compare what it shows with
what the scenario expects, and report what you saw. Don't edit the app's code
unless you are asked to fix what you find.

You need rig's MCP server (`rig mcp`). Your agent may show its tools with a
prefix, such as `mcp__rig__run`.

## 1. Write the steps

Turn the scenario into numbered steps, each one action and one result that
can be seen on the screen or in the log:

> "A user can rename a note"
> 1. Open the first note: its title shows in a text field.
> 2. Replace the title with "Groceries" and go back: the list shows "Groceries".
> 3. Start the app again: the list still shows "Groceries".

If the expected result is unclear and changes the verdict, ask, or state the
assumption in the report. Include the state the app must start in.

## 2. Start the app

- iOS simulator: `run {"path": "ios", "target": "ios-sim"}`
- Android emulator: `run {"path": "android", "target": "android-emu"}`

`path` is the project folder; leave it out for the working folder. Name a
device with `simulator` (`simulators` lists them). `run` builds, launches and
returns the app's first output. A failed build is a result: report its errors
and stop.

`run` installs over the earlier copy, so expect the app's saved data to still
be there. Don't assume a clean start: look first.

## 3. Do each step

1. Look: `snapshot {"simulator": "iPhone 17"}` lists the screen's elements,
   such as `button "Save" [ref=e4]`. Leave `simulator` out to look at the
   newest run.
2. Act:
   - `tap {"element": "e4"}`, or by its text: `tap {"element": "Save"}`, or by
     accessibility id: `tap {"id": "save"}`
   - `fill {"id": "title", "text": "Groceries"}` replaces a field's text
   - `type {"key": "return"}` presses a key in the focused field;
     `type {"text": "more"}` types into it
   - `scroll {"direction": "down"}` shows what is below
3. Check: each of these returns the screen afterwards. For anything that
   loads, use `wait {"text": "Groceries", "timeout": 20}`, or
   `wait {"text": "Loading", "gone": true}`, rather than looking again and
   again.
4. Keep evidence: the lines of the snapshot that prove it, and
   `screenshot {}` where looks matter (layout, images, colors) or a step
   fails.

Refs (`e4`) hold only until the next snapshot. If an element is missing,
scroll or wait before you call it a bug.

After the last step, and whenever something looks wrong, read
`logs {"lines": 200}` for crashes and errors, even if the screen looked right.

To start again, call `run` with the same arguments. When done, `stop {}`.

## When a tool can't do it

- **`snapshot` or `tap` is refused for this device.** Read the reason and do
  what it says, such as unlocking the phone. An Android screen that never
  stops moving can't be read: use `screenshot` and `logs` there.
- **Text on Android.** `fill` and `type` take one line of plain ASCII text.
- **Outside the app.** On iOS, system alerts and the keyboard itself are out of
  reach; long presses and drags are on both. Mark such a step "not tested". On
  Android rig acts on whatever is in front: check that it is the app under
  test before each tap.
- **A black screenshot.** Some old Macs can't draw the simulator. Use
  `snapshot`; say that looks were not checked.

## 4. Report

Give the verdict first, then a line for each step:

```
FAIL: a renamed note loses its new title after a restart
App: Notes (Debug), iPhone 17, iOS 26.2

1. PASS  Opened "Shopping"; textfield "Title" value="Shopping"
2. PASS  Filled "Groceries"; the list shows text "Groceries"
3. FAIL  After a second run the list shows "Shopping"
         Expected "Groceries". Log: "save failed: disk I/O error"

Not tested: the iCloud alert (outside the app).
```

- PASS only what you saw. Not seen, or not reached, is "not tested".
- For a failure: the shortest steps that show it, expected and actual, and the
  log lines. Try it a second time, and say if it happens only sometimes.
- Keep a guess at the cause apart from what you observed.
