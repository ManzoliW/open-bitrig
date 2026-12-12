# rig

Open-source tool to code on any OS and build Apple apps on a paired Mac.
The full spec is docs/PRD.md. Read it before starting a milestone.

## Architecture
- One Rust daemon (rigd) on every machine; roles: workstation and Mac build node.
- Clients (Tauri app, browser, rig CLI, rig mcp) talk JSON-RPC 2.0 over WebSocket to the local rigd.
- Protocol types live only in crates/rig-proto; export TS types with ts-rs.
- Apple tools (xcodebuild, simctl, xcresulttool) are only called from crates/rig-apple, behind cfg(target_os = "macos").

## Rules
- Work one milestone at a time (PRD » Build plan). Finish with tests green and a commit.
- Before each commit: cargo fmt, cargo clippy --all-targets -- -D warnings, cargo test.
- Windows is a first-class target: use std::path / camino, never hard-code '/' paths or bash-only commands.
- No Electron, no OpenSSL; prefer small, well-maintained crates.
- rig calls the user's own Xcode; it never ships Xcode, SDKs or simulator runtimes.
- Security: token auth on every socket; rigd binds to 127.0.0.1 until a node is paired.
- Reference repos are listed in docs/PRD.md » Reference repositories; record what we take from each in docs/decisions/.
- Keep this file short; put decisions in docs/decisions/NNN-title.md.
