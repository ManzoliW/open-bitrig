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
