# 004: Pairing, node links and sync

Date: 2026-12-12 · Milestone: M4

## Two listeners

- **Local:** `ws://127.0.0.1:7420` as before, for the app, browser and CLI
  on the same machine.
- **Node:** `wss://0.0.0.0:7421` (`[node] port`), TLS only. It is opened only
  while a pairing code is waiting or once a peer is paired, so an unpaired
  `rigd` still listens on loopback only. It serves `/rpc`, not the UI.

## TLS identity

At first need, `rigd` makes a self-signed ECDSA P-256 certificate with
`rcgen` and keeps it in `~/.rig/tls/` (`cert.der`, and `key.der`, which only
the user can read). Its **fingerprint** is the BLAKE3 hash of the
certificate's DER bytes, as hex. Peers pin that exact fingerprint; host names
and certificate authorities play no part. TLS uses `rustls` with its default
`aws-lc-rs` backend, which offers post-quantum key exchange (X25519MLKEM768);
`rustls` deprecated its `ring` backend for lacking it. On Windows it builds
with the MSVC compiler and prebuilt NASM objects, with no CMake.

## Pairing

1. On the Mac, `rig pair` opens the node listener and a pairing window: one
   code, valid for 10 minutes, for one use, and spent after 5 wrong tries.
2. The code is 16 base32 characters, shown as `XXXX-XXXX-XXXX-XXXX`. The
   first 8 are a random 40-bit secret. The last 8 are the first 40 bits of
   the Mac's certificate fingerprint.
3. On the PC, `rig node add <host> <code>` makes its `rigd` connect to
   `wss://<host>:7421/rpc`. It takes the certificate it is shown, and refuses
   to go on unless the certificate's fingerprint starts with the code's
   second half. A machine in the middle would need a key whose fingerprint
   matches 40 chosen bits within 10 minutes, which is not practical.
4. The PC sends `pair.claim { secret, name, replaces? }` as its first message.
   The Mac checks the secret in constant time, stores a new token's hash under
   `node:<pc name>`, and returns the token, its own name and its full
   fingerprint.
5. The PC stores `{ name, host, port, fingerprint, token }` in
   `~/.rig/nodes.toml` (readable only by the user), and keeps a link to the
   node: TLS pinned to the full fingerprint, then `auth { token }`. It
   reconnects with backoff when the link drops.

A second PC of the same name becomes `node:<pc name>-2`, with a token and
synced copies of its own; before, it silently took the first one's place. A PC
that pairs again with the same node (same certificate) sends its old token in
`replaces` and keeps its name. The PC likewise numbers a second node of the
same name. Existing pairings are not touched.

`rig node list` shows paired nodes with their link state, and nodes found
on the LAN. `rig node remove` forgets one; the node keeps the token until
someone revokes it on the Mac (a later `rig node revoke`).

## Discovery

While the node listener is up, `rigd` advertises `_rig._tcp.local.` with
`mdns-sd`. The instance is the host name, and the TXT record carries the
version and the fingerprint's first 8 characters. `rig node add` accepts a
discovered instance name as the host.

## Sync

The PC pushes a project's files to the node. The node keeps them in
`~/.rig/sync/<peer>/<project id>/tree`, where the project id is
`<repo folder name>-<8 hex of BLAKE3(PC path)>`.

- **Walk:** the `ignore` crate with fd's settings. Hidden files are
  included, `.git/` is always excluded, `.gitignore`, `.git/info/exclude` and
  `.rigignore` apply, the global gitignore does not (it is per user, and
  should not change what reaches the Mac), and symlinks are not followed
  (they are skipped).
- **Manifest:** `(path, size, hash, exec)` per file. Paths are relative and
  use `/`. The hash is the BLAKE3 hash of the uncompressed bytes, so
  compression never changes identity. `exec` comes from the file mode on
  Unix, and from git's index on Windows.
- **Cheap change detection** (from lore): the PC caches
  `path → (size, mtime, hash)` per project and hashes a file again only
  when its size or mtime changed.
- **Protocol:**
  1. `sync.manifest { project, files }` returns the paths the node lacks,
     comparing against the manifest it saved after the last sync.
  2. `sync.begin { project, files }` opens an upload for those files and
     returns a stream id.
  3. Binary `FileChunk` frames on that stream carry one zstd stream of the
     files' bytes, back to back, in that order. The node decompresses as
     frames arrive, splits by size, checks each file's hash, and writes it
     to a staging folder.
  4. `sync.commit { stream, manifest }` moves the staged files into the
     tree, applies `exec`, deletes files that were in the previous manifest
     but are not in this one, and saves the manifest. Files the node made
     itself (such as `.build/`) are never in a manifest, so they are never
     deleted.
- **Path safety on the node:** every path is checked: relative, no `..`, no
  backslashes or drive letters. Two paths differing only in letter case
  are refused, because APFS is case-insensitive by default.

On the PC, `rig sync [path] [--node name]` runs one sync and reports what it
sent. M5 runs a sync before each build and turns it into a job with
progress notifications.

## Not yet

Revoking tokens on the node, the web UI over the node listener (FR13),
chunking large files (lore uses FastCDC), and watching files to sync
continuously.

## Reference repositories reviewed for M4

| Repository | Verdict | What we take |
| --- | --- | --- |
| [EpicGames/lore](https://github.com/EpicGames/lore) (MIT) | BORROW | Size-and-mtime cache before hashing; hash the uncompressed bytes; compress per transfer. Later: FastCDC chunking for large binary assets. Its binary Merkle manifest is more than we need. |
| [sharkdp/fd](https://github.com/sharkdp/fd) (MIT/Apache-2.0) | BORROW | `ignore::WalkBuilder` settings: hidden files on with `.git` excluded by hand, `git_global(false)`, `require_git(false)`, a custom `.rigignore`, no symlink following, a parallel walk. |
