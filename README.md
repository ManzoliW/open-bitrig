# rig

Code on any OS, build Apple apps on a paired Mac.

rig lets you write code and run coding agents on a Windows, Linux or macOS
computer while a Mac on your network builds and runs the iOS or macOS app,
with the simulator streamed back. See [docs/PRD.md](docs/PRD.md) for the plan.

> **Status:** milestone M2. `rigd` runs coding agents in their own git
> worktrees, driven by `rig status` and `rig agent`; the other commands say
> which milestone will implement them.

## Build

You need Rust stable (install it with [rustup](https://rustup.rs)).

```sh
cargo build
cargo run -p rig-cli -- --help     # the `rig` CLI
cargo run -p rigd -- --version     # the daemon
```

Release binaries end up in `target/release/` after `cargo build --release`.

On Windows a running program's file is locked, so stop `rigd` before
rebuilding, or install a copy for daily use with
`cargo install --path crates/rigd` and `cargo install --path crates/rig-cli`
(they go to `~/.cargo/bin`).

## Run

```sh
cargo run -p rigd           # start the daemon (Ctrl-C stops it)
cargo run -p rig-cli -- status
```

## Agents

Each agent runs in a real terminal inside its own git worktree, so several
agents can work on one repository without touching each other's files.

```sh
cd path/to/your/repo
rig agent new --cmd claude                         # branch rig/claude-1
rig agent new --cmd codex --branch fix/login -a    # pick a branch, attach now
rig agent new --cmd claude -- --model opus         # arguments after --
rig agent list
rig agent attach 1                                 # Ctrl-] detaches
rig agent stop 1                                   # the worktree is kept
```

Worktrees go in `~/.rig/worktrees/<repo>-<hash>/<branch>`. A new branch starts
from `HEAD` (or `--base <commit>`); an existing branch is checked out. When an
agent's work is done, merge its branch as usual and remove the worktree with
`git worktree remove <path>`. Stopping `rigd` stops every agent.

Agents get `rigd`'s environment minus the markers of whatever tool `rigd` was
started in (Claude Code, Orca, VS Code, the terminal itself), so start `rigd`
wherever is convenient.

## Tokens

The first start of `rigd` creates `~/.rig/local-token`, the token local
clients use to log in, and `~/.rig/tokens.toml`, which holds only hashes of
accepted tokens. Both are readable only by you. Delete them to issue a new
token.

## Protocol

Clients talk to `rigd` over one WebSocket at `ws://127.0.0.1:7420/rpc` using
JSON-RPC 2.0. The first message must be
`{"jsonrpc":"2.0","id":1,"method":"auth","params":{"token":"…"}}`; anything
else closes the socket. Binary messages carry a 16-byte header (see
`crates/rig-proto/src/frame.rs`). The Rust types in `crates/rig-proto` are the
source of truth; `cargo test` writes their TypeScript copies to `app/src/proto/`.

## Checks

The same checks run in CI on Windows, Linux and macOS, which also fails if
`app/src/proto/` differs from what `cargo test` generates:

```sh
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Configuration

`rig` and `rigd` read `~/.rig/config.toml` (on Windows, `%USERPROFILE%\.rig\config.toml`).
Set `RIG_HOME` to use another folder, or pass `--config <path>`. Every key is
optional; these are the defaults:

```toml
[daemon]
bind = "127.0.0.1"   # stays on localhost until a node is paired
port = 7420

[log]
level = "info"       # RUST_LOG overrides this
```

## Layout

| Path | What it holds |
| --- | --- |
| `crates/rig-proto` | Protocol types and constants shared by every client |
| `crates/rig-core` | Config, logging, tokens, protocol client, git worktrees; later projects, sync, jobs |
| `crates/rig-apple` | `xcodebuild`, `simctl`, `xcresulttool` wrappers (macOS only) |
| `crates/rig-agent` | Agent sessions in pseudo-terminals (ConPTY on Windows) |
| `crates/rig-mcp` | MCP stdio server for coding agents |
| `crates/rigd` | The daemon binary |
| `crates/rig-cli` | The `rig` binary |
| `app/src/proto` | Generated TypeScript protocol types (do not edit) |
