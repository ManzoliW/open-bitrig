//! Workspace notifications (`agent.changed`, `agent.removed`,
//! `project.changed`, `node.changed`): pushed to every authenticated local
//! client, unasked, the way `job.*` notifications are. Clients fetch the
//! lists once and apply these, instead of polling.

use std::sync::Arc;

use rig_proto::methods::NotificationMethod;
use rig_proto::rpc::Notification;
use tokio::sync::broadcast;

/// Notifications a slow client may fall behind by before losing some.
const BACKLOG: usize = 1024;

/// A broadcast of notification texts. Cloning gives another sender.
#[derive(Clone)]
pub struct Events {
    tx: broadcast::Sender<Arc<str>>,
}

impl Default for Events {
    fn default() -> Self {
        Self {
            tx: broadcast::channel(BACKLOG).0,
        }
    }
}

impl Events {
    pub fn push<N: NotificationMethod>(&self, params: N::Params) {
        let text = serde_json::to_string(&Notification::new(N::NAME, params))
            .expect("protocol types always serialize");
        // No receivers just means no client is connected.
        let _ = self.tx.send(text.into());
    }

    /// Every notification from now on, as JSON text.
    pub fn subscribe(&self) -> broadcast::Receiver<Arc<str>> {
        self.tx.subscribe()
    }
}
