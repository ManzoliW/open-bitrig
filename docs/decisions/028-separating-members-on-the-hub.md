# 028: Keeping what members run away from the hub's own files

**Status: proposed, not built.** Until it is, a member is someone with a shell
as the hub's user, as docs/SELF-HOSTING.md says.

## The problem

Everything a member makes the hub run is a child of `rigd` with `rigd`'s user:
chat agents, the CLIs' sign-ins, Gradle, and git, which runs a repository's
hooks, filters and `core.sshCommand`. So it can read:

- `hub.db` (members, chats), `local-token` (the owner's rights on the hub);
- the TLS key and `config.toml`: with them it can pose as the hub, and tell a
  joined machine that its own owner is calling. That defeats `private`;
- `chat-logins/`: the other members' API keys and subscriptions;
- `rigd`'s memory and environment, through `/proc` and `ptrace`.

## The rule

1. **A program works for one folder**: a thread's or a project's. It may write
   there, in a private home and a private temp folder, and nowhere else.
2. **It reads no other part of the rig home.** An agent's turn also gets the
   credential home of the thread's owner; a build or git never does.
3. **`rigd` runs nothing unconfined in a folder a member can write to**, not
   even `git status`. When it reads a file there itself (sync, file view,
   artifacts) it does not follow a link out of the folder: `openat2` with
   `RESOLVE_BENEATH`, not a check of the path before opening it.
4. **A thread gets a clone, not a linked worktree.** Linked worktrees share
   `.git`, and whoever can write its `config` or `hooks` runs code in the turns
   of everyone else on that project. Work goes back to the project with a
   `git fetch` run under the project's confinement.
5. **What runs for several members is not writable by any**: the agents' CLIs,
   SDKs and the global git config are read-only to all of it. Gradle gets a
   home per folder, as its init scripts are code.

## Two ways to enforce it

**A. Landlock (recommended first).** A Linux process can give up access to
files for itself and its children, without root. `rigd` starts each program
through itself: `rigd confined --write <folder> --read <…> -- <program>` sets
`no_new_privs`, applies the rules and then becomes the program. No root, no
second user, no change to the unit, the container's capabilities or the
owners of files.

Tried on 2026-12-26 in a container with Docker's default seccomp profile and
no root (kernel 7.0, Landlock ABI 8). A confined process with the same user:

| Tried | Result |
| --- | --- |
| read the secret, also through a link in its own folder | refused |
| hard-link it, move its folder, truncate it | refused |
| read `/proc/<pid>/environ` of an unconfined process | refused |
| write and commit with git in its own folder | works |
| `chmod` the secret; `kill` the unconfined process | **works** |

So secrets are safe and availability is not: it can stop `rigd` (systemd or
Docker starts it again) and make files unreadable. ABI 6 (Linux 6.12) can also
refuse signals out of the confinement, and should be used where it exists.
ABI 3 (Linux 6.2) is the least to accept: before it, `truncate` is not covered
and a confined program could empty `hub.db`. That leaves out Debian 12 and the
first kernel of Ubuntu 22.04.

**B. A user per folder.** A small worker, started as root with only `SETUID`,
`SETGID`, `CHOWN` and `KILL`, listens on a Unix socket, answers only `rigd`'s
uid (`SO_PEERCRED`), and starts programs as one user of a range set aside at
installation, passing on their terminal or pipes. On a server it is a second
unit; in the container the entrypoint starts it as root and it starts `rigd`
as `rig`, so compose has to add back those four capabilities. A folder belongs
to its user, with `rigd`'s group allowed to read.

This also protects availability, works on old kernels, and allows limits per
member. It costs a program running as root, users to reserve and clean up, a
migration of every existing file, and backups that can read them all.

Both need the rule above and the same places changed, so A is not wasted if B
follows: `confined` becomes the request to the worker.

**Not chosen.** User namespaces (`bwrap`): Ubuntu 24.04 and Docker's default
profile refuse them to ordinary users. One container per member: needs
Docker's socket, which is root. One second user for all members: protects the
hub and `private`, but not members from each other, at nearly the cost of B.

## What it protects

- The hub's database, tokens and TLS key, so nobody can pose as the hub, as
  another member or as a machine's owner. `private` and `ask` hold again
  against members.
- A member's credentials, from the builds and threads of others.
- Projects a member has no access to.

## What it does not

- **A thread on an API key:** everyone who can write there can make the agent
  show that key. The agent has to have it.
- A project's members from each other inside that project: they share its code,
  and run it.
- The network: programs still reach the internet, other services on the
  server and its private network.
- The processor, memory and disk; with A also `rigd` being stopped, and file
  permissions.
- Bugs in the kernel or in `rigd`, and whoever administers the server: the hub
  can still name any caller to a joined machine. Fixing that takes requests
  signed by the member's own device, which is another decision.

## Why it is not built with the shared chat

The confinement itself is small. The rule is not: all git calls of
`rig_core::worktree` and of sync, the Gradle builds, the agents, the sign-ins
and the owner's own `agent.*` have to go through it, threads have to move to
clones, and every read of a member's folder has to be safe against links. Done
halfway it protects nothing, since one unconfined `git status` in a prepared
repository is enough, and it would say otherwise.

In this order, each tested by an agent that tries to read `hub.db`:

1. `rigd confined`, and rule 3 for git and for reading files.
2. Clones for threads; agents, sign-ins and builds confined.
3. If the kernel cannot do it, the hub says so in `rig hub status`, in the
   invite and at start. A setting makes it refuse to run members' programs.
4. Change docs/SELF-HOSTING.md only when all of it is in.
