//! Protocol types shared by `rigd`, the `rig` CLI and the desktop app.
//!
//! M0 only holds the constants every client agrees on. JSON-RPC messages and
//! the binary frame format arrive in M1 (see docs/PRD.md » Protocol and API).

/// Default TCP port for the `rigd` WebSocket endpoint.
pub const DEFAULT_PORT: u16 = 7420;

/// Path of the JSON-RPC WebSocket endpoint.
pub const RPC_PATH: &str = "/rpc";

/// Protocol revision, bumped on incompatible changes.
pub const PROTOCOL_VERSION: u32 = 0;
