//! JSON-RPC 2.0 envelopes.
//!
//! A text message on the socket is exactly one [`Message`]: a request (has
//! `id` and `method`), a notification (has `method`, no `id`) or a response
//! (has `id` and either `result` or `error`). Batches are not used.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

/// The `jsonrpc` field, always `"2.0"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[ts(export, type = "\"2.0\"")]
pub enum Version {
    #[default]
    #[serde(rename = "2.0")]
    V2,
}

/// Request id: a number or a string, chosen by the caller.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(untagged)]
#[ts(export)]
pub enum Id {
    Number(#[ts(type = "number")] i64),
    String(String),
}

impl From<i64> for Id {
    fn from(n: i64) -> Self {
        Id::Number(n)
    }
}

/// A call that expects a [`Response`] with the same `id`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Request {
    pub jsonrpc: Version,
    pub id: Id,
    pub method: String,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    #[ts(optional, type = "unknown")]
    pub params: Value,
}

impl Request {
    /// Builds a request, serializing `params` (use `()` for none).
    pub fn new(id: impl Into<Id>, method: &str, params: impl Serialize) -> Self {
        Self {
            jsonrpc: Version::V2,
            id: id.into(),
            method: method.to_owned(),
            params: serde_json::to_value(params).unwrap_or(Value::Null),
        }
    }
}

/// A one-way message, pushed by `rigd` (logs, progress, frames' metadata).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Notification {
    pub jsonrpc: Version,
    pub method: String,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    #[ts(optional, type = "unknown")]
    pub params: Value,
}

impl Notification {
    pub fn new(method: &str, params: impl Serialize) -> Self {
        Self {
            jsonrpc: Version::V2,
            method: method.to_owned(),
            params: serde_json::to_value(params).unwrap_or(Value::Null),
        }
    }
}

/// The answer to a [`Request`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Response {
    pub jsonrpc: Version,
    /// `null` only when the request could not be parsed far enough to read its id.
    pub id: Option<Id>,
    #[serde(flatten)]
    pub outcome: Outcome,
}

/// Either `result` or `error`, never both.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub enum Outcome {
    #[serde(rename = "result")]
    Result(#[ts(type = "unknown")] Value),
    #[serde(rename = "error")]
    Error(RpcError),
}

impl Response {
    pub fn ok(id: Id, result: impl Serialize) -> Self {
        match serde_json::to_value(result) {
            Ok(value) => Self {
                jsonrpc: Version::V2,
                id: Some(id),
                outcome: Outcome::Result(value),
            },
            Err(err) => Self::err(Some(id), RpcError::internal(err.to_string())),
        }
    }

    pub fn err(id: Option<Id>, error: RpcError) -> Self {
        Self {
            jsonrpc: Version::V2,
            id,
            outcome: Outcome::Error(error),
        }
    }

    /// Turns the response into its result, deserialized as `T`.
    pub fn into_result<T: serde::de::DeserializeOwned>(self) -> Result<T, RpcError> {
        match self.outcome {
            Outcome::Result(value) => serde_json::from_value(value)
                .map_err(|err| RpcError::internal(format!("unexpected result: {err}"))),
            Outcome::Error(error) => Err(error),
        }
    }
}

/// Error object of a failed call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, thiserror::Error)]
#[error("{message} (code {code})")]
#[ts(export)]
pub struct RpcError {
    pub code: i32,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "unknown")]
    pub data: Option<Value>,
}

/// Error codes: the JSON-RPC standard ones, then rig's own (-32000 to -32099).
pub mod code {
    pub const PARSE_ERROR: i32 = -32700;
    pub const INVALID_REQUEST: i32 = -32600;
    pub const METHOD_NOT_FOUND: i32 = -32601;
    pub const INVALID_PARAMS: i32 = -32602;
    pub const INTERNAL_ERROR: i32 = -32603;
    /// The connection has not authenticated, or the token is wrong.
    pub const UNAUTHORIZED: i32 = -32001;
    /// The named thing (such as an agent session) does not exist.
    pub const NOT_FOUND: i32 = -32002;
    /// The request was valid but doing it failed; the message says why.
    pub const FAILED: i32 = -32003;
    /// The caller is known, and may not do this.
    pub const FORBIDDEN: i32 = -32004;
}

impl RpcError {
    pub fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }
    pub fn parse(message: impl Into<String>) -> Self {
        Self::new(code::PARSE_ERROR, message)
    }
    pub fn invalid_request(message: impl Into<String>) -> Self {
        Self::new(code::INVALID_REQUEST, message)
    }
    pub fn method_not_found(method: &str) -> Self {
        Self::new(code::METHOD_NOT_FOUND, format!("unknown method `{method}`"))
    }
    pub fn invalid_params(message: impl Into<String>) -> Self {
        Self::new(code::INVALID_PARAMS, message)
    }
    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(code::INTERNAL_ERROR, message)
    }
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(code::NOT_FOUND, message)
    }
    pub fn failed(message: impl Into<String>) -> Self {
        Self::new(code::FAILED, message)
    }
    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new(code::FORBIDDEN, message)
    }
    pub fn unauthorized() -> Self {
        Self::new(code::UNAUTHORIZED, "unauthorized")
    }
}

/// Any message that can arrive on the socket as text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Message {
    Request(Request),
    Response(Response),
    Notification(Notification),
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn request_round_trips_and_matches_spec_shape() {
        let req = Request::new(1, "node.info", ());
        let text = serde_json::to_value(&req).unwrap();
        assert_eq!(
            text,
            json!({"jsonrpc": "2.0", "id": 1, "method": "node.info"})
        );
        let back: Request = serde_json::from_value(text).unwrap();
        assert_eq!(back, req);
    }

    #[test]
    fn wrong_version_is_rejected() {
        let bad = json!({"jsonrpc": "1.0", "id": 1, "method": "x"});
        assert!(serde_json::from_value::<Request>(bad).is_err());
    }

    #[test]
    fn response_has_result_or_error() {
        let ok = Response::ok(Id::String("a".into()), json!({"x": 1}));
        assert_eq!(
            serde_json::to_value(&ok).unwrap(),
            json!({"jsonrpc": "2.0", "id": "a", "result": {"x": 1}})
        );
        let err = Response::err(None, RpcError::method_not_found("nope"));
        assert_eq!(
            serde_json::to_value(&err).unwrap(),
            json!({"jsonrpc": "2.0", "id": null,
                   "error": {"code": -32601, "message": "unknown method `nope`"}})
        );
    }

    #[test]
    fn message_tells_kinds_apart() {
        let parse = |v: Value| serde_json::from_value::<Message>(v).unwrap();
        assert!(matches!(
            parse(json!({"jsonrpc": "2.0", "id": 7, "method": "m"})),
            Message::Request(_)
        ));
        assert!(matches!(
            parse(json!({"jsonrpc": "2.0", "method": "m", "params": [1]})),
            Message::Notification(_)
        ));
        assert!(matches!(
            parse(json!({"jsonrpc": "2.0", "id": 7, "result": true})),
            Message::Response(_)
        ));
    }

    #[test]
    fn into_result_decodes_or_returns_error() {
        let ok = Response::ok(Id::Number(1), 42u32);
        assert_eq!(ok.into_result::<u32>().unwrap(), 42);
        let err = Response::err(Some(Id::Number(1)), RpcError::unauthorized());
        assert_eq!(
            err.into_result::<u32>().unwrap_err().code,
            code::UNAUTHORIZED
        );
    }
}
