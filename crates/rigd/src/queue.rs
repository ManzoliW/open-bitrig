//! The builds a machine has in line: one Apple and one Android build at a
//! time unless its config says more, whoever asked for them; the others
//! wait in the order they came. See docs/decisions/026-android-on-other-machines.md.
//!
//! A place in line is a [`Ticket`]; dropping it leaves. The machine's own
//! jobs hold theirs directly. A paired machine takes one with `queue.enter`
//! before it syncs, and it is kept here until the job's build picks it up,
//! the job is cancelled, the link drops, or it is first in line for too
//! long with nothing going on ([`Progress`]). How many builds one machine
//! may have waiting is limited too.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use rig_proto::methods::{
    JobQueued, JobQueuedParams, PLATFORM_ANDROID, PLATFORM_IOS, QueueEnterParams,
};
use rig_proto::rpc::RpcError;
use tokio::sync::{mpsc, oneshot, watch};

use crate::principal::Guest;
use crate::{ServerState, notification};

/// Apple and Android builds do not wait for each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Lane {
    Apple,
    Android,
}

/// What an upload has to bring to count as going on: enough that a
/// trickle does not keep a place, little enough for a slow line.
const PROGRESS_BYTES: usize = 64 * 1024;

/// A lane's rules, from the machine's config.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    /// Builds at a time.
    slots: usize,
    /// Builds one other machine or member may have waiting, in both lanes.
    places: usize,
}

struct Waiting {
    id: u64,
    /// Whom it counts for ([`Guest::counted`]).
    counted: String,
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
    /// A place at the end, unless `counted` has too many waiting. This
    /// machine's own jobs (empty) always get one.
    pub(crate) fn enter(
        &self,
        counted: &str,
        lane: Lane,
        limits: Limits,
    ) -> Result<Ticket, RpcError> {
        let slots = limits.slots.max(1);
        let (tx, ahead) = watch::channel(0);
        let mut lines = lock(&self.lines);
        let would_wait = lines.lanes.get(&lane).is_some_and(|l| l.len() >= slots);
        if would_wait && !counted.is_empty() {
            let waiting = lines
                .lanes
                .values()
                .flatten()
                .filter(|w| w.counted == counted && *w.ahead.borrow() > 0)
                .count();
            if waiting >= limits.places {
                return Err(RpcError::failed(format!(
                    "too many builds waiting: this machine lets others have {} each in line \
                     (`queue_places` under [node] in its rig config); wait for one to start, or \
                     cancel one",
                    limits.places
                )));
            }
        }
        let id = lines.next;
        lines.next += 1;
        let line = lines.lanes.entry(lane).or_default();
        line.push(Waiting {
            id,
            counted: counted.to_owned(),
            ahead: tx,
        });
        count(line, slots);
        drop(lines);
        Ok(Ticket {
            lines: Arc::clone(&self.lines),
            lane,
            slots,
            id,
            ahead,
        })
    }

    /// The place `guest` holds for `job`, or a new one at the end.
    pub(crate) fn take(
        &self,
        guest: &Guest,
        job: &str,
        lane: Lane,
        limits: Limits,
    ) -> Result<Ticket, RpcError> {
        let held = lock(&self.held).remove(&(guest.name.clone(), job.to_owned()));
        match held.filter(|ticket| ticket.lane == lane) {
            Some(ticket) => Ok(ticket),
            None => self.enter(&guest.counted, lane, limits),
        }
    }

    /// Gives up the place held under `key`, unless it is not `id`
    /// any more: a reconnected machine may have taken a new one. Whether
    /// there was one to give up.
    fn leave(&self, key: &(String, String), id: u64) -> bool {
        let mut held = lock(&self.held);
        let ticket = held
            .get(key)
            .is_some_and(|t| t.id == id)
            .then(|| held.remove(key));
        drop(held);
        ticket.is_some()
    }
}

pub(crate) fn limits(state: &ServerState, lane: Lane) -> Limits {
    let config = &state.node_config;
    Limits {
        slots: match lane {
            Lane::Apple => config.apple_builds,
            Lane::Android => config.android_builds,
        },
        places: config.queue_places,
    }
}

/// How a connection's uploads are getting on, for the places it holds: a
/// clock that stands still while this machine works on its sync, and what
/// it showed when the last [`PROGRESS_BYTES`] came in.
pub(crate) struct Progress {
    started: Instant,
    seen: Mutex<Seen>,
}

#[derive(Default)]
struct Seen {
    worked: Duration,
    working_since: Option<Instant>,
    bytes: usize,
    last: Duration,
}

impl Default for Progress {
    fn default() -> Self {
        Self {
            started: Instant::now(),
            seen: Mutex::default(),
        }
    }
}

impl Progress {
    fn clock(&self, seen: &Seen) -> Duration {
        let now = seen.working_since.unwrap_or_else(Instant::now);
        now.saturating_duration_since(self.started)
            .saturating_sub(seen.worked)
    }

    pub(crate) fn received(&self, bytes: usize) {
        let mut seen = lock(&self.seen);
        seen.bytes += bytes;
        if seen.bytes >= PROGRESS_BYTES {
            seen.bytes = 0;
            seen.last = self.clock(&seen);
        }
    }

    /// This machine is busy with the sync until the guard is dropped.
    pub(crate) fn working(self: &Arc<Self>) -> Working {
        lock(&self.seen).working_since = Some(Instant::now());
        Working(Arc::clone(self))
    }

    /// Returns once nothing has come in for `limit` from now on.
    async fn stalled(&self, limit: Duration) {
        let from = self.clock(&lock(&self.seen));
        loop {
            let idle = {
                let seen = lock(&self.seen);
                self.clock(&seen).saturating_sub(from.max(seen.last))
            };
            let Some(left) = limit.checked_sub(idle).filter(|left| !left.is_zero()) else {
                return;
            };
            tokio::time::sleep(left.max(Duration::from_millis(10))).await;
        }
    }
}

pub(crate) struct Working(Arc<Progress>);

impl Drop for Working {
    fn drop(&mut self) {
        let mut seen = lock(&self.0.seen);
        if let Some(since) = seen.working_since.take() {
            seen.worked += since.elapsed();
        }
    }
}

/// Where a connection keeps the handle [`node_enter`] returns, next to the
/// handles of its builds.
pub(crate) fn place_key(job: &str) -> String {
    format!("queue:{job}")
}

/// `queue.enter` on the node. Firing the returned handle, or dropping it
/// (the link did), gives the place up while no build has picked it up; so
/// does being first with no `progress` for `queue_idle_secs`. A build that
/// comes after that waits at the end of the line.
pub(crate) fn node_enter(
    state: &Arc<ServerState>,
    out: mpsc::UnboundedSender<String>,
    guest: Guest,
    progress: Arc<Progress>,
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
    let queue = &state.node_builds.queue;
    let key = (guest.name, params.job_id.clone());
    // One it held under that name, from a link that dropped, goes.
    let old = lock(&queue.held).remove(&key);
    drop(old);
    let ticket = queue.enter(&guest.counted, lane, limits(state, lane))?;
    let (id, mut ahead) = (ticket.id, ticket.ahead.clone());
    lock(&queue.held).insert(key.clone(), ticket);
    let limit = Duration::from_secs(state.node_config.queue_idle_secs);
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
            let over = async { while ahead.changed().await.is_ok() {} };
            tokio::select! {
                () = over => false,
                () = progress.stalled(limit) => true,
            }
        };
        let stalled = tokio::select! {
            stalled = wait => stalled,
            _ = &mut left => false,
        };
        // Nothing happens when the build has the place by now.
        if state.node_builds.queue.leave(&key, id) && stalled {
            tracing::info!(peer = key.0, job = key.1, "gave up an idle place in line");
        }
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

    fn guest(name: &str) -> Guest {
        Guest {
            name: name.into(),
            counted: name.into(),
        }
    }

    fn limits(slots: usize) -> Limits {
        Limits { slots, places: 2 }
    }

    fn enter(queue: &Queue, lane: Lane, slots: usize) -> Ticket {
        queue.enter("", lane, limits(slots)).unwrap()
    }

    #[test]
    fn another_machine_has_only_so_many_waiting() {
        let queue = Queue::default();
        let enter = |peer, lane| queue.enter(peer, lane, limits(1));
        let first = enter("pc", Lane::Android).unwrap();
        // The one that builds does not count; both lanes do.
        let _apple = enter("pc", Lane::Apple).unwrap();
        let _second = enter("pc", Lane::Android).unwrap();
        let _third = enter("pc", Lane::Apple).unwrap();
        let error = enter("pc", Lane::Android).err().unwrap();
        assert!(error.message.contains("queue_places"), "{error}");
        // Nor does coming without `queue.enter` get around it.
        assert!(
            queue
                .take(&guest("pc"), "9", Lane::Android, limits(1))
                .is_err()
        );
        let _other = enter("laptop", Lane::Android).unwrap();
        let _own: Vec<Ticket> = (0..5).map(|_| enter("", Lane::Android).unwrap()).collect();
        drop(first);
        enter("pc", Lane::Android).unwrap();
    }

    #[test]
    fn a_members_machines_share_their_places_but_not_their_jobs() {
        let queue = Queue::default();
        let from = |name: &str| Guest {
            name: name.into(),
            counted: "u-ana".into(),
        };
        let _first = queue.enter("u-ana", Lane::Android, limits(1)).unwrap();
        let mac = queue.enter("u-ana", Lane::Android, limits(1)).unwrap();
        let mac_id = mac.id;
        lock(&queue.held).insert(("org-m-1".into(), "7".into()), mac);
        // Job 7 of another of her machines is another job.
        let other = queue.take(&from("org-m-2"), "7", Lane::Android, limits(1));
        let other = other.unwrap();
        assert_ne!(other.id, mac_id);
        let error = queue.take(&from("org-m-2"), "8", Lane::Android, limits(1));
        assert!(error.err().unwrap().message.contains("queue_places"));
        let mine = queue.take(&from("org-m-1"), "7", Lane::Android, limits(1));
        assert_eq!(mine.unwrap().id, mac_id);
    }

    #[tokio::test]
    async fn a_stall_is_time_without_uploads_or_work() {
        let limit = Duration::from_millis(400);
        let progress = Arc::new(Progress::default());
        let started = Instant::now();
        let stalled = progress.stalled(limit);
        let busy = async {
            for _ in 0..4 {
                tokio::time::sleep(Duration::from_millis(150)).await;
                progress.received(PROGRESS_BYTES);
            }
            let working = progress.working();
            tokio::time::sleep(Duration::from_millis(600)).await;
            drop(working);
            // A trickle does not count.
            loop {
                tokio::time::sleep(Duration::from_millis(50)).await;
                progress.received(1);
            }
        };
        tokio::select! {
            () = stalled => {}
            () = busy => {}
            () = tokio::time::sleep(Duration::from_secs(20)) => panic!("never stalled"),
        }
        assert!(started.elapsed() >= Duration::from_millis(1600));
    }

    #[test]
    fn builds_take_turns_in_order_and_lanes_do_not_mix() {
        let queue = Queue::default();
        let first = enter(&queue, Lane::Android, 1);
        let second = enter(&queue, Lane::Android, 1);
        let third = enter(&queue, Lane::Android, 1);
        let apple = enter(&queue, Lane::Apple, 1);
        assert_eq!([ahead(&first), ahead(&second), ahead(&third)], [0, 1, 2]);
        assert_eq!(ahead(&apple), 0);
        // One that gives up lets those behind it move.
        drop(second);
        assert_eq!([ahead(&first), ahead(&third)], [0, 1]);
        drop(first);
        assert_eq!(ahead(&third), 0);
        assert_eq!(ahead(&enter(&queue, Lane::Android, 1)), 1);
    }

    #[test]
    fn a_bigger_machine_builds_several_and_none_means_one() {
        let queue = Queue::default();
        let tickets: Vec<Ticket> = (0..4).map(|_| enter(&queue, Lane::Apple, 2)).collect();
        let ahead: Vec<u32> = tickets.iter().map(ahead).collect();
        assert_eq!(ahead, [0, 0, 1, 2]);
        let queue = Queue::default();
        let _first = enter(&queue, Lane::Apple, 0);
        assert_eq!(super::tests::ahead(&enter(&queue, Lane::Apple, 0)), 1);
    }

    #[test]
    fn a_held_place_is_kept_for_its_job_only() {
        let queue = Queue::default();
        let key = ("pc".to_owned(), "7".to_owned());
        let take = |name| {
            queue
                .take(&guest(name), "7", Lane::Android, limits(1))
                .unwrap()
        };
        let mine = queue.enter("pc", Lane::Android, limits(1)).unwrap();
        let id = mine.id;
        lock(&queue.held).insert(key.clone(), mine);
        let other = take("laptop");
        assert_eq!(ahead(&other), 1, "another machine's job 7 waits");
        // An old connection's clean-up leaves a newer place alone.
        assert!(!queue.leave(&key, id + 100));
        let taken = take("pc");
        assert_eq!((taken.id, ahead(&taken)), (id, 0));
    }

    #[tokio::test]
    async fn waiting_hears_each_move() {
        let queue = Queue::default();
        let first = enter(&queue, Lane::Apple, 1);
        let mut second = enter(&queue, Lane::Apple, 1);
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
