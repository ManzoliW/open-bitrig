# 010: UI overhaul (workspace layout and features)

Date: 2026-12-14 · After M7 (0.1.0-rc.5)

## Why

The first UI proved the protocol but not the product: a sidebar of forms,
an empty centre, the simulator buried inside a run's tab, and paths typed
by hand. Bitrig (chat beside a live app preview) and Orca (projects →
worktrees → agents, status and diffs) set the bar testers compare us to.

## Decisions

- **Layout.** Toolbar on top (project, scheme, device, Run/Stop), then
  sidebar | tabs (agents, builds) with a bottom drawer | preview pane, and
  a status bar for this machine and the paired nodes. `src/shell/Workspace.tsx`
  arranges the regions and nothing else.
- **One folder per feature** under `app/src/features/` (toolbar, sidebar,
  agents, build, drawer, preview, statusbar, palette, onboarding), each with
  its own components and CSS. Shared state and rigd calls live in
  `src/shell/store.tsx` (`useWorkspace()`); features add to it in small,
  separate blocks so parallel branches merge cleanly.
- **The run's screen lives in the preview pane**, always visible, not inside
  the run's tab. The pane shows the newest run with a simulator, live while
  it runs.
- **Lightest dependencies.** Added: `lucide-react` (icons; only the icons
  used are bundled). Rejected:
  - `react-resizable-panels` 4.x: grids, tab workspaces and drag-and-drop in
    a 268 KB bundle; `src/ui/Splitter.tsx` (≈90 lines, pointer + keyboard,
    sizes remembered in localStorage) covers our three dividers.
  - Radix / shadcn, cmdk, Tailwind: small own components and CSS variables
    are enough for a single-window app; revisit if menus or dialogs grow
    complex enough to need focus-trapping libraries.
  - [RustJX](https://github.com/rustjx/rustjx) (server-rendered React in
    Rust): rig's UI is a client app loaded from loopback inside Tauri, so
    SSR buys nothing, and V8 in `rigd` would cost tens of MB and a native
    download at build time.
- **Design tokens** in `src/styles.css` `:root`: colours, radii, spacing,
  sizes, monospace font. Dark by default, light when the OS asks (or
  `data-theme="light"` on `<html>`). Features use variables, never raw
  colours.
- **E2E in worktrees.** `RIGD_BIN` lets `app/e2e` use a `rigd` built in
  another checkout, so a UI-only worktree need not build the daemon.

## Work split (Phase 1)

Each stream owns its folders; `store.tsx`, `Tabs.tsx`, `styles.css` (tokens)
and `e2e/agents.spec.ts` are shared and edited minimally.

| Stream | Owns | Delivers |
| --- | --- | --- |
| A Toolbar | `features/toolbar`, `features/palette` | project / scheme / target pickers, Run, Build, Stop, Ctrl+K palette, shortcuts |
| B Preview | `features/preview` | device frame, live status, screenshot, fit and zoom, empty state with Run |
| C Build output | `features/build`, `features/drawer` | Issues list, build and app log drawer, progress in the tab |
| D Onboarding | `features/sidebar`, `features/onboarding`, `features/statusbar`, `src-tauri` | folder picker, first-run steps, pairing from the UI, node details |
| E Agents | `features/agents`, `crates/*` (one new method) | new-agent dialog, status badges, worktree diff review |

## Agent diff

Stream E, for reviewing what an agent did (Orca's "changes" view).

- **`agent.diff { id } → { base, files: [{ path, old_path?, status, additions,
  deletions, binary }], patch, truncated }`.** `status` is `added`,
  `modified`, `deleted` or `renamed`. Paths are git's (`/` separators, not
  quoted: `core.quotePath=false`).
- **Compared against the commit the worktree was at when the session
  started**, recorded by `rigd` at `agent.spawn` (`git rev-parse HEAD`). Not
  the repository's current `HEAD` (it moves while agents work) and not a
  merge-base (wrong for a resumed branch, which already has earlier work).
  `AgentInfo` also gained `started_ms` for "started 5m ago" in the UI.
- **Everything the agent left, without touching its index:** `rigd` copies the
  worktree's index to a scratch file, runs `git add -A` into it
  (`GIT_INDEX_FILE`), and diffs that against the base with `-M`. One `git diff`
  thus covers commits, staged and unstaged edits, deletions, renames and
  untracked files (ignored files stay out). Copying the index keeps the stat
  cache, so this is fast on big trees; the agent's own `git status` and
  staging are unchanged. The objects `git add` writes are loose and get
  garbage-collected like any other.
- **The patch is capped at 2 MiB** (`AGENT_DIFF_MAX_PATCH`), cut at a line
  boundary, with `truncated: true`; the file list and counts are always
  complete. The UI draws one file at a time and the first 2000 lines of it,
  with "Show all", so a huge diff never blocks the page.
- **No new crates:** the user's `git`, as for worktrees. No diff library in the
  UI either: a ~100-line splitter and line classifier
  (`features/agents/diff.ts`).
- **UI:** each agent tab has a Terminal | Changes switch; the terminal stays
  mounted (and attached) while Changes shows. Changes reloads each time it is
  shown and on Refresh; no polling.
- **New-agent dialog** (native `<dialog>`, so focus trapping and Esc come
  free): presets Claude Code (`claude`), Codex (`codex`) and Shell (`cmd` on
  Windows; elsewhere `sh -c 'exec "${SHELL:-sh}" -l'`, the user's login
  shell, since the browser cannot read `$SHELL`). Arguments are split like a
  shell would for words and quotes.
- **Terminal colours** come from the design tokens (`--bg`, `--text`,
  `--accent`, …) and follow theme changes, so light mode has a light terminal.

## Fix loop (stream A)

Closes the loop agent edits → build/run → errors back to the agent → rebuild.

- **"Fix with agent"** on a failed job's tab, "Send N issues to agent" in
  the drawer's Issues (the issues the filter shows), and a per-row action.
  The message (`features/fix/fix.ts`, pure and tested) is one instruction
  line, then `file:line:col: severity: message` per issue, errors first,
  using the diagnostic's repository-relative `file`: the agent works in its
  own worktree, so the built checkout's absolute `path` would point it at
  the wrong files. At most 30 issues, then "… and N more not listed". A
  failure with no parsed issue sends the last 60 log lines instead.
- **Typed as one bracketed paste** (`ESC[200~ … ESC[201~`, newlines as
  `\r` like a terminal's paste) and then Enter, through `agent.input`, so a
  TUI such as Claude Code takes the lines as one message. The text cannot
  close the paste early (paste markers in it are dropped).
- **Which agent:** the running agents of the job's repository. One gets it
  at once; several get a small menu with the one whose worktree was built
  first, else the newest; none offers "Start Claude Code with these errors"
  (`spawnAgent` with the message as Claude's prompt argument). The agent's
  tab is shown after sending.
- **Source in the toolbar:** the main checkout or one of the project's
  agents' worktrees. It defaults to the worktree of the agent whose tab was
  shown last (build tabs do not change it), and a pick holds until another
  agent's tab is shown. Run, Build and their shortcuts use it plus the
  sub-folder field. Jobs of the project's worktrees count as the project's
  (toolbar status, Stop).
- **The job → agent link is rigd's job `project`**: for a worktree build it
  is the worktree, so the UI finds the agent whose worktree was built from
  the job itself (also after a reload) instead of keeping its own map.
- **Daemon change:** `build.start`, `run.start`, `project.schemes` and
  `sync.run` resolved a path to its repository with `git
  --git-common-dir`, i.e. the *main* checkout, and then refused a worktree
  folder as "not inside" it (worktrees live under rigd's home). They now
  use `build::checkout_root`: a path inside a known agent worktree (any
  session since rigd started, running or exited) is built as that
  worktree, synced to the node as its own project; any other path behaves
  as before. Only worktrees rigd made are accepted this way, so this opens
  no new folders to builds. Tests: `worktree_holding` unit test and
  `tests/build.rs::a_folder_in_an_agent_worktree_builds_the_agents_checkout`.

## Ship an agent's work (stream B)

Orca's review-then-ship step: the Changes view can now act on what it shows.

- **Five methods, all on the agent's id** (`crates/rigd/src/agents.rs`, git
  work in `rig_core::worktree`):
  - `agent.ship_info { id } → { into, uncommitted, ahead, gh }`: the main
    checkout's branch (`null` if detached), uncommitted files in the
    worktree, commits `into` lacks, and whether `gh` is on `PATH`. The UI
    labels and enables its buttons from it.
  - `agent.commit { id, message } → { commit }`: `git add -A` and `git commit`
    in the worktree with the user's own identity and hooks. Allowed while
    the agent runs (it is the user's call); "nothing to commit" is an error.
  - `agent.merge { id } → { outcome, into, commit? | paths? }`, `outcome` one
    of `up_to_date`, `fast_forward`, `merge_commit`, `conflict`. Runs in the
    **main checkout** on whatever branch it has checked out: rig never
    switches branches for the user.
  - `agent.discard { id, kill? }`: `git worktree remove --force`, then
    `git branch -D`, then the session leaves `agent.list`.
  - `agent.pr { id, title? } → { url }`: `git push -u origin <branch>`, then
    `gh pr create --head <branch> --fill` (or `--title`). Not tested against
    GitHub; the button shows only when `gh` is found.
- **Merge safety.** Refused when the main checkout has uncommitted changes to
  tracked files (the error names up to three); untracked files are allowed,
  since git itself refuses to overwrite one. Refused when the worktree has
  any uncommitted change ("commit first"), so what merges is exactly what
  was reviewed and committed. Fast-forward when `into` is an ancestor, else
  `merge --no-ff` with `Merge branch '<b>' into <into>`. On failure rig
  collects the unmerged paths, runs `git merge --abort` (the checkout was
  clean, so this restores it exactly) and returns `conflict` with them. A
  conflict is a result, not an error: nothing failed, and the UI lists the
  files. Nothing is ever forced; the user resolves conflicts in their own
  tools (or asks the agent to merge `into` first).
- **Discard needs the agent stopped.** A running agent is refused unless
  `kill: true`; the UI's confirm step names the branch and, when the agent
  runs, says it will be stopped and sends `kill`. Windows keeps a folder busy
  briefly after its process ends, so removal is retried for ~2 s.
- **No new crates**: the user's `git` and `gh`, called like the rest of
  `worktree.rs`; `gh` is found by walking `PATH` (`gh.exe` on Windows).
- **UI** (`features/agents/ShipBar.tsx`, actions in `ship.ts`, exposed as
  `ws.ship` in the store): under the Changes header, a commit message box
  (Ctrl+Enter commits) with Commit, "Merge into <branch>", Open PR (only with
  `gh`) and Discard… (a native `<dialog>` confirm). Results and errors show
  inline under the bar; conflicts as a list of paths. After every action the
  diff, ship info and agent list reload; a discarded agent's tab closes.

## Agent attention and push (streams C+D)

Users run several agents at once and need to know which one needs them,
without the UI polling everything every 2 s.

### Push (D)

- **Four notifications** (`rig-proto`, pushed by `rigd`):
  - `agent.changed` → the whole, current `AgentInfo`: on spawn, exit (and so
    kill), attention change. Not for output alone.
  - `agent.removed { id }`: on `agent.discard`.
  - `project.changed { projects }`: the whole list after an open that added
    a project, or a close.
  - `node.changed` → the `NodeListResult` `node.list` returns, after pairing,
    `node.remove`, a link going up or down, or mDNS seeing a node come or go.
    `Nodes` and `Discovery` signal a `tokio::sync::Notify`; one task in
    `ServerState::start` recomputes the list and sends it only if it differs
    from the last one sent (links retry with backoff and report the same
    `offline` state again and again).
- **No subscription method: every authenticated local socket gets them**,
  as with `job.*`. Each local client is a UI or the CLI wanting the same
  lists, the traffic is tiny, and an explicit subscribe would be one more
  thing to get wrong on reconnect. Node-listener sockets (paired machines)
  do not get them. They travel on one broadcast (`events.rs`), forwarded
  per connection like the job one; a client that falls 1024 messages
  behind loses some (logged), which the safety refresh below repairs.
- **Every notification carries whole state**, never a delta, so the UI
  needs no ordering care: it subscribes, then fetches once, and whichever of
  a reply and a notification comes last is right. The one exception is the
  `agent.spawn` reply, whose copy may be older than an `agent.changed` that
  overtook it: it is only added when missing (`shell/lists.ts`).
- **The 2 s poll is gone**; a 30 s `refresh()` stays as a safety net (lost
  notifications, `node.info` run targets). `node.info`'s uptime is counted
  in the UI from the one fetch; agent ages tick on a 15 s local clock.
  `refresh()` after actions (ship, pairing) stays and is no longer needed;
  open/close project and spawn now apply their reply directly.
- Reconnecting builds a new `RigClient` and so a new `WorkspaceProvider`,
  which fetches again: nothing extra to do.

### Attention (C)

Detected in `rigd`, not the UI, so it works with the tab closed and serves
the CLI later. `AgentInfo` gained `attention` (`none | waiting | done |
failed`), `attention_message` (the notification's text, if any) and
`last_output_ms`. Each session has a watcher task reading its output.

- **Signals, in order of trust:**
  1. **Desktop-notification sequences** in the PTY output: OSC 9 (iTerm2),
     OSC 777 `notify` (rxvt, Ghostty) and OSC 99 (kitty) → `waiting`, with
     the text. OSC `9;<number>;…` is ConEmu/Windows Terminal's progress bar
     and working folder (`9;4`, `9;9`), not a notification; kitty's `p=?`
     query is not either.
  2. **A bare `BEL`** → `waiting`. A `BEL` terminating an OSC (window
     titles, which Claude Code sets constantly; hyperlinks) or inside a
     DCS/APC/PM/SOS string is a terminator, not a bell; CAN/SUB and a new
     `ESC` abort a string. The scanner keeps state across reads
     (`attention.rs`, pure, unit-tested). A bell within 1 s of the user's
     input is the program answering a key (a shell's bell at an empty
     prompt) and is ignored.
  3. **Quiet after a burst**: output, then none for 5 s → `waiting`, once per
     burst. Output within 1 s after `agent.input` or `agent.resize` is echo
     or redraw (a TUI repaints on resize, which tab switches cause), so it
     does not start a burst.
  4. **Exit**: code 0 → `done`, other codes → `failed`; killed (no code) →
     `none` (whoever killed it knows).
- **Why all three output signals.** Claude Code fires its notification
  "when Claude finishes a task or pauses for a permission prompt", but by
  default only as a desktop notification in Ghostty, Kitty and iTerm2, a
  silent bell in Apple Terminal, and *nothing in other terminals* — which
  includes rig's; the user can set `preferredNotifChannel` to
  `terminal_bell` to get a `BEL` everywhere
  ([terminal config](https://code.claude.com/docs/en/terminal-config#get-a-terminal-bell-or-notification)).
  Codex's TUI notifies on `agent-turn-complete` and `approval-requested`;
  `tui.notification_method` defaults to `auto`, which "prefers OSC 9
  notifications" where the terminal seems to support them and "falls back
  to BEL (`\x07`) otherwise", and `tui.notification_condition` decides
  between only when `unfocused` and `always`
  ([advanced config](https://learn.chatgpt.com/docs/config-file/config-advanced.md)).
  So sequences and bells are precise when present, and idle detection
  covers Claude Code's default (its spinner animates while it works, so
  quiet really means waiting). rig never spoofs `TERM_PROGRAM` to get
  Claude Code's notifications. Not taken yet: Claude Code also reports
  working/waiting/done through the OSC 7501 Program Status Protocol to
  terminals that announce support; answering its query from `rigd` would be
  the most exact signal and is a follow-up.
- **Known false positives**: a program that prints, then sleeps more than
  5 s without output (a quiet build in a shell agent) reads as `waiting`.
  Accepted: the cost is a badge, and seeing the tab clears it.
- **Clearing**: `agent.input` clears `waiting` (the user is answering);
  the new `agent.seen { id }` clears any attention. The UI calls `agent.seen`
  whenever an agent with attention is the active tab in a focused, visible
  window (`document.hasFocus()` and `visibilityState`).
- **UI** (`features/agents/attention.ts`, pure and tested; wired by
  `useAttention.ts` from the store): a bell badge on the sidebar row and the
  tab, apart from the status icon (yellow waiting, green done, red failed),
  `(N) rig` in the window title, "N agents need you" in the status bar
  (click opens the first), and a desktop notification when an agent starts
  needing the user — or changes kind, waiting → done — unless the window is
  focused with that agent's tab shown. Attention already set when the page
  loads is not notified again.
- **Desktop notifications**: `tauri-plugin-notification` 2.8.1 (Rust and
  `@tauri-apps/plugin-notification` 2.8.1, matching Tauri 2.13;
  `notification:default` in the capability; no OpenSSL: `notify-rust`,
  `zbus` on Linux, WinRT toasts on Windows) in the app, the Web
  Notification API in a browser. Permission is asked only from a click:
  a "Turn on notifications" offer in the status bar (dismissible) or the
  palette's "Turn on agent notifications"; never on load. "Turn off agent
  notifications" in the palette, remembered in localStorage
  (`rig.notifications`). In a browser a click on the notification focuses
  the window and opens the agent's tab; the Tauri plugin reports no clicks
  on desktop, so there it only brings the app forward (OS default).
- **Tests**: `attention.rs` unit tests (bells, OSC terminators, split
  reads, ConEmu codes, idle state machine); `tests/push.rs` (a second
  client sees spawn, kill, discard, project open/close; a bell gives
  `waiting` before idle could, input clears it, exit 0 gives `done`,
  `agent.seen` clears it; an OSC 9 carries its message; quiet → `waiting`,
  exit 3 → `failed`); vitest for title count, which notifications fire and
  list updates; `e2e/attention.spec.ts` (two windows see changes within
  1.5 s, a bell gives a badge and `(1) rig`, showing the tab clears them).
  Not covered by tests: `node.changed` (needs a paired node) and the Tauri
  notification itself.

## Bundle size (stream F)

`npm run build` emitted one 696 KB chunk (199 KB gzip), so the connection
screen waited for xterm.js and every dialog. Measured with a small plugin in
`vite.config.ts`, off unless asked (`RIG_BUNDLE_REPORT=1 npx vite build`;
PowerShell: `$env:RIG_BUNDLE_REPORT=1; npx vite build`): per chunk, raw and
gzip size, startup or lazy, and the largest packages/folders in it. No new
dependency. Before, pre-minify: react-dom 524 KB, `@xterm/xterm` 403 KB,
`@xterm/addon-unicode11` 37 KB, our features ≈ 150 KB, lucide-react 27 KB.

| JS chunk (Vite's kB) | before raw / gzip | after raw / gzip | loaded |
| --- | --- | --- | --- |
| `index` (React, App, connection screen) | 695.9 / 198.9 | 226.7 / 71.5 | startup |
| `Workspace` (shell, toolbar, sidebar, builds, preview, drawer, status bar) | – | 92.4 / 29.4 | startup, fetched while the socket connects |
| `AgentTerminal` (xterm.js, fit, unicode11; plus its 4 KB CSS) | – | 359.6 / 93.2 | first agent tab, or idle preload |
| `ChangesView` (diff, ShipBar) | – | 8.7 / 3.2 | Changes, or idle preload |
| `PairDialog` | – | 4.7 / 2.1 | first "Pair a Mac", or idle preload |
| `Palette` (+ 1 KB CSS) | – | 3.5 / 1.6 | first Ctrl+K, or idle preload |
| `NewAgentDialog` | – | 2.8 / 1.2 | first "+ Agent", or idle preload |

Startup JS: 696 → 319 KB raw, 199 → 101 KB gzip; the connection screen
needs only `index`. CSS: 45 KB in one file before; now 6 KB + 34 KB
(Workspace) at startup.

- **Split by need**: `src/shell/lazy.ts` holds every `React.lazy` and its
  `import()`; a lazily loaded module must not be imported statically
  anywhere else, or it folds back into the main chunk. `App.tsx` starts
  `import("./shell/Workspace")` at module load, so it downloads in parallel
  with the WebSocket handshake. `NewAgentButton` moved out of
  `NewAgentDialog.tsx` so the button stays in the shell and the dialog does
  not.
- **Fallbacks** are `null`: the terminal and Changes view are absolutely
  placed in `.agent-body`, dialogs are overlays, so nothing shifts. An
  empty box classed like a terminal would also take clicks and keystrokes
  meant for xterm.
- **Shortcuts** stay in the Toolbar (Workspace chunk); Ctrl+K sets state and
  the palette renders when its chunk arrives, so the first press works. The
  pair dialog mounts the first time `pairing` is set and stays mounted.
- **Theme**: `applySavedTheme()` moved from the Toolbar module to
  `main.tsx`, so the connection screen is already in the saved theme.
- **Preload**: once the workspace is up, `preloadWhenIdle()`
  (`requestIdleCallback`, `setTimeout` on WebKit) fetches the five lazy
  chunks, so the first terminal or palette opens without a network wait.
- **No `manualChunks`**: `index` is ~95 % React already, and rigd serves the
  UI from loopback or Tauri's assets, so a separate vendor chunk would add a
  request without helping first paint or caching. `chunkSizeWarningLimit`
  is back to Vite's default (largest chunk 360 KB).
- **Checked**: lucide-react is imported per icon (named imports, ESM; 25 KB
  pre-minify for ~40 icons); all `src/proto` imports are `import type`.
  The CSP (`default-src 'self'` in rigd and Tauri) covers the extra
  same-origin script and style chunks; the Playwright suite runs under
  rigd's real CSP.
