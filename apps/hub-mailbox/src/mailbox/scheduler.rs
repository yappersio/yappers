//! Central bounded queue, fair selection and five-millisecond group collection before blocking storage.

mod admission;
mod batch;
mod completion;
mod scope;

use super::{
    ServiceStartError,
    policy::MAINTENANCE_BACKOFF,
    preparation::{Prepared, WorkGuard},
    protocol::Operation,
    service::Shared,
};
use admission::Admission;
pub(super) use admission::{Lease, Source};
use completion::{complete, discard};
use hub_core::mailbox::ops::FrameKind;
use hub_mailbox_store::{
    Actor, MAX_GROUP_BYTES, MAX_GROUP_DELAY_MS, MAX_GROUP_MUTATIONS, RequestContext, StoreError,
};
use hub_net::protocols::mailbox::{
    RequestReceiveGuard, ResponseContext, ServiceError, ServiceResponse,
};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
    time::Instant,
};

pub(super) struct Input {
    pub(super) operation: Operation,
    pub(super) observation: super::stats::Observation,
    pub(super) context: RequestContext,
    pub(super) actor: Option<Actor>,
    pub(super) kind: FrameKind,
    pub(super) bytes: usize,
    pub(super) prepared: Prepared,
    pub(super) response_context: ResponseContext,
    // Operation is declared first and drops before its receive reservation on cancellation.
    pub(super) receive: RequestReceiveGuard,
}
struct Job {
    input: Input,
    lease: Lease,
    response: oneshot::Sender<Result<ReadyOutcome, ServiceError>>,
    ready: Instant,
    _work: WorkGuard,
}

pub(super) struct ReadyOutcome {
    pub(super) response: ServiceResponse,
    pub(super) actor: Option<Actor>,
}
#[derive(Debug)]
pub(super) enum SubmitError {
    Store(StoreError),
    Response(ServiceError),
}
impl From<StoreError> for SubmitError {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

pub(super) struct Scheduler {
    sender: mpsc::Sender<Job>,
    admission: Admission,
    shared: Arc<Shared>,
    stop: watch::Sender<bool>,
    stopping: AtomicBool,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl Scheduler {
    pub(super) fn new(shared: Arc<Shared>) -> Result<Self, ServiceStartError> {
        let runtime =
            tokio::runtime::Handle::try_current().map_err(|_| ServiceStartError::MissingRuntime)?;
        let (sender, receiver) = mpsc::channel(shared.limits.operations);
        let (stop, stopped) = watch::channel(false);
        let worker_shared = Arc::clone(&shared);
        let worker = runtime.spawn(run(receiver, stopped, worker_shared));
        Ok(Self {
            sender,
            admission: Admission::new(shared.limits),
            shared,
            stop,
            stopping: AtomicBool::new(false),
            worker: Mutex::new(Some(worker)),
        })
    }
    pub(super) async fn submit(
        &self,
        mut input: Input,
        source: Source,
    ) -> Result<ReadyOutcome, SubmitError> {
        if self.stopping.load(Ordering::Acquire) {
            return Err(StoreError::RetryLater.into());
        }
        let lease = match self.admission.acquire_from(
            source,
            input.context.remote_endpoint,
            input.operation.class(),
            input.actor.is_some(),
            is_read(&input.operation),
        ) {
            Ok(lease) => lease,
            Err(error) => {
                if matches!(error, StoreError::Poisoned) {
                    // MB-19: a poisoned admission lock stops the service.
                    self.shared.stop_poisoned();
                }
                self.shared.stats.refused(&error);
                return Err(error.into());
            }
        };
        let guard = self.shared.pools.enter(&input.operation).await?;
        let shared = Arc::clone(&self.shared);
        let (mut input, lease, guard) = tokio::task::spawn_blocking(move || {
            let scope = input
                .operation
                .scope(shared.store()?.as_ref(), input.actor.as_ref())?;
            if let Some(copy_id) = scope.copy_id {
                input.observation = input.observation.with_copy(copy_id);
            }
            // A merely named allocation lends its standing to nobody (MBX-02).
            let established = match scope.allocation {
                Some(allocation) if !scope.claimed => shared.established(allocation)?,
                _ => false,
            };
            Ok::<_, StoreError>((
                input,
                lease
                    .bind_with(scope.allocation, established, scope.claimed)
                    .inspect_err(|error| {
                        if matches!(error, StoreError::Poisoned) {
                            shared.stop_poisoned();
                        }
                    })?
                    .bind_grant(scope.grant)?,
                guard,
            ))
        })
        .await
        .map_err(|_| StoreError::RetryLater)??;
        let shared = Arc::clone(&self.shared);
        let (prepared_input, lease, guard, prepared_result) =
            tokio::task::spawn_blocking(move || {
                let mut guard = guard;
                let result = shared.prepare(&input.operation, &input.context, input.kind, source);
                guard.release_lane();
                (input, lease, guard, result)
            })
            .await
            .map_err(|_| StoreError::RetryLater)?;
        input = prepared_input;
        input.prepared = match prepared_result {
            Ok(prepared) => prepared,
            Err(error) => {
                return discard(self.shared.as_ref(), input, lease, error)
                    .map_err(SubmitError::Response);
            }
        };
        if self.stopping.load(Ordering::Acquire) {
            return discard(self.shared.as_ref(), input, lease, StoreError::RetryLater)
                .map_err(SubmitError::Response);
        }
        if let Some(allocation) = lease.allocation {
            self.shared.stats.observe_inbox(allocation.as_bytes());
        }
        self.shared.stats.observe_source(source);
        if is_read(&input.operation) {
            let shared = Arc::clone(&self.shared);
            return tokio::task::spawn_blocking(move || {
                let _work = guard;
                let kind = input.kind;
                let id = input.context.request_id;
                let observation = input.observation;
                let result = shared.sample().and_then(|sample| {
                    shared.execute(
                        input.operation,
                        &input.context,
                        input.actor.as_ref(),
                        sample,
                        kind,
                        input.prepared,
                    )
                });
                shared.stats.record_outcome(&observation, &result);
                shared.hint_result(kind, lease.allocation, &result);
                complete(
                    kind,
                    id,
                    input.receive,
                    input.response_context,
                    lease,
                    result,
                )
            })
            .await
            .map_err(|_| StoreError::RetryLater)?
            .map_err(SubmitError::Response);
        }
        let (response, answer) = oneshot::channel();
        if let Err(error) = self.sender.try_send(Job {
            input,
            lease,
            response,
            ready: Instant::now(),
            _work: guard,
        }) {
            let job = error.into_inner();
            return discard(
                self.shared.as_ref(),
                job.input,
                job.lease,
                StoreError::RetryLater,
            )
            .map_err(SubmitError::Response);
        }
        answer
            .await
            .map_err(|_| StoreError::RetryLater)?
            .map_err(SubmitError::Response)
    }
    pub(super) async fn shutdown(&self) -> Result<(), StoreError> {
        self.stopping.store(true, Ordering::Release);
        self.shared.pools.close();
        self.shared.pools.drain().await;
        let _ = self.stop.send(true);
        let worker = self.worker.lock().map_err(|_| StoreError::Poisoned)?.take();
        if let Some(worker) = worker {
            worker.await.map_err(|_| StoreError::RetryLater)?;
        }
        Ok(())
    }
}

async fn run(
    mut receiver: mpsc::Receiver<Job>,
    mut stopped: watch::Receiver<bool>,
    shared: Arc<Shared>,
) {
    let mut carry = None;
    let mut closing = false;
    let mut next_maintenance = Instant::now();
    loop {
        let first = if let Some(job) = carry.take() {
            Some(job)
        } else if closing {
            receiver.recv().await
        } else {
            tokio::select! {
                biased;
                _=stopped.changed()=>{receiver.close();closing=true;receiver.recv().await},
                job=receiver.recv()=>job,
                _=tokio::time::sleep_until(next_maintenance)=>{
                    next_maintenance = maintain(&shared).await;
                    continue;
                }
            }
        };
        let Some(first) = first else {
            break;
        };
        let deadline = first.ready + Duration::from_millis(MAX_GROUP_DELAY_MS);
        let mut bytes = first.input.bytes;
        let mut jobs = VecDeque::from([first]);
        while jobs.len() < MAX_GROUP_MUTATIONS && Instant::now() < deadline {
            match tokio::time::timeout_at(deadline, receiver.recv()).await {
                Ok(Some(job)) => {
                    if bytes
                        .checked_add(job.input.bytes)
                        .is_none_or(|value| value > MAX_GROUP_BYTES)
                    {
                        carry = Some(job);
                        break;
                    }
                    bytes += job.input.bytes;
                    jobs.push_back(job);
                }
                _ => break,
            }
        }
        let writer = Arc::clone(&shared);
        let _ = tokio::task::spawn_blocking(move || batch::execute(&writer, jobs)).await;
        if Instant::now() >= next_maintenance {
            next_maintenance = maintain(&shared).await;
        }
    }
}

pub(super) async fn maintain(shared: &Arc<Shared>) -> Instant {
    let maintenance = Arc::clone(shared);
    let more_due_work = tokio::task::spawn_blocking(move || maintenance.maintain())
        .await
        .unwrap_or(false);
    if more_due_work {
        tokio::task::yield_now().await;
        Instant::now()
    } else {
        Instant::now() + MAINTENANCE_BACKOFF
    }
}

fn is_read(operation: &Operation) -> bool {
    matches!(operation,Operation::Describe(body) if body.signup.is_none())
        || matches!(operation, Operation::Auth(body) if body.activation.is_none())
        || matches!(
            operation,
            Operation::RecordGet(_)
                | Operation::Status(_)
                | Operation::Pending(_)
                | Operation::Get(_)
                | Operation::Challenge(_)
        )
}
#[cfg(test)]
mod cancellation_tests;

#[cfg(test)]
mod review_tests;

#[cfg(test)]
mod resource_tests;
