//! Account-document CPU work only: two running and four waiting admissions.
//! Queue admission precedes large captures/loads/spawn. Running permits live
//! INSIDE non-abortable blocking closures, never merely in their async waiter.
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU8, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

const RUNNING: usize = 2;
const QUEUED: usize = 4;
const SAMPLE_LIMIT: usize = 1_024;

#[cfg(feature = "scale-lab")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DocumentCpuWork {
    pub peak_running: usize,
    pub queue_samples: usize,
    pub queue_p95_us: u64,
    pub queue_p99_us: u64,
    pub run_p95_us: u64,
    pub run_p99_us: u64,
}

#[derive(Debug)]
pub(crate) enum CpuLaneError {
    Full,
    Deadline,
    Join,
}

#[derive(Default)]
struct Samples {
    queue_us: VecDeque<u64>,
    run_us: VecDeque<u64>,
}

pub(crate) struct DocumentCpuLane {
    running: Arc<Semaphore>,
    queued: Arc<Semaphore>,
    active: AtomicUsize,
    peak: AtomicUsize,
    samples: Mutex<Samples>,
    #[cfg(test)]
    queued_notice: tokio::sync::Notify,
    #[cfg(test)]
    admissions: AtomicUsize,
}
impl Default for DocumentCpuLane {
    fn default() -> Self {
        Self::with_capacity(RUNNING, QUEUED)
    }
}
impl DocumentCpuLane {
    /// A lane of its own size, so one kind of work cannot fill another's (code review
    /// app-sync-dm #1: typing notices).
    pub(crate) fn with_capacity(running: usize, queued: usize) -> Self {
        Self {
            running: Arc::new(Semaphore::new(running)),
            queued: Arc::new(Semaphore::new(queued)),
            active: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            samples: Mutex::new(Samples::default()),
            #[cfg(test)]
            queued_notice: tokio::sync::Notify::new(),
            #[cfg(test)]
            admissions: AtomicUsize::new(0),
        }
    }
}

pub(crate) struct CpuAdmission {
    permit: OwnedSemaphorePermit,
    lane: Arc<DocumentCpuLane>,
    requested: Instant,
}

impl DocumentCpuLane {
    pub(crate) async fn admit(
        self: &Arc<Self>,
        deadline: Instant,
    ) -> Result<CpuAdmission, CpuLaneError> {
        if Instant::now() >= deadline {
            return Err(CpuLaneError::Deadline);
        }
        let started = Instant::now();
        let permit = match Arc::clone(&self.running).try_acquire_owned() {
            Ok(permit) => permit,
            Err(_) => {
                // No unbounded semaphore waiter list. No history/state clone exists here.
                let queue = Arc::clone(&self.queued)
                    .try_acquire_owned()
                    .map_err(|_| CpuLaneError::Full)?;
                #[cfg(test)]
                self.queued_notice.notify_one();
                let acquired = tokio::time::timeout_at(
                    deadline.into(),
                    Arc::clone(&self.running).acquire_owned(),
                )
                .await
                .map_err(|_| CpuLaneError::Deadline)?
                .map_err(|_| CpuLaneError::Full)?;
                drop(queue);
                acquired
            }
        };
        if Instant::now() >= deadline {
            return Err(CpuLaneError::Deadline);
        }
        #[cfg(test)]
        self.admissions.fetch_add(1, Ordering::AcqRel);
        Ok(CpuAdmission {
            permit,
            lane: Arc::clone(self),
            requested: started,
        })
    }

    fn record(&self, queue: Duration, run: Duration) {
        if let Ok(mut samples) = self.samples.lock() {
            if samples.queue_us.len() == SAMPLE_LIMIT {
                samples.queue_us.pop_front();
            }
            if samples.run_us.len() == SAMPLE_LIMIT {
                samples.run_us.pop_front();
            }
            samples
                .queue_us
                .push_back(u64::try_from(queue.as_micros()).unwrap_or(u64::MAX));
            samples
                .run_us
                .push_back(u64::try_from(run.as_micros()).unwrap_or(u64::MAX));
        }
    }

    #[cfg(test)]
    pub(crate) fn available_running_for_test(&self) -> usize {
        self.running.available_permits()
    }

    #[cfg(test)]
    pub(crate) fn available_queued_for_test(&self) -> usize {
        self.queued.available_permits()
    }

    #[cfg(test)]
    pub(crate) fn admissions_for_test(&self) -> usize {
        self.admissions.load(Ordering::Acquire)
    }

    #[cfg(any(test, feature = "scale-lab"))]
    pub(crate) fn measured(&self) -> (usize, Vec<u64>, Vec<u64>) {
        let samples = self.samples.lock().unwrap();
        (
            self.peak.load(Ordering::Acquire),
            samples.queue_us.iter().copied().collect(),
            samples.run_us.iter().copied().collect(),
        )
    }
}

struct RunningGuard {
    lane: Arc<DocumentCpuLane>,
    queued: Duration,
    started: Instant,
}
impl Drop for RunningGuard {
    fn drop(&mut self) {
        self.lane.record(self.queued, self.started.elapsed());
        self.lane.active.fetch_sub(1, Ordering::AcqRel);
    }
}

impl CpuAdmission {
    pub(crate) async fn run_until<R: Send + 'static>(
        self,
        deadline: Instant,
        job: impl FnOnce() -> R + Send + 'static,
    ) -> Result<R, CpuLaneError> {
        let handle = tokio::task::spawn_blocking(move || {
            if Instant::now() >= deadline {
                return Err(CpuLaneError::Deadline);
            }
            let active = self.lane.active.fetch_add(1, Ordering::AcqRel) + 1;
            self.lane.peak.fetch_max(active, Ordering::AcqRel);
            let guard = RunningGuard {
                lane: Arc::clone(&self.lane),
                queued: self.requested.elapsed(),
                started: Instant::now(),
            };
            let result = job();
            drop(guard);
            // Explicitly after ALL job work, even if the async caller vanished.
            drop(self.permit);
            Ok(result)
        });
        tokio::time::timeout_at(deadline.into(), handle)
            .await
            .map_err(|_| CpuLaneError::Deadline)?
            .map_err(|_| CpuLaneError::Join)?
    }
}

/// Cancellation before writer admission prohibits writes. An atomic writer
/// admitted first may finish; cancellation cannot split a durable transaction.
const CANCELLED: u8 = 1;
const COMMIT_ADMITTED: u8 = 2;
#[derive(Default)]
pub(crate) struct JobControl {
    phase: AtomicU8,
}
impl JobControl {
    pub(crate) fn cancelled(&self) -> bool {
        self.phase.load(Ordering::Acquire) & CANCELLED != 0
    }
    fn cancel(&self) {
        // Cancellation is sticky even while an admitted writer is finishing.
        self.phase.fetch_or(CANCELLED, Ordering::AcqRel);
    }
    pub(crate) fn admit_commit(self: &Arc<Self>) -> Result<CommitAdmission, CpuLaneError> {
        self.phase
            .compare_exchange(0, COMMIT_ADMITTED, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| CpuLaneError::Deadline)?;
        Ok(CommitAdmission {
            control: Arc::clone(self),
            #[cfg(test)]
            before_release: None,
        })
    }
}

pub(crate) struct CommitAdmission {
    control: Arc<JobControl>,
    #[cfg(test)]
    before_release: Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>,
}
impl Drop for CommitAdmission {
    fn drop(&mut self) {
        #[cfg(test)]
        if let Some((entered, release)) = self.before_release.take() {
            entered.send(()).unwrap();
            release.recv_timeout(Duration::from_secs(10)).unwrap();
        }
        // Clear only admission. A concurrent fetch_or(CANCELLED) cannot be lost.
        self.control.phase.fetch_and(CANCELLED, Ordering::AcqRel);
    }
}

pub(crate) struct CallerCancellation {
    control: Arc<JobControl>,
    armed: bool,
}
impl CallerCancellation {
    pub(crate) fn new(control: Arc<JobControl>) -> Self {
        Self {
            control,
            armed: true,
        }
    }
    pub(crate) fn disarm(&mut self) {
        self.armed = false;
    }
}
impl Drop for CallerCancellation {
    fn drop(&mut self) {
        if self.armed {
            self.control.cancel();
        }
    }
}

#[cfg(feature = "scale-lab")]
impl crate::HubApp {
    /// Actual account worker wall durations; these are NOT audio or CPU-time metrics.
    pub fn document_cpu_lane_work(&self) -> DocumentCpuWork {
        let (peak, mut queue, mut run) = self.document_cpu_lane.measured();
        queue.sort_unstable();
        run.sort_unstable();
        let percentile = |values: &[u64], n: usize| {
            if values.is_empty() {
                0
            } else {
                values[((values.len() - 1) * n) / 100]
            }
        };
        DocumentCpuWork {
            peak_running: peak,
            queue_samples: queue.len(),
            queue_p95_us: percentile(&queue, 95),
            queue_p99_us: percentile(&queue, 99),
            run_p95_us: percentile(&run, 95),
            run_p99_us: percentile(&run, 99),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::oneshot;

    #[test]
    fn cancellation_during_real_guard_drop_stays_sticky_after_release() {
        let control = Arc::new(JobControl::default());
        let mut guard = control.admit_commit().unwrap();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        guard.before_release = Some((entered_tx, release_rx));
        let dropping = std::thread::spawn(move || drop(guard));
        entered_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        control.cancel();
        assert!(control.cancelled());
        assert!(control.admit_commit().is_err());
        release_tx.send(()).unwrap();
        dropping.join().unwrap();
        assert_eq!(control.phase.load(Ordering::Acquire), CANCELLED);
        assert!(control.admit_commit().is_err());
        // The opposite release/cancel ordering is sticky too.
        let control = Arc::new(JobControl::default());
        drop(control.admit_commit().unwrap());
        control.cancel();
        assert!(control.admit_commit().is_err());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    async fn cancelled_awaiter_never_releases_a_running_worker_permit() {
        let lane = Arc::new(DocumentCpuLane::default());
        let deadline = Instant::now() + Duration::from_secs(10);
        let (entered_tx, entered_rx) = oneshot::channel();
        let (finished_tx, finished_rx) = oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let admission = lane.admit(deadline).await.unwrap();
        let waiting = tokio::spawn(async move {
            admission
                .run_until(deadline, move || {
                    entered_tx.send(()).unwrap();
                    release_rx.recv_timeout(Duration::from_secs(10)).unwrap();
                    finished_tx.send(()).unwrap();
                })
                .await
        });
        entered_rx.await.unwrap();
        waiting.abort();
        assert!(waiting.await.unwrap_err().is_cancelled());
        assert_eq!(lane.running.available_permits(), 1);
        release_tx.send(()).unwrap();
        finished_rx.await.unwrap();
        // Acquire both permits rather than poll any active counter.
        let one = lane.admit(deadline).await.unwrap();
        let two = lane.admit(deadline).await.unwrap();
        drop((one, two));
        assert_eq!(lane.measured().0, 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    async fn queue_is_bounded_before_job_capture_and_deadline_releases_only_waiting_slot() {
        let lane = Arc::new(DocumentCpuLane::default());
        let deadline = Instant::now() + Duration::from_secs(10);
        let one = lane.admit(deadline).await.unwrap();
        let two = lane.admit(deadline).await.unwrap();
        let mut waiting = Vec::new();
        for _ in 0..4 {
            let lane_job = Arc::clone(&lane);
            waiting.push(tokio::spawn(async move { lane_job.admit(deadline).await }));
            lane.queued_notice.notified().await;
        }
        let captured = AtomicUsize::new(0);
        let refusal = lane.admit(deadline).await;
        if refusal.is_ok() {
            captured.fetch_add(1, Ordering::Relaxed);
        }
        assert!(matches!(refusal, Err(CpuLaneError::Full)));
        assert_eq!(captured.load(Ordering::Relaxed), 0);
        for job in waiting {
            job.abort();
            let _ = job.await;
        }
        assert_eq!(lane.queued.available_permits(), 4);
        let timed = lane.admit(Instant::now() + Duration::from_millis(10)).await;
        assert!(matches!(timed, Err(CpuLaneError::Deadline)));
        assert_eq!(lane.queued.available_permits(), 4);
        assert_eq!(
            lane.running.available_permits(),
            0,
            "waiting timeout cannot release another running lease"
        );
        drop((one, two));
    }

    #[test]
    fn cancellation_linearizes_before_new_writer_admission() {
        let control = Arc::new(JobControl::default());
        let cancellation = CallerCancellation::new(Arc::clone(&control));
        drop(cancellation);
        assert!(control.admit_commit().is_err());
        let admitted_first = Arc::new(JobControl::default());
        let guard = admitted_first.admit_commit().unwrap();
        drop(CallerCancellation::new(Arc::clone(&admitted_first)));
        // The already admitted atomic writer may finish; it cannot be followed by another.
        drop(guard);
        assert!(admitted_first.admit_commit().is_err());
    }
}
