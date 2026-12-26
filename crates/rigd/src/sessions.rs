//! Live connections that stand for a member or a machine, so that removing
//! one closes its sockets at once.
//!
//! Open the session first, then check that the member or machine is still
//! there: a removal in between then either finds the session or fails the
//! check.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::oneshot;

/// Whom a live connection is for.
#[derive(Debug, Clone, Default)]
pub struct Parties {
    pub members: Vec<String>,
    pub machines: Vec<String>,
    /// The chat turn whose agent this is.
    pub turn: Option<String>,
}

impl Parties {
    pub fn member(id: &str) -> Self {
        Self {
            members: vec![id.to_owned()],
            ..Self::default()
        }
    }

    pub fn machine(id: &str, owner: &str) -> Self {
        Self {
            members: vec![owner.to_owned()],
            machines: vec![id.to_owned()],
            turn: None,
        }
    }

    pub fn has_member(&self, id: &str) -> bool {
        self.members.iter().any(|m| m == id)
    }

    pub fn has_machine(&self, id: &str) -> bool {
        self.machines.iter().any(|m| m == id)
    }
}

type Live = Mutex<HashMap<u64, (Parties, oneshot::Sender<()>)>>;

#[derive(Default)]
pub struct Sessions {
    next: AtomicU64,
    live: Arc<Live>,
}

/// One live connection; dropping it takes it off the list.
pub struct Session {
    pub id: u64,
    live: Arc<Live>,
    ended: oneshot::Receiver<()>,
}

fn lock(live: &Live) -> std::sync::MutexGuard<'_, HashMap<u64, (Parties, oneshot::Sender<()>)>> {
    live.lock().unwrap_or_else(|p| p.into_inner())
}

impl Sessions {
    pub fn open(&self, parties: Parties) -> Session {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (end, ended) = oneshot::channel();
        lock(&self.live).insert(id, (parties, end));
        Session {
            id,
            live: Arc::clone(&self.live),
            ended,
        }
    }

    /// Whether session `id` has not been ended.
    pub fn is_open(&self, id: u64) -> bool {
        lock(&self.live).contains_key(&id)
    }

    /// Ends every session `which` picks, except the caller's own: that one
    /// still has to send its reply, and then ends itself.
    pub fn end(&self, except: Option<u64>, which: impl Fn(&Parties) -> bool) {
        let mut live = lock(&self.live);
        let ids: Vec<u64> = live
            .iter()
            .filter(|(id, (parties, _))| Some(**id) != except && which(parties))
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            if let Some((_, end)) = live.remove(&id) {
                let _ = end.send(());
            }
        }
    }
}

impl Session {
    /// Waits until someone ends this session.
    pub async fn ended(&mut self) {
        let _ = (&mut self.ended).await;
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        lock(&self.live).remove(&self.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn ending_picks_sessions_and_spares_the_callers_own() {
        let sessions = Sessions::default();
        let mut phone = sessions.open(Parties::member("u-1"));
        let mut mac = sessions.open(Parties::machine("m-1", "u-1"));
        let mut own = sessions.open(Parties::member("u-1"));
        let mut other = sessions.open(Parties::member("u-2"));
        sessions.end(Some(own.id), |p| p.has_member("u-1"));
        phone.ended().await;
        mac.ended().await;
        assert!(own.ended.try_recv().is_err() && other.ended.try_recv().is_err());
        drop(phone);
        drop(mac);
        drop(own);
        drop(other);
        assert!(lock(&sessions.live).is_empty());
    }
}
