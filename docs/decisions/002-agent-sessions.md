# 002: Agent sessions and worktrees

Date: 2026-12-12 · Milestone: M2

## Decisions

- **Where worktrees live:** `<rig home>/worktrees/<repo name>-<8 hex of
  BLAKE3(repo path)>/<branch with / turned into ->`. Keeping them out of the
  repository's folder means no `.gitignore` changes and no nested checkouts
  confusing editors, file watchers or the M4 sync. The hash keeps two repos
  with the same folder name apart.
- **Branches:** `rig/<program>-<session id>` by default. An existing branch is
  checked out instead of created, so an agent can resume a branch. Two
  sessions on one branch are refused (git allows one worktree per branch).
- **Worktrees outlive sessions:** stopping an agent never deletes its work.
  Cleaning up is `git worktree remove` for now; the app (M3) can offer it.
- **Terminal bytes are base64** in `agent.input` and `agent.output`, because a
  read can end in the middle of a UTF-8 character. Binary frames would save
  a third of the size; worth it only if agent output ever becomes a bottleneck.
- **Exit after output:** when the process ends, `rigd` closes the terminal
  (needed for ConPTY to finish the output), waits up to 2 s for the remaining
  output, then sends `agent.exit`. Clients can treat `agent.exit` as the end.
- **Scrollback:** the last 512 KiB per session, sent on `agent.attach` so a
  new client (CLI, app, browser) can redraw the screen.
- **CLI input from key events:** `rig agent attach` turns crossterm key events
  into xterm byte sequences instead of reading raw stdin, so it behaves the
  same in Windows consoles and Unix terminals. Ctrl-] detaches.
- **Sessions are in memory:** they end when `rigd` stops. Surviving a `rigd`
  restart would need a separate process per session; not needed for v0.1.

## Reference

Orca (stablyai/orca) does parallel agents in worktrees too; compare when the
reference-repo review runs before M3.
