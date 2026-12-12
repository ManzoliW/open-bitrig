//! Method names with their parameter and result types.
//!
//! Each method is a unit struct implementing [`Method`], so callers and the
//! server agree on the name and the types in one place.

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use ts_rs::TS;

/// A JSON-RPC method: its wire name and the shapes of its params and result.
pub trait Method {
    const NAME: &'static str;
    type Params: Serialize + DeserializeOwned;
    type Result: Serialize + DeserializeOwned;
}

/// `auth`: must be the first message on every connection. Anything else, or a
/// wrong token, closes the socket.
pub struct Auth;

impl Method for Auth {
    const NAME: &'static str = "auth";
    type Params = AuthParams;
    type Result = AuthResult;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AuthParams {
    /// The client's token: 64 hex characters (256 bits).
    pub token: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AuthResult {
    /// The server's [`crate::PROTOCOL_VERSION`].
    pub protocol_version: u32,
}

/// `node.info`: who this `rigd` is and what it runs on.
pub struct NodeInfoMethod;

impl Method for NodeInfoMethod {
    const NAME: &'static str = "node.info";
    type Params = ();
    type Result = NodeInfo;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NodeInfo {
    /// Host name of the machine.
    pub name: String,
    /// `rigd` version, such as `0.1.0`.
    pub version: String,
    pub protocol_version: u32,
    /// Operating system: `windows`, `linux` or `macos`.
    pub os: String,
    /// CPU architecture, such as `x86_64` or `aarch64`.
    pub arch: String,
    /// Milliseconds since this `rigd` started.
    #[ts(type = "number")]
    pub uptime_ms: u64,
}
