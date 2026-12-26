//! The builds a machine has in line: one Apple and one Android build at a
//! time unless its config says more, whoever asked for them; the others
//! wait in the order they came. See docs/decisions/026-android-on-other-machines.md.
//!
//! A place in line is a [`Ticket`]; dropping it leaves. The machine's own
//! jobs hold theirs directly. A paired machine takes one with `queue.enter`
//! before it syncs, and it is kept here until the job's build picks it up,
//! the job is cancelled, or the link drops.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use rig_proto::methods::{
    JobQueued, JobQueuedParams, PLATFORM_ANDROID, PLATFORM_IOS, QueueEnterParams,
};
use rig_proto::rpc::RpcError;
use tokio::sync::{mpsc, oneshot, watch};

use crate::{ServerState, notification};

/// Apple and Android builds do not wait for each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Lane {
    Apple,
    Android,
}

struct Waiting {
    id: u64,
    ahead: watch::Sender<u32>,
}

#[derive(Default)]
struct Lines {
    next: u64,
    lanes: HashMap<Lane, Vec<Waiting>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

/// Tells everyone in a lane where they stand; the first `slots` build.
fn count(lane: &[Waiting], slots: usize) {
    for (position, waiting) in lane.iter().enumerate() {
        let ahead = u32::try_from((position + 1).saturating_sub(slots)).unwrap_or(u32::MAX);
        waiting.ahead.send_if_modified(|now| {
            let moved = *now != ahead;
            *now = ahead;
            moved
        });
    }
}

/// A place in line, given up when dropped.
pub(crate) struct Ticket {
    lines: Arc<Mutex<Lines>>,
    lane: Lane,
    slots: usize,
    id: u64,
    ahead: watch::Receiver<u32>,
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let mut lines = lock(&self.lines);
        if let Some(lane) = lines.lanes.get_mut(&self.lane) {
            lane.retain(|w| w.id != self.id);
            count(lane, self.slots);
        }
    }
}

impl Ticket {
    /// Waits for the turn, telling `tell` how many are ahead now and
    /// whenever that changes; the last it hears is 0.
    pub(crate) async fn turn(&mut self, tell: impl FnMut(u32)) {
        turn(&mut self.ahead, tell).await;
    }
}

async fn turn(ahead: &mut watch::Receiver<u32>, mut tell: impl FnMut(u32)) {
    loop {
        let now = *ahead.borrow_and_update();
        tell(now);
        // The ticket is gone when `changed` fails, and so is the need.
        if now == 0 || ahead.changed().await.is_err() {
            return;
        }
    }
}

/// Both lanes, and the places paired machines hold, by machine and job.
#[derive(Default)]
pub(crate) struct Queue {
    lines: Arc<Mutex<Lines>>,
    held: Mutex<HashMap<(String, String), Ticket>>,
}

impl Queue {
    pub(crate) fn enter(&self, lane: Lane, slots: usize) -> Ticket {
        let slots = slots.max(1);
        let (tx, ahead) = watch::channel(0);
        let mut lines = lock(&self.lines);
        let id = lines.next;
        lines.next += 1;
        let line = lines.lanes.entry(lane).or_default();
        line.push(Waiting { id, ahead: tx });
        count(line, slots);
        drop(lines);
        Ticket {
            lines: Arc::clone(&self.lines),
            lane,
            slots,
            id,
            ahead,
        }
    }

    /// The place `peer` holds for `job`, or a new one at the end.
    pub(crate) fn take(&self, peer: &str, job: &str, lane: Lane, slots: usize) -> Ticket {
        let held = lock(&self.held).remove(&(peer.to_owned(), job.to_owned()));
        held.filter(|ticket| ticket.lane == lane)
            .unwrap_or_else(|| self.enter(lane, slots))
    }

    /// Gives up the place `peer` holds for `job`, unless it is not `id`
    /// any more: a reconnected machine may have taken a new one.
    fn leave(&self, key: &(String, String), id: u64) {
        let mut held = lock(&self.held);
        let ticket = held
            .get(key)
            .is_some_and(|t| t.id == id)
            .then(|| held.remove(key));
        drop(held);
        drop(ticket);
    }
}

pub(crate) fn slots(state: &ServerState, lane: Lane) -> usize {
    match lane {
        Lane::Apple => state.node_config.apple_builds,
        Lane::Android => state.node_config.android_builds,
    }
}

/// Where a connection keeps the handle [`node_enter`] returns, next to the
/// handles of its builds.
pub(crate) fn place_key(job: &str) -> String {
    format!("queue:{job}")
}

/// `queue.enter` on the node. Firing the returned handle, or dropping it
/// (the link did), gives the place up while no build has picked it up.
pub(crate) fn node_enter(
    state: &Arc<ServerState>,
    out: mpsc::UnboundedSender<String>,
    peer: &str,
    params: QueueEnterParams,
) -> Result<oneshot::Sender<()>, RpcError> {
    let lane = match params.platform.as_str() {
        PLATFORM_IOS => Lane::Apple,
        PLATFORM_ANDROID => Lane::Android,
        other => {
            return Err(RpcError::invalid_params(format!(
                "unknown platform {other}; use {PLATFORM_IOS} or {PLATFORM_ANDROID}"
            )));
        }
    };
    let ticket = state.node_builds.queue.enter(lane, slots(state, lane));
    let (id, mut ahead) = (ticket.id, ticket.ahead.clone());
    let key = (peer.to_owned(), params.job_id.clone());
    // One it held under that name, from a link that dropped, goes.
    let old = lock(&state.node_builds.queue.held).insert(key.clone(), ticket);
    drop(old);
    let state = Arc::clone(state);
    let (leave, mut left) = oneshot::channel();
    tokio::spawn(async move {
        let wait = async {
            turn(&mut ahead, |ahead| {
                let _ = out.send(notification::<JobQueued>(JobQueuedParams {
                    job_id: params.job_id.clone(),
                    ahead,
                }));
            })
            .await;
            // Until the build is over and its ticket gone.
            while ahead.changed().await.is_ok() {}
        };
        tokio::select! {
            () = wait => {}
            _ = &mut left => {}
        }
        state.node_builds.queue.leave(&key, id);
    });
    Ok(leave)
}

/// What a waiting job's log says.
pub(crate) fn waiting_line(ahead: u32, machine: &str) -> String {
    let builds = if ahead == 1 { "build" } else { "builds" };
    format!("rig: waiting for {ahead} {builds} ahead on {machine}\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ahead(ticket: &Ticket) -> u32 {
        *ticket.ahead.borrow()
    }

    #[test]
    fn builds_take_turns_in_order_and_lanes_do_not_mix() {
        let queue = Queue::default();
        let first = queue.enter(Lane::Android, 1);
        let second = queue.enter(Lane::Android, 1);
        let third = queue.enter(Lane::Android, 1);
        let apple = queue.enter(Lane::Apple, 1);
        assert_eq!([ahead(&first), ahead(&second), ahead(&third)], [0, 1, 2]);
        assert_eq!(ahead(&apple), 0);
        // One that gives up lets those behind it move.
        drop(second);
        assert_eq!([ahead(&first), ahead(&third)], [0, 1]);
        drop(first);
        assert_eq!(ahead(&third), 0);
        assert_eq!(ahead(&queue.enter(Lane::Android, 1)), 1);
    }

    #[test]
    fn a_bigger_machine_builds_several_and_none_means_one() {
        let queue = Queue::default();
        let tickets: Vec<Ticket> = (0..4).map(|_| queue.enter(Lane::Apple, 2)).collect();
        let ahead: Vec<u32> = tickets.iter().map(ahead).collect();
        assert_eq!(ahead, [0, 0, 1, 2]);
        let queue = Queue::default();
        let _first = queue.enter(Lane::Apple, 0);
        assert_eq!(super::tests::ahead(&queue.enter(Lane::Apple, 0)), 1);
    }

    #[test]
    fn a_held_place_is_kept_for_its_job_only() {
        let queue = Queue::default();
        let key = ("pc".to_owned(), "7".to_owned());
        let mine = queue.enter(Lane::Android, 1);
        let id = mine.id;
        lock(&queue.held).insert(key.clone(), mine);
        let other = queue.take("laptop", "7", Lane::Android, 1);
        assert_eq!(ahead(&other), 1, "another machine's job 7 waits");
        // An old connection's clean-up leaves a newer place alone.
        queue.leave(&key, id + 100);
        let taken = queue.take("pc", "7", Lane::Android, 1);
        assert_eq!((taken.id, ahead(&taken)), (id, 0));
    }

    #[tokio::test]
    async fn waiting_hears_each_move() {
        let queue = Queue::default();
        let first = queue.enter(Lane::Apple, 1);
        let mut second = queue.enter(Lane::Apple, 1);
        let mut heard = Vec::new();
        let mut first = Some(first);
        second
            .turn(|ahead| {
                heard.push(ahead);
                first.take();
            })
            .await;
        assert_eq!(heard, [1, 0]);
    }
}
