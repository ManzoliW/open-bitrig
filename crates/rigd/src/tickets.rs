//! Relay tickets: how a machine's second connection to the hub finds the
//! caller waiting for it. A ticket works once, for [`TTL`], for the machine
//! it was made for.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rig_core::auth::generate_token;
use rig_core::wire::Duplex;
use rig_proto::rpc::RpcError;
use tokio::sync::oneshot;

pub const TTL: Duration = Duration::from_secs(15);
/// Tickets one machine may have waiting.
const PER_MACHINE: usize = 32;

struct Waiting {
    machine: String,
    until: Instant,
    to: oneshot::Sender<Duplex>,
}

/// By the ticket's hash, so that looking one up says nothing about a guess.
#[derive(Default)]
pub struct Tickets(Mutex<HashMap<blake3::Hash, Waiting>>);

impl Tickets {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<blake3::Hash, Waiting>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// A ticket for `machine`, and where its connection will arrive.
    pub fn issue(
        &self,
        machine: &str,
        now: Instant,
    ) -> Result<(String, oneshot::Receiver<Duplex>), RpcError> {
        let ticket = generate_token().map_err(|e| RpcError::internal(e.to_string()))?;
        let (to, arrives) = oneshot::channel();
        let mut waiting = self.lock();
        waiting.retain(|_, w| now < w.until && !w.to.is_closed());
        if waiting.values().filter(|w| w.machine == machine).count() >= PER_MACHINE {
            return Err(RpcError::failed("too many connections are being opened"));
        }
        waiting.insert(
            blake3::hash(ticket.as_bytes()),
            Waiting {
                machine: machine.to_owned(),
                until: now + TTL,
                to,
            },
        );
        Ok((ticket, arrives))
    }

    /// Spends `ticket`, whoever presents it; only `machine`'s own gives the
    /// place where its connection goes.
    pub fn redeem(
        &self,
        ticket: &str,
        machine: &str,
        now: Instant,
    ) -> Option<oneshot::Sender<Duplex>> {
        let waiting = self.lock().remove(&blake3::hash(ticket.as_bytes()))?;
        (waiting.machine == machine && now < waiting.until && !waiting.to.is_closed())
            .then_some(waiting.to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ticket_works_once_in_time_and_for_its_machine() {
        let tickets = Tickets::default();
        let now = Instant::now();
        let (good, _a) = tickets.issue("m-1", now).unwrap();
        assert!(tickets.redeem("guess", "m-1", now).is_none());
        assert!(tickets.redeem(&good, "m-1", now).is_some());
        assert!(tickets.redeem(&good, "m-1", now).is_none(), "replayed");

        let (late, _b) = tickets.issue("m-1", now).unwrap();
        assert!(tickets.redeem(&late, "m-1", now + TTL).is_none());

        let (stolen, _c) = tickets.issue("m-1", now).unwrap();
        assert!(tickets.redeem(&stolen, "m-2", now).is_none());
        assert!(tickets.redeem(&stolen, "m-1", now).is_none(), "spent");

        let (left, waiting) = tickets.issue("m-1", now).unwrap();
        drop(waiting);
        assert!(tickets.redeem(&left, "m-1", now).is_none());
    }

    #[test]
    fn a_machine_cannot_be_flooded() {
        let tickets = Tickets::default();
        let now = Instant::now();
        let held: Vec<_> = (0..PER_MACHINE)
            .map(|_| tickets.issue("m-1", now).unwrap())
            .collect();
        assert!(tickets.issue("m-1", now).is_err());
        assert!(tickets.issue("m-2", now).is_ok());
        drop(held);
        assert!(tickets.issue("m-1", now).is_ok());
    }
}
