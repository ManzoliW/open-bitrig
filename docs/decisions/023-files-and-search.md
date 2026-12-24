# 023: Files and code search

Date: 2026-12-24 · The right panel's Files tab

## What it does

The Files tab shows the active chat's worktree, read-only. Until the chat has
one, it shows the project's folder (or the checkout the chat was started on)
and says so. A search box finds files by name and text in files at once:
Ctrl+P (⌘P) goes to it from anywhere but a terminal.

## Decisions

- **rigd searches, the page ranks names.** `worktree.search` returns the
  matching lines; `worktree.files` returns the paths, and the page matches
  names with the palette's fuzzy matching, a match in the name before one in a
  folder.
- **The `regex` and `ignore` crates**, not `rg` or `git grep`: nothing to
  install, the same on every OS, and `ignore` already walks the files for the
  sync (decision 004). An index, as in fff, is not needed yet: 41,000 files
  (770 MB) took 4 to 14 s in a debug build on a 2012 MacBook Pro. `regex` has
  no patterns that run forever.
- **What git ignores is not searched**, nor `.git`, links, binary files and
  files over 1 MiB. The tree does show ignored files. Ignore files *above* the
  folder and the user's global one do not count: worktrees are in the rig
  home, which may be in a repository of dotfiles that ignores everything.
- **Limits:** 10 s, 50,000 files, about 1000 lines, 50 per file. The page says
  when there is more.
- **Never in the way.** rigd answers a connection's requests one after the
  other, so a search there would hold up typing in a terminal. These two run
  on the side, and a newer search ends the older one.
- **Opening files is safe on Windows too.** On macOS and Linux each folder is
  opened from the one before, without following links. Windows has no such
  call, so there each part of a path must be the file's real name and no link
  or junction. That also refuses `.git` by another name (`GIT~1`, `.git.`),
  devices (`NUL`) and streams (`file:stream`). A program could swap a folder
  for a link between the check and the opening, but it would run as the same
  user and could read the file itself.
- **Which folders.** An open project's own folder, any checkout of its
  repository, and its chats' and agents' worktrees. As before, only for
  clients on this computer.

## Not done

- Replacing text, editing files, syntax colors, search across projects.
- A tool for agents: they have their own search in the worktree.
- Files over the network: `worktree.*` stays off when rigd listens beyond
  this computer.
