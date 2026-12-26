# 027: How the shared chat works

Decision 025 says what a shared thread is. This is how `crates/rig-chat` does
it. How `rigd` uses it is in the crate's README.

## One log per thread

Everything a client shows is an event in SQLite with a `seq` that has no
holes. A client's stream is one loop: read the events after the last one
sent, send them, wait for news. Replay and live are the same loop, so no
event can fall between them or come twice, and a slow client only delays
itself. Presence is the one thing outside the log.

Text is stored in pieces of about 120 ms rather than word by word. A finished
message replaces its pieces. Waiting messages stay out of the conversation
until their turn starts; queue events carry the whole queue, and older ones
are emptied, so that a message taken back is really gone.

## The queue waits when something went wrong

After a turn that completed, the next message starts. After a stop, a failure
or a restart the queue pauses until a member resumes it: what comes next was
written for a situation that no longer holds. Nothing runs by itself after a
restart.

`chat.send` has a key chosen by the client, so sending again after a lost
connection does not run the message twice.

## Approvals

The first answer is written to the log before the agent hears it: nothing
runs without a record of who allowed it. Only "once" is offered, no "always".
The UI spells out invisible and direction-changing characters, which could
make a command look like another one.

## One process per turn

Codex runs as `codex app-server`, Claude Code as `claude -p` with stream-json
both ways and `--permission-prompt-tool stdio`, which puts permission prompts
on its output and waits for the answer. Both continue the conversation by its
session id. An idle thread costs nothing, and a new sign-in counts from the
next turn. Tested with Codex 0.157.1 and Claude Code 2.1.358; both control
protocols are only partly documented, so an update can break them.

## Whose login

A thread runs with its owner's login, kept in a folder per member and
provider (`CODEX_HOME`, `CLAUDE_CONFIG_DIR`). Members sign in through the
CLI's own flow or give an API key; `rigd`'s own credentials are taken out of
the environment.

**With an API key all members with write access can send. With a personal
subscription only the owner can**; the others read, answer approvals and
stop. The project's owner confirmed this rule on 2026-12-26.
Subscriptions are sold for one person's use, and Anthropic's terms do
not let a product route other people's requests through one. The crate checks
this when a message is sent and again when its turn starts. A login of a kind
we do not recognise counts as a subscription.

A folder per member is not a wall between them: all agents run as the same
user. Decision 028 proposes one.

## Signing in

A member does it for themselves, from any page that shows the hub's chats:

- `chat.login.key` takes an API key. It goes one way: no method returns it,
  and neither the log nor the audit log has more than who set one.
- `chat.login.start` runs the provider's unmodified CLI with its own sign-in
  (`codex login --device-auth`, `claude auth login`) in a terminal that only
  this connection sees. rig passes on the bytes and keeps nothing: the CLI
  writes its login to the member's folder itself. It ends after ten minutes,
  and when the connection closes.
- `chat.login.list` says which of the two it is, and `chat.login.clear` signs
  out. Logins are in `<rig home>/chat-logins` and not in backups. Removing a
  member deletes theirs and stops their turns.

## What the agent may use

The agent gets the `rig mcp` tools, so "build and run this" works in a chat.
Each turn has a token of its own, kept in memory and dead when the turn ends.
It stands for the member who wrote the message, not the thread's owner, and it
opens only a short list of methods (`principal::FOR_AGENTS`) for the thread's
own worktree. It is accepted only on the loopback listener, and it is given in
the environment: arguments can be read by every user of the machine.

**The first use of another machine in a turn asks**, once per machine, and
only the member whose turn it is may allow it; anyone may deny it. A message
in the queue was written by one member, but others can write into the thread
the agent reads. Without the question they could use that member's own Mac
through it. The machine then checks the member's access as always. The hub's
own machine is not asked about, since members run programs there anyway. What
the agent started goes on after the turn. The project's owner confirmed this
rule on 2026-12-26.

## On a joined machine

A machine that joined shows the hub's chats in its own UI. Its `rigd` passes
`chat.*` on over a member connection to the hub, one for each page, for as
long as that page is open. If it drops, `rigd` closes the page's connection
too when a thread or a sign-in is open on it. The page then does what it does
for any lost connection: it connects again and asks for the events after the
last one it has. So there is one way to catch up, not two.

An open thread has a connection of its own. When only the main one drops, the
page stays, says so, and connects again by itself.
