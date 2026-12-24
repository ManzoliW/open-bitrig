# 022: Project templates and agent skills

Date: 2026-12-24 · Builds on 007 (MCP) and 008 (Android)

## `rig new`

`rig new <name> [--template ios|android] [--id com.you.app] [path]` writes a
minimal app that `rig run` takes as it is.

- **The examples are the templates.** `examples/HelloRig` and
  `examples/HelloRigAndroid` are embedded file by file with `include_bytes!`,
  and their names replaced on the way out. CI builds HelloRig with Xcode, so
  that template stays good; a test fails when a file is added to an example
  but not to the list. Release binaries and `cargo install --path` or `--git`
  see the whole repository. A crate published alone on crates.io would not,
  but rig's crates depend on each other by path and can't be published
  anyway.
- **Names.** The app's name is kept as typed where people see it (display
  name, label, greeting). Targets, modules, types and, unless the name is
  plain ASCII, the folder get an identifier: accents dropped, words joined
  (`Café Münster` is `CafeMunster`), `MyApp` when no Latin letter is left.
  Names that clash get `App` added: Windows device names, `build` (ignored by
  git), and Apple modules the app loads, such as `Security`. Refused are a few
  characters that mean something in Swift, Kotlin, Xcode settings or Android
  resources (`"`, `$`, `\`, `/`, `<`, `>`, a leading `@` or `?`), instead of
  six ways to escape them.
- **IDs.** Bundle IDs take letters, digits, hyphens and dots. Application IDs
  follow [Android's rules](https://developer.android.com/build/configure-app-module):
  two or more parts, each starting with a letter, no hyphens; and no Java
  keyword, since the ID is the package too. Kotlin-only keywords
  (`in.co.shop`) are written between backticks. Without `--id` it is
  `com.example.<name>`, and rig says that this is a placeholder.
- **Never over anything.** The folder must be new or empty, and each file is
  opened with `create_new`.
- **Line endings and the wrapper.** Text is written with LF, `gradlew.bat`
  with CRLF, on every OS. `gradlew` is executable on macOS and Linux. Windows
  has no such bit, so there rig stages it as executable in the repository it
  just made, or prints the `git add --chmod=+x` command in an existing one.
- **Git.** rig syncs and builds iOS apps from a git repository, so `rig new`
  runs `git init` unless the folder is in one, as `cargo new` does. It
  doesn't commit.
- The Android template has plain views, like the example. Compose would bring
  a second set of versions to keep in step.

## `rig skills`

Guides in the open [SKILL.md format](https://agentskills.io/specification),
in `skills/` and embedded in `rig`: `port-swift-to-kotlin`,
`port-kotlin-to-swift` and `test-app-with-rig`. They hold only the two fields
every agent needs, `name` and `description`.

- **Where they go.** From each agent's documentation:

  | | This project (default) | `--user` |
  | --- | --- | --- |
  | [Claude Code](https://code.claude.com/docs/en/skills) | `.claude/skills` | `~/.claude/skills`, or `$CLAUDE_CONFIG_DIR/skills` |
  | [Codex](https://learn.chatgpt.com/docs/build-skills) | `.agents/skills` | `~/.agents/skills` |

  Both look from the working folder up to the root of the checkout, so a
  project install goes to that root. Codex's page no longer names
  `~/.codex/skills`. Without `--agent`, both get them. Agents in rig's
  worktrees see project skills once they are committed.
- **Changed files are kept.** Beside each `SKILL.md`, `.rig-skill` holds the
  hash of what rig wrote. A file that still matches is updated by a newer
  rig; one that doesn't, or has no hash, is kept, and the command fails, until
  `--force`. The hash ignores CRLF, which git may add.
- **They name real tools.** A test in `rig-mcp` reads every call written as
  `run {"path": "ios"}` in the guides and checks its name and arguments
  against the server's own schemas.
- **Android UI control** is worded as "if your rig version refuses it", with
  the `adb` way round, so the guides hold before and after it lands.

## What we took

- [ionic-team/capacitor](https://github.com/ionic-team/capacitor): only the
  idea of making a project from a template inside the tool.
- [skiptools/skip](https://github.com/skiptools/skip) and Kotlin
  Multiplatform: nothing in rig. The guides say when they beat a port.
  Skip's docs ask for macOS 15 and advise against converting an existing Xcode
  project; Kotlin's rate Multiplatform and Compose Multiplatform stable on iOS.

## Limits

- The generated iOS project was built with Xcode, not run. The generated
  Android project was never built with Gradle: no Android SDK was at hand.
- The guides were checked against the tools' schemas, not yet used by an
  agent on a real port.
- The app has no "new project" button for this yet.
