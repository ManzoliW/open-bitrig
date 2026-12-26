# rig-chat

Threads that several members share with one coding agent
([decision 025](../../docs/decisions/025-hub-and-organizations.md), choices in
[027](../../docs/decisions/027-shared-chat.md)). No sockets, no accounts: the
host brings those. Protocol types are in `crates/rig-proto/src/chat.rs`.

## Plugging it into rigd

`crates/rigd/src/chat.rs` does all of this; here is why.

Once, at start, inside the Tokio runtime and only on a hub:

```rust,ignore
let homes = Arc::new(
    CredentialHomes::new(rig_dir.join("chat-logins"), Programs { codex, claude })
        .remove_env(agent_env_denylist),
);
let chat = Chat::new(
    Store::open(&hub_db)?,          // or Store::from_connection(connection)
    Arc::new(HubHost { .. }),       // your `impl Host`
    homes.clone(),
    [
        (ChatProvider::Codex, Arc::new(Codex::new(codex)) as Arc<dyn Provider>),
        (ChatProvider::Claude, Arc::new(ClaudeCode::new(claude)) as _),
    ],
)?;
```

- **Database.** The store has its own tables (`chat_*`) and its own migration
  list, so it can share `hub.db` with the hub's. `Chat::new` marks turns that
  were running as interrupted: make exactly one `Chat` per database.
- **`Host::allows`** maps a member's role and grants to `Access::Read` or
  `Access::Write`. It is asked on every call and before every batch of
  events, so it must be quick; read a cache or an indexed table. `Write`
  means running code as `rigd`'s user.
- **`Host::create_worktree`** should use `rig_core::worktree` as
  `agents.rs` does, with a free branch such as `rig/chat-…`, off the async
  threads (`spawn_blocking`). `chat.create` passes the project path as the
  client sent it: only accept a project from `rigd`'s own list.
- **Programs.** Use the paths `providers.rs` finds. On Windows a `.cmd` shim
  has to be resolved the way `rigd` already does for agents.

For each authenticated socket, after `auth`:

```rust,ignore
let line = Arc::new(chat.connect(ChatMember { id, name }, out.clone()));
// for each request:
if Connection::handles(&request.method) {
    let line = line.clone();
    tokio::spawn(async move {
        let result = line.call(&request.method, request.params).await;
        // send the reply on `out`
    });
}
```

- `out` takes JSON text: whole `chat.event` notifications. Use the socket's
  own writer queue.
- The member comes from the token, never from the client. A legacy local
  token is the owner.
- Requests may be answered out of order, as with the other slow methods. The
  UI sends one message at a time and waits for the reply.
- Drop the `Connection` when the socket closes **or its token is revoked**.
  Until then a revoked token still counts for that socket, though not for
  projects `allows` refuses.
- On shutdown, `chat.shut_down().await` stops running agents.

### Signing in

The host offers these as `chat.login.*`, for the calling member only:

- `homes.login_command(member, provider)`: the CLI's own sign-in, to be run
  in a terminal only that member sees, then `homes.refresh(..)`.
- `homes.set_api_key(member, provider, key)`: takes the key and gives it to
  no one but that member's agents. Do not log the request.
- `homes.sign_out(member, provider)`.

When a member is removed: `chat.stop_turns(..)` for their turns and threads, then
`homes.forget(member)`.

### Tools

`Host::tools` may give a turn an MCP server: a program, and environment
variables for it. The providers name the variables in the CLI's settings and
never put their values in arguments. `Host::turn_ended` says when to take the
access back. `Chat::ask` puts a question of the host's into the thread, which
one named member alone may allow.

## What it does not protect against

Agents run as `rigd`'s user. A credential home keeps one member's login out
of another's thread, but whoever may write to a thread can have its agent run
commands, and those can read files of that user, other homes included. Give
`Write` only to people you would give a shell on the hub. Redaction catches
known keys that end up in output by mistake; it does not stop someone who tries.

## Tests

`cargo test -p rig-chat` uses a scripted agent, and stand-ins for the CLIs.
`tests/real_cli.rs` runs the real CLIs against a fake model on this machine;
it needs no account and is ignored by default. The file says how to run it.
