# rig

Code on any OS, build Apple apps on a paired Mac.

rig lets you write code and run coding agents on a Windows, Linux or macOS
computer while a Mac on your network builds and runs the iOS or macOS app,
with the simulator streamed back. See [docs/PRD.md](docs/PRD.md) for the plan.

> **Status:** milestone M0 (skeleton). The `rig` commands exist but do not do
> anything yet; each one says which milestone will implement it.

## Build

You need Rust stable (install it with [rustup](https://rustup.rs)).

```sh
cargo build
cargo run -p rig-cli -- --help     # the `rig` CLI
cargo run -p rigd -- --version     # the daemon
```

Release binaries end up in `target/release/` after `cargo build --release`.

## Checks

The same checks run in CI on Windows, Linux and macOS:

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
| `crates/rig-core` | Config, logging; later projects, sync, jobs, worktrees |
| `crates/rig-apple` | `xcodebuild`, `simctl`, `xcresulttool` wrappers (macOS only) |
| `crates/rig-agent` | Agent sessions in pseudo-terminals |
| `crates/rig-mcp` | MCP stdio server for coding agents |
| `crates/rigd` | The daemon binary |
| `crates/rig-cli` | The `rig` binary |
