//! Protocol shared by `rigd`, the `rig` CLI, `rig mcp` and the desktop app.
//!
//! Every connection is one WebSocket carrying JSON-RPC 2.0 in text messages
//! ([`rpc`]) and binary frames for file chunks and simulator images
//! ([`frame`]). The method names and their parameter and result types are in
//! [`methods`]. See docs/PRD.md » Protocol and API.
//!
//! The TypeScript copies of these types are written to `app/src/proto/` by
//! `cargo test`; CI fails if they are out of date.

pub mod audit;
pub mod chat;
pub mod frame;
pub mod hub;
pub mod methods;
pub mod presets;
pub mod rpc;
#[cfg(test)]
mod ts_methods;

/// Default TCP port for the `rigd` WebSocket endpoint.
pub const DEFAULT_PORT: u16 = 7420;

/// Path of the JSON-RPC WebSocket endpoint.
pub const RPC_PATH: &str = "/rpc";

/// Protocol revision, bumped on incompatible changes.
pub const PROTOCOL_VERSION: u32 = 1;

/// Default TCP port of a node's TLS listener (node-to-node links).
pub const DEFAULT_NODE_PORT: u16 = 7421;

/// Default TCP port of a hub's listener for people, behind a reverse proxy.
pub const DEFAULT_HUB_PORT: u16 = 7422;
