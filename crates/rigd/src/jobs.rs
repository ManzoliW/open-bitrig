//! Jobs on the PC: builds (and later runs) with their log and diagnostics.
//!
//! Every change is also pushed to every local client as a `job.*`
//! notification, so the app sees builds the CLI or an agent started. The
//! last few jobs are kept for `job.list` and `job.get`.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use rig_proto::methods::{
    Diagnostic, DuoSimulators, JobDetail, JobDiagnostic, JobDiagnosticParams, JobDone,
    JobDoneParams, JobInfo, JobLog, JobLogParams, JobQueued, JobQueuedParams, JobStarted,
    JobStatus, NotificationMethod, Severity, Simulator,
};
use rig_proto::rpc::{Notification, RpcError};
use tokio::sync::{broadcast, oneshot};

/// Finished jobs kept for `job.list`.
const KEEP: usize = 20;
/// Log kept per job; older lines are dropped first.
const LOG_CAP: usize = 1 << 20;
/// Notifications a slow client may fall behind by before losing some.
const EVENT_BACKLOG: usize = 4096;

struct Job {
    info: JobInfo,
    started: Instant,
    log: String,
    diagnostics: Vec<Diagnostic>,
    cancel: Option<oneshot::Sender<()>>,
}

#[derive(Default)]
struct Inner {
    /// Ids, oldest first.
    order: VecDeque<String>,
    jobs: HashMap<String, Job>,
}

pub struct Jobs {
    next: AtomicU64,
    inner: Mutex<Inner>,
    events: broadcast::Sender<Arc<str>>,
}

impl Default for Jobs {
    fn default() -> Self {
        Self {
            next: AtomicU64::new(1),
            inner: Mutex::default(),
            events: broadcast::channel(EVENT_BACKLOG).0,
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

impl Jobs {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn push<N: NotificationMethod>(&self, params: N::Params) {
        let text = serde_json::to_string(&Notification::new(N::NAME, params))
            .expect("protocol types always serialize");
        // No receivers just means no client is connected.
        let _ = self.events.send(text.into());
    }

    /// Every `job.*` notification from now on, as JSON text.
    pub fn subscribe(&self) -> broadcast::Receiver<Arc<str>> {
        self.events.subscribe()
    }

    /// Starts a job. The receiver fires when someone cancels it.
    pub fn create(
        &self,
        kind: &str,
        project: String,
        node: String,
        title: String,
        simulator: Option<Simulator>,
    ) -> (JobInfo, oneshot::Receiver<()>) {
        self.start(kind, project, node, title, simulator, None)
    }

    /// Starts a run on an emulated iPhone Duo: its simulator is the
    /// cover's, for clients that show one screen.
    pub fn create_duo(
        &self,
        project: String,
        node: String,
        title: String,
        duo: DuoSimulators,
    ) -> (JobInfo, oneshot::Receiver<()>) {
        let cover = duo.cover.clone();
        self.start("run", project, node, title, Some(cover), Some(duo))
    }

    fn start(
        &self,
        kind: &str,
        project: String,
        node: String,
        title: String,
        simulator: Option<Simulator>,
        duo: Option<DuoSimulators>,
    ) -> (JobInfo, oneshot::Receiver<()>) {
        let id = self.next.fetch_add(1, Ordering::Relaxed).to_string();
        let info = JobInfo {
            id: id.clone(),
            kind: kind.to_owned(),
            project,
            node,
            title,
            started_by: crate::principal::caller().member,
            status: JobStatus::Running,
            started_ms: now_ms(),
            duration_ms: None,
            errors: 0,
            warnings: 0,
            simulator,
            duo,
            queued: None,
        };
        let (cancel, cancelled) = oneshot::channel();
        {
            let mut inner = self.lock();
            inner.order.push_back(id.clone());
            inner.jobs.insert(
                id,
                Job {
                    info: info.clone(),
                    started: Instant::now(),
                    log: String::new(),
                    diagnostics: Vec::new(),
                    cancel: Some(cancel),
                },
            );
            prune(&mut inner);
        }
        self.push::<JobStarted>(info.clone());
        (info, cancelled)
    }

    /// Notes how many builds are ahead of a job on its machine; 0 when it
    /// waits no more.
    pub fn queued(&self, id: &str, ahead: u32) {
        {
            let mut inner = self.lock();
            let Some(job) = inner.jobs.get_mut(id) else {
                return;
            };
            let queued = (ahead > 0).then_some(ahead);
            if job.info.queued == queued || job.info.status.is_finished() {
                return;
            }
            job.info.queued = queued;
        }
        self.push::<JobQueued>(JobQueuedParams {
            job_id: id.to_owned(),
            ahead,
        });
    }

    /// Adds lines to a job's log; `text` should end in `\n`.
    pub fn log(&self, id: &str, text: String) {
        if text.is_empty() {
            return;
        }
        {
            let mut inner = self.lock();
            let Some(job) = inner.jobs.get_mut(id) else {
                return;
            };
            job.log.push_str(&text);
            if job.log.len() > LOG_CAP {
                let mut cut = job.log.len() - LOG_CAP / 2;
                while !job.log.is_char_boundary(cut) {
                    cut += 1;
                }
                let cut = job.log[cut..].find('\n').map_or(cut, |n| cut + n + 1);
                job.log.replace_range(..cut, "[earlier lines dropped]\n");
            }
        }
        self.push::<JobLog>(JobLogParams {
            job_id: id.to_owned(),
            text,
        });
    }

    pub fn diagnostic(&self, id: &str, diagnostic: Diagnostic) {
        {
            let mut inner = self.lock();
            let Some(job) = inner.jobs.get_mut(id) else {
                return;
            };
            match diagnostic.severity {
                Severity::Error => job.info.errors += 1,
                Severity::Warning => job.info.warnings += 1,
            }
            job.diagnostics.push(diagnostic.clone());
        }
        self.push::<JobDiagnostic>(JobDiagnosticParams {
            job_id: id.to_owned(),
            diagnostic,
        });
    }

    /// Ends a job; later calls for it do nothing.
    pub fn finish(&self, id: &str, status: JobStatus, error: Option<String>) {
        let done = {
            let mut inner = self.lock();
            let Some(job) = inner.jobs.get_mut(id) else {
                return;
            };
            if job.info.status.is_finished() {
                return;
            }
            let duration_ms = u64::try_from(job.started.elapsed().as_millis()).unwrap_or(u64::MAX);
            job.info.status = status;
            job.info.duration_ms = Some(duration_ms);
            job.info.queued = None;
            job.cancel = None;
            if let Some(error) = &error {
                job.log.push_str(&format!("rig: {error}\n"));
            }
            let done = JobDoneParams {
                job_id: id.to_owned(),
                status,
                duration_ms,
                errors: job.info.errors,
                warnings: job.info.warnings,
                error,
            };
            prune(&mut inner);
            done
        };
        self.push::<JobDone>(done);
    }

    pub fn cancel(&self, id: &str) -> Result<(), RpcError> {
        let mut inner = self.lock();
        let job = inner
            .jobs
            .get_mut(id)
            .ok_or_else(|| RpcError::not_found(format!("no job {id}")))?;
        match job.cancel.take() {
            Some(cancel) => {
                let _ = cancel.send(());
                Ok(())
            }
            None if job.info.status.is_finished() => {
                Err(RpcError::failed(format!("job {id} has already finished")))
            }
            // Asked twice: the first is still being handled.
            None => Ok(()),
        }
    }

    /// Cancels what a member started and is still running.
    pub fn cancel_started_by(&self, member: &str) {
        for job in self.list() {
            if !job.status.is_finished() && job.started_by.is_some_and(|m| m.id == member) {
                let _ = self.cancel(&job.id);
            }
        }
    }

    /// Newest first.
    pub fn list(&self) -> Vec<JobInfo> {
        let inner = self.lock();
        inner
            .order
            .iter()
            .rev()
            .filter_map(|id| inner.jobs.get(id))
            .map(|job| job.info.clone())
            .collect()
    }

    pub fn get(&self, id: &str) -> Result<JobDetail, RpcError> {
        let inner = self.lock();
        let job = inner
            .jobs
            .get(id)
            .ok_or_else(|| RpcError::not_found(format!("no job {id}")))?;
        Ok(JobDetail {
            info: job.info.clone(),
            log: job.log.clone(),
            diagnostics: job.diagnostics.clone(),
        })
    }
}

/// Drops the oldest finished jobs beyond [`KEEP`]; running ones stay.
fn prune(inner: &mut Inner) {
    while inner.order.len() > KEEP {
        let Some(position) = inner.order.iter().position(|id| {
            inner
                .jobs
                .get(id)
                .is_none_or(|job| job.info.status.is_finished())
        }) else {
            return;
        };
        if let Some(id) = inner.order.remove(position) {
            inner.jobs.remove(&id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn error() -> Diagnostic {
        Diagnostic {
            severity: Severity::Error,
            message: "bad".into(),
            file: None,
            path: None,
            line: None,
            column: None,
            category: None,
        }
    }

    #[test]
    fn a_job_from_start_to_done() {
        let jobs = Jobs::default();
        let mut events = jobs.subscribe();
        let (info, mut cancelled) =
            jobs.create("build", "/p".into(), "mac".into(), "App".into(), None);
        jobs.log(&info.id, "one\ntwo\n".into());
        jobs.diagnostic(&info.id, error());
        jobs.cancel(&info.id).unwrap();
        assert!(cancelled.try_recv().is_ok());
        jobs.finish(&info.id, JobStatus::Cancelled, None);
        jobs.finish(&info.id, JobStatus::Failed, None);
        assert!(jobs.cancel(&info.id).is_err());

        let detail = jobs.get(&info.id).unwrap();
        assert_eq!(detail.log, "one\ntwo\n");
        assert_eq!(detail.info.errors, 1);
        assert_eq!(detail.info.status, JobStatus::Cancelled);
        let methods: Vec<String> = std::iter::from_fn(|| events.try_recv().ok())
            .map(|text| {
                let note: Notification = serde_json::from_str(&text).unwrap();
                note.method
            })
            .collect();
        assert_eq!(
            methods,
            ["job.started", "job.log", "job.diagnostic", "job.done"]
        );
    }

    #[test]
    fn a_waiting_job_says_how_many_are_ahead() {
        let jobs = Jobs::default();
        let (info, _c) = jobs.create("build", "/p".into(), "mac".into(), "App".into(), None);
        let mut events = jobs.subscribe();
        jobs.queued(&info.id, 0);
        assert!(events.try_recv().is_err(), "it never waited");
        jobs.queued(&info.id, 2);
        assert_eq!(jobs.get(&info.id).unwrap().info.queued, Some(2));
        jobs.queued(&info.id, 2);
        jobs.queued(&info.id, 0);
        assert_eq!(jobs.get(&info.id).unwrap().info.queued, None);
        let ahead: Vec<u64> = std::iter::from_fn(|| events.try_recv().ok())
            .map(|text| {
                let note: Notification = serde_json::from_str(&text).unwrap();
                assert_eq!(note.method, "job.queued");
                note.params["ahead"].as_u64().unwrap()
            })
            .collect();
        assert_eq!(ahead, [2, 0]);
        // Cancelled while it waits.
        jobs.queued(&info.id, 1);
        jobs.finish(&info.id, JobStatus::Cancelled, None);
        assert_eq!(jobs.get(&info.id).unwrap().info.queued, None);
    }

    #[test]
    fn keeps_recent_jobs_and_all_running_ones() {
        let jobs = Jobs::default();
        let (running, _c) = jobs.create("build", "/p".into(), "mac".into(), "first".into(), None);
        for _ in 0..KEEP + 5 {
            let (info, _c) = jobs.create("build", "/p".into(), "mac".into(), "x".into(), None);
            jobs.finish(&info.id, JobStatus::Succeeded, None);
        }
        let list = jobs.list();
        assert_eq!(list.len(), KEEP);
        assert!(list.iter().any(|j| j.id == running.id));
        assert_eq!(list[0].id, (KEEP + 6).to_string(), "newest first");
    }

    #[test]
    fn long_logs_keep_their_tail() {
        let jobs = Jobs::default();
        let (info, _c) = jobs.create("build", "/p".into(), "mac".into(), "x".into(), None);
        let line = "x".repeat(99) + "\n";
        for _ in 0..(LOG_CAP / 100 + 10) {
            jobs.log(&info.id, line.clone());
        }
        jobs.log(&info.id, "last\n".into());
        let log = jobs.get(&info.id).unwrap().log;
        assert!(log.len() <= LOG_CAP);
        assert!(log.starts_with("[earlier lines dropped]\n"));
        assert!(log.ends_with("last\n"));
    }
}
