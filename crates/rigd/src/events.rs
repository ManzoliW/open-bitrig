//! Workspace notifications (`agent.changed`, `agent.removed`,
//! `project.changed`, `node.changed`, `org.changed`): pushed to every
//! authenticated local client, unasked, the way `job.*` notifications are.
//! Clients fetch the lists once and apply these, instead of polling. A hub's
//! members get some of them, so each travels with its name.

use std::sync::Arc;

use rig_proto::methods::NotificationMethod;
use rig_proto::rpc::Notification;
use tokio::sync::broadcast;

/// Notifications a slow client may fall behind by before losing some.
const BACKLOG: usize = 1024;

/// A broadcast of notification texts. Cloning gives another sender.
#[derive(Clone)]
pub struct Events {
    tx: broadcast::Sender<Event>,
}

/// A notification's name and its JSON text.
pub type Event = (&'static str, Arc<str>);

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
        let _ = self.tx.send((N::NAME, text.into()));
    }

    /// Every notification from now on.
    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.tx.subscribe()
    }
}
