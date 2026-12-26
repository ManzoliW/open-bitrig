# 026: Installing, and running the hub on a server

Date: 2026-12-26 · `scripts/install.*`, `rig hub`, `rig backup | restore`, `Dockerfile`

For users: [docs/SELF-HOSTING.md](../SELF-HOSTING.md). The hub itself is
decision 025.

## Installing

- **Scripts of our own**, `scripts/install.sh` and `install.ps1`, read from
  `main`. dist's installers are one per program, live in a release, and
  `releases/latest` skips pre-releases, so with only those it is a 404.
- They take the newest stable release and, while there is none, the newest
  pre-release (`--pre`: the newest of any kind; `--version`: that one).
- Archives are checked against the release's own `.sha256` files. That finds
  a damaged download, not a release someone took over: that needs signatures,
  which there are none of yet.
- The new programs must run and agree on their version before the old ones
  are replaced, by renaming, which works while they run.
- The place is the one rig is in already (so dist's `~/.cargo/bin` stays),
  else `/usr/local/bin` for root on Linux, else `~/.local/bin`; on Windows
  `%LOCALAPPDATA%\Programs\rig`. R's installation manager and a Debian package
  have a `rig` too: another program of that name is never replaced.
- `install.sh` changes no shell profile and says what to add. `install.ps1`
  adds to the user's PATH, as Windows installers do (`-NoPath`).

## `rig hub install`

A systemd **system** unit, `rig-hub.service`. The login service (decision 021)
needs a user session, `enable-linger`, and would run agents as root on a VPS.
For a single person's Linux machine, `rig service install --at-boot` now runs
`loginctl enable-linger` when asked.

- **User `rig`**, home `/var/lib/rig` (0700), no login shell, no
  capabilities. Its rig home is `/var/lib/rig/.rig`, the usual `~/.rig`.
  Programs are root's, in `/usr/local/bin`.
- **The sandbox** (`ProtectSystem=strict`, `ProtectHome`, `PrivateDevices`,
  `NoNewPrivileges`, a system call filter, ...) keeps the hub and its agents
  in that folder. It is no wall between members, who share the user. Left
  open: writable executable memory (Node.js) and namespaces (the agents' own
  sandboxes). `OOMPolicy=continue`: one agent out of memory does not end all.
- **Root never writes in the hub's folder itself.** Members run programs as
  `rig`, and a link they leave there could point root at `/etc`. Root uses
  `runuser`, and passes backups through pipes.
- It never restarts a running hub (that ends agents), never overwrites a
  config that was edited, and never touches the firewall: it prints the
  commands for ufw or firewalld.
- `rig hub upgrade` backs up, runs the same `install.sh` (compiled in), lets
  the *new* rig write its unit, restarts, waits for an answer, and prints how
  to go back. A changed database may not work with the older version, so going
  back means the backup too.
- `rig hub exec <command>` runs rig as the hub, as root cannot otherwise
  reach its token and rig home.
- **`[hub]` settings.** `rigd` refuses unknown config names. While this rig
  does not have `[hub]`, the section is written as comments; the first
  `rig hub install` or `upgrade` with a rig that has it turns it on, if nobody
  edited the file.

## Backups

`rig backup` writes a `.tar.zst` with a manifest first and a checksum.

- SQLite files are found by their header and copied with SQLite's backup API,
  in one step: a consistent moment, with what is only in the `-wal` file,
  without stopping writers. The `-wal` and `-shm` files are not copied.
- Not in it: `worktrees`, `sync`, `logs`, `bin`, and projects elsewhere.
- `rig restore` unpacks and checks everything first, including each database,
  refuses links and paths that leave the folder, then swaps. The old contents
  go to `before-restore-<time>`, with an old `-wal` that would damage the
  restored database.
- `rusqlite` has the version `rig-core::hub` uses: only one version of the
  SQLite library can be linked.

## Containers

- One image with rig, rigd (web UI inside) and git, as uid 10001, `/data` as
  its home. Agents run in it, so it is also their sandbox; tools they need go
  into an image `FROM` it. tini ends their orphans.
- 7422 listens on all addresses *inside* the container (`behind_proxy`), and
  only Caddy reaches it. The example publishes 443 and 7421. Certificates come
  over 443 (TLS-ALPN), so 80 stays closed.

## Releasing

1. Merge to `main`; `Self-hosting` and `CI` are green.
2. Set the version in `Cargo.toml` and `app/src-tauri/Cargo.toml`, update both
   lock files, commit.
3. `git tag v<version> && git push origin v<version>`: `Release` makes the
   archives, then `Desktop bundles` adds the apps.
4. On a clean machine: the commands of README's "Install".
5. `gh workflow run image.yml -f tag=v<version>`. The first time, make the
   package public (GitHub › the package › Package settings) and use its name
   in `deploy/docker-compose.yml`.

The first tag without `-rc` also makes `releases/latest` work.

## Testing

`scripts/test/`: `install.sh` and `install.ps1` in temporary folders;
`hub.sh`, the whole life of a hub on a throwaway machine with systemd;
`image.sh`, a built image. The `Self-hosting` workflow runs all of them.
