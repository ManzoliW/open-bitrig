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
stop. Subscriptions are sold for one person's use, and Anthropic's terms do
not let a product route other people's requests through one. The crate checks
this when a message is sent and again when its turn starts. A login of a kind
we do not recognise counts as a subscription.

A folder per member is not a wall between them: all agents run as the same
user. Separate OS users or containers are for a later decision.
