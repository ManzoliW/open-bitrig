# 025: The hub: organizations, shared machines and shared chat

Date: 2026-12-26

One `rigd`, usually on a VPS, is the **hub** of one organization. Every other
machine dials out to it, so nobody opens a port at home or needs a VPN. A
`rigd` without `[hub] enabled = true` behaves exactly as before.

## Words

- **Member:** a person. Roles: `owner`, `admin`, `member`.
- **Machine:** a `rigd` that joined, owned by one member.
- **Principal:** who a connection acts for: `Local`, `Peer { name, member }`
  (paired the old way, decision 004, or a guest through the hub, for a
  member), `Member { id, role }` or `Machine { id, owner }`. Resolved once, at
  `auth`. Handlers take the principal; they never read token names.
- **Caller:** the member a request is for, kept for the task that serves it
  (`rigd::principal::caller`). Starting a job and reaching a machine read it,
  so code between them needs no extra parameter. Work that goes on in its own
  task keeps it with `principal::carry`; without a caller, the organization's
  machines refuse. `Local` acts for the machine's own member: on the hub,
  whoever made the organization. If that member is removed, `Local` on the
  hub has no rights in the organization until they sign in as a member.

## Storage

The hub keeps `~/.rig/hub.db` (SQLite through `rusqlite`, `bundled`; WAL;
numbered migrations in one place, `rig-core::hub::db`). Tables: `members`,
`machines`, `tokens` (BLAKE3 hash, principal, created, last used, revoked),
`invites` (hash, role, expiry, uses left), `audit`, `org` (its name) and
`schema_versions`. Chat tables belong to `crates/rig-chat` and live in the
same file, in its own migration list (`hub::db::migrate(conn, "chat", …)`).
Tokens and invite secrets are stored only as hashes. A joined machine keeps
its two tokens, its sharing and whom it allows in `~/.rig/joined.toml`,
readable by its user only.

## Listeners

- **Machines:** the TLS node listener (7421), with the certificate pinned
  by the invite code, as in decision 004. It takes member tokens too: the
  `rigd` of a joined machine passes `invite.*`, `member.*`, `machine.list`,
  `machine.remove` and `audit.list` on to the hub as its member, one
  connection per call, so `rig` works the same on every machine.
- **People:** `[hub] listen` (default `127.0.0.1:7422`), plain HTTP for a
  reverse proxy that ends TLS at `[hub] public_url`. It serves the UI and
  `/rpc`, checks `Host` and `Origin` against `public_url`, and accepts member
  tokens only. `rigd` refuses to bind it to a non-loopback address unless
  `[hub] behind_proxy = true` (containers), and refuses a `public_url` that
  is not `https` unless it is a loopback address. Without a `public_url`, it
  answers at the address it listens on, and invites and `org.info` name no
  address for browsers: that one means nothing on another computer. The proxy must pass `Host` through
  and set `X-Forwarded-For`; its last entry is the client's address.

The local token works on the local listener only, and that listener takes no
other token. When it is bound beyond loopback, it gives no access to
`org.*`, `invite.*`, `member.*`, `machine.*`, `audit.*` or `hub.*`.

Ten wrong secrets from one address (one /64 for IPv6) within a minute stop
that address from claiming invites and pairing codes for the rest of it.
Tokens stay accepted: they are 256 random bits, and refusing them would lock
out everyone behind the same router. At most 128 connections from other
machines may be authenticating at once, and one address may have 16 that have
not authenticated yet, within which it may send 64 KiB (`rigd/src/gate.rs`).
After that a message may be 16 MiB on the TLS listener, where file lists of
big projects come in, and 1 MiB on the one for people.

## Joining

`rig org create <name>` on the hub makes the owner. `rig invite [--role r]`
prints one code: `rig1.` + base64url of `{ v, node addr, fingerprint, public
url, secret }`. `rig join <code>` pins the full fingerprint, trades the secret
for a machine token and a member token, and starts the link. In a browser,
`<public_url>/join#<code>` does the member half. An invite expires (24 h by
default), is used once by default, and is never logged. An invite that is
wrong, used, revoked or expired gets the same answer.

`rig invite --device` makes a code that signs the caller in on another
device instead of adding a member; any member may make one. `rig org create`
prints one for the owner.

## Reverse links

A joined machine keeps one TLS WebSocket open to the hub and reconnects with
backoff. After `auth` it sends `link.open { info, sharing, allowed }`. From
then on the direction flips: the hub is the caller (a `Client` over that
socket).

The link carries control only: `relay.accept` and `link.machines` (which
other machines this one's owner may use) from the hub, `link.changed` (new
sharing) from the machine. Builds, runs, streams and syncs, the hub's own
included, each go over a relay connection. So the machine knows for which
member every connection is, and one build cannot hold up another's.

**Relay.** A machine that wants to use another machine opens a second socket
to the hub: `auth`, then `relay.open { machine }`. The hub checks access,
sends the target `relay.accept { ticket, caller, member }` over its link; the
target checks its own sharing, dials back and presents the ticket with
`relay.join` (single use, 15 s, only for the machine it was sent to), and the
hub splices the two sockets message by message, with backpressure and no
parsing. On that socket the target answers with the method set of a paired
node; the caller is `Peer(org-<machine id>)`, or `org-hub-<member id>` for the
hub, and synced copies are kept apart by that name.

`Nodes` lists these machines next to the paired ones, so build, run, stream
and sync code does not know which kind it has. It opens a relay connection
the first time one is needed, per member, and closes it after some minutes
without use. Machines are known by id; the hub also gives each a name of its
own (a second `mac` becomes `mac-2`), and one that has the name of a node
paired here is listed by its id. A job hears only the node it was given to.

## Access

Running a build on a machine means running code on it: Xcode and Gradle
projects hold scripts. So:

- `sharing` is set on the machine itself: `private` (the default: only its
  owner), `ask` (its owner approves each member, once) or `org`. The hub
  checks it, and **the machine checks it again**. `rig machine share` and
  `rig machine allow` work on the machine itself only, so neither the hub nor
  a stolen member token can open a machine up. Taking access back closes the
  connections it had allowed. Requests to use an `ask` machine are kept in
  the hub's memory and shown to its owner in `machine.list`.
- The target trusts the hub for one thing: who is calling. A hub that was
  broken into could name a machine's own owner, and so run code on it. And
  the hub sees what it relays. Join only a hub you would trust with that.
- What a member may call on the hub is a list of what is allowed
  (`principal::FOR_MEMBERS`). `agent.*`, `codex.*`, `worktree.*`,
  `provider.detect`, pairing and node management are not on it. A `path` from
  a member must be inside an open project of the hub or a worktree made
  there; only admins open and close projects.
- Members may use shared chats, projects, builds and jobs of the hub. Agents
  on the hub run as `rigd`'s user, so membership means shell access to the
  hub; the invite screen says so. Decision 028 proposes how to change that.
- An agent in a shared chat has the access of the member whose message it
  works on, for that turn and that worktree (`principal::FOR_AGENTS`,
  decision 027).
- The audit log names the member's id next to their name: members choose
  their names, and two may choose the same.
- `admin` adds invites, revoking and audit; only `owner` changes roles.
- `rig member remove` and `rig machine remove` revoke tokens and close live
  sockets at once, with what they were relaying and the jobs the member had
  started on the hub. A new role closes the member's sockets too; clients
  connect again with it. Nothing a closed connection still sends is handled;
  it is read and thrown away for two seconds at most, so that the reason for
  closing arrives.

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

Every job records who started it (`started_by`) and on which machine. A
machine runs one Apple build and one Android build at a time by default; the
rest queue in order, and the queue is visible to the organization. See
decision 026. A member's builds count together, from whichever machine they
come. A job is stopped by whoever started it, the owner of the machine it
runs on, or an admin; running a project again replaces only one's own run.

## Open core

Everything above is in this repository, with no feature
held back and no licence check in the program. The hosted service (accounts, subscriptions,
model gateway) is a separate codebase that runs unmodified hubs. The only
seam is `[hub] gateway_url` + `gateway_key`: an OpenAI- and Anthropic-
compatible endpoint that anyone can point at their own.
