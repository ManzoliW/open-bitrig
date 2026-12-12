# 001: How local clients authenticate

Date: 2026-12-12 · Milestone: M1

## Context

PRD » Protocol and API says every socket starts with `auth { token }`, tokens
are random 256-bit values, and tokens are stored hashed. Clients on the same
machine (the `rig` CLI, the desktop app, `rig mcp`) need a token without any
pairing step.

## Decision

- On start, `rigd` makes sure `<rig home>/local-token` exists (64 hex
  characters from the OS random source) and that its BLAKE3 hash is in
  `<rig home>/tokens.toml` under the name `local`.
- `tokens.toml` holds only hashes. `local-token` holds the plain token so local
  clients can read it; on Unix both files are mode 0600, on Windows they rely on
  the user profile folder's permissions.
- `rigd` checks a token by hashing it and comparing hashes, so timing does not
  leak how much of a guess was right.
- Paired nodes (M4) add their own named entries to `tokens.toml`.

## Consequences

- Anyone who can read the user's files can drive `rigd`. This is the same trust
  boundary as the user's shell, SSH keys and git credentials.
- Rotating the local token: stop `rigd`, delete `local-token`, start `rigd`.
- `rig status` gives a clear message when `local-token` is missing (rigd never
  started) or when nothing listens on the port (rigd not running).
