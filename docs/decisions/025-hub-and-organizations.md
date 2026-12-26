# 025: The hub: organizations, shared machines and shared chat

Date: 2026-12-26

One `rigd`, usually on a VPS, is the **hub** of one organization. Every other
machine dials out to it, so nobody opens a port at home or needs a VPN. A
`rigd` without `[hub] enabled = true` behaves exactly as before.

## Words

- **Member:** a person. Roles: `owner`, `admin`, `member`.
- **Machine:** a `rigd` that joined, owned by one member.
- **Principal:** who a connection acts for: `Local`, `Peer(name)` (paired the
  old way, decision 004), `Member { id, role }` or `Machine { id, owner }`.
  Resolved once, at `auth`. Handlers take the principal; they never read
  token names.

## Storage

The hub keeps `~/.rig/hub.db` (SQLite through `rusqlite`, `bundled`; WAL;
numbered migrations in one place, `rig-core::hub::db`). Tables: `members`,
`machines`, `tokens` (BLAKE3 hash, principal, created, last used, revoked),
`invites` (hash, role, expiry, uses left), `audit`. Chat tables belong to
`crates/rig-chat` and live in the same file, in its own migration list.
Tokens and invite secrets are stored only as hashes.

## Listeners

- **Machines:** the TLS node listener (7421), with the certificate pinned
  by the invite code, as in decision 004.
- **People:** `[hub] listen` (default `127.0.0.1:7422`), plain HTTP for a
  reverse proxy that ends TLS at `[hub] public_url`. It serves the UI and
  `/rpc`, checks `Host` and `Origin` against `public_url`, and accepts member
  tokens only. `rigd` refuses to bind it to a non-loopback address unless
  `[hub] behind_proxy = true` (containers).

## Joining

`rig org create <name>` on the hub makes the owner. `rig invite [--role r]`
prints one code: `rig1.` + base64url of `{ v, node addr, fingerprint, public
url, secret }`. `rig join <code>` pins the full fingerprint, trades the secret
for a machine token and a member token, and starts the link. In a browser,
`<public_url>/join#<code>` does the member half. An invite expires (24 h by
default), is used once by default, and is never logged.

## Reverse links

A joined machine keeps one TLS WebSocket open to the hub and reconnects with
backoff. After `auth` it sends `link.open { info, sharing }`. From then on the
direction flips: the hub is the caller (a `Client` over that socket) and the
machine answers with the method set of `Origin::Node`. The hub registers it
in `Nodes`, so build, run, stream and sync code does not know which side
dialled.

**Relay.** A machine that wants to use another machine opens a second socket
to the hub: `auth`, then `relay.open { machine }`. The hub checks access,
sends the target `relay.accept { ticket }` over its link; the target dials
back and presents the ticket (single use, 15 s), and the hub splices the two
sockets message by message, with backpressure and no parsing. To the target
the caller is `Peer(<machine id>)`.

## Access

Running a build on a machine means running code on it: Xcode and Gradle
projects hold scripts. So:

- `sharing` is set on the machine itself: `private` (the default: only its
  owner), `ask` (its owner approves each member, once) or `org`. The hub
  checks it, and **the machine checks it again**.
- Members may use shared chats, projects, builds and jobs of the hub. Agents
  on the hub run as `rigd`'s user, so membership means shell access to the
  hub; the invite screen says so.
- `admin` adds invites, revoking and audit; only `owner` changes roles.
- `rig member remove` and `rig machine remove` revoke tokens and close live
  sockets at once.

## Shared chat (`crates/rig-chat`)

The hub owns a chat, not a connection. A **thread** has messages, tool events
and one worktree; it survives restarts and disconnects. Every event gets a
`seq` per thread; clients call `chat.open { thread, after_seq }` and then
receive `chat.event`. Messages carry the member who wrote them. One turn runs
at a time per thread; messages sent meanwhile queue, visibly. Presence (who
is here, who is typing) is broadcast and not stored. Providers sit behind one
trait: Codex app-server and Claude Code (`claude -p` with stream-json in and
out). Both use credentials the thread's owner supplied; rig never pools one
person's subscription. Approval requests go to the members instead of being
declined.

## Jobs

Every job records who started it and on which machine. A machine runs one
Apple build and one Android build at a time by default; the rest queue in
order, and the queue is visible to the organization.

## Open core

Everything above is in this repository, MIT OR Apache-2.0, with no feature
held back or licence check. The hosted service (accounts, subscriptions,
model gateway) is a separate codebase that runs unmodified hubs. The only
seam is `[hub] gateway_url` + `gateway_key`: an OpenAI- and Anthropic-
compatible endpoint that anyone can point at their own.
