//! Purpose-isolated verification finishes before admission to the durable writer queue.

use super::{protocol::Operation, service::Shared};
use hub_core::mailbox::work::{AdmissionKind, WorkPurpose};
use hub_mailbox_store::{RequestContext, SignupOptions, StoreError, VerifiedWork};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Instant,
};
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};

pub(super) enum Prepared {
    None,
    Request(Option<VerifiedWork>),
    Signup {
        options: SignupOptions,
        work: Option<VerifiedWork>,
    },
}

impl Prepared {
    pub(super) fn work(&self) -> Option<&VerifiedWork> {
        match self {
            Self::Request(work) => work.as_ref(),
            _ => None,
        }
    }
    pub(super) fn signup(self) -> Result<(SignupOptions, Option<VerifiedWork>), StoreError> {
        match self {
            Self::Signup { options, work } => Ok((options, work)),
            _ => Err(StoreError::Integrity),
        }
    }
}

pub(super) struct WorkPools {
    public: Arc<Semaphore>,
    invitation: Arc<Semaphore>,
    signup: Arc<Semaphore>,
    running: AtomicUsize,
    closed: AtomicBool,
    drained: Notify,
}

impl Default for WorkPools {
    fn default() -> Self {
        Self {
            public: Arc::new(Semaphore::new(1)),
            invitation: Arc::new(Semaphore::new(1)),
            signup: Arc::new(Semaphore::new(1)),
            running: AtomicUsize::new(0),
            closed: AtomicBool::new(false),
            drained: Notify::new(),
        }
    }
}

pub(super) struct WorkGuard {
    pools: Arc<WorkPools>,
    _permit: Option<OwnedSemaphorePermit>,
}

impl WorkGuard {
    pub(super) fn release_lane(&mut self) {
        self._permit.take();
    }
}

impl Drop for WorkGuard {
    fn drop(&mut self) {
        if self.pools.running.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.pools.drained.notify_waiters();
        }
    }
}

impl WorkPools {
    pub(super) async fn enter(
        self: &Arc<Self>,
        operation: &Operation,
    ) -> Result<WorkGuard, StoreError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(StoreError::RetryLater);
        }
        let lane = match operation {
            Operation::Describe(body) if body.signup.is_some() => Some(&self.signup),
            Operation::Request(body) => match body.admission.decode()?.kind {
                AdmissionKind::WORK => Some(&self.public),
                AdmissionKind::INVITATION => Some(&self.invitation),
                _ => return Err(StoreError::Denied),
            },
            _ => None,
        };
        let permit = match lane {
            Some(lane) => Some(
                Arc::clone(lane)
                    .acquire_owned()
                    .await
                    .map_err(|_| StoreError::RetryLater)?,
            ),
            None => None,
        };
        self.running.fetch_add(1, Ordering::AcqRel);
        let guard = WorkGuard {
            pools: Arc::clone(self),
            _permit: permit,
        };
        if self.closed.load(Ordering::Acquire) {
            return Err(StoreError::RetryLater);
        }
        Ok(guard)
    }

    pub(super) fn close(&self) {
        self.closed.store(true, Ordering::Release);
        for lane in [&self.public, &self.invitation, &self.signup] {
            lane.close();
        }
    }

    pub(super) async fn drain(&self) {
        loop {
            let notified = self.drained.notified();
            if self.running.load(Ordering::Acquire) == 0 {
                return;
            }
            notified.await;
        }
    }
}

impl Shared {
    pub(super) fn prepare(
        &self,
        operation: &Operation,
        context: &RequestContext,
        _kind: hub_core::mailbox::ops::FrameKind,
    ) -> Result<Prepared, StoreError> {
        #[cfg(test)]
        self.test_preparation(_kind)?;
        let sample = self.sample()?;
        let started = Instant::now();
        let result = match operation {
            Operation::Request(request) => {
                let work = self
                    .store()?
                    .prepare_request_work(sample, context, request)?
                    .map(|work| self.work.verify(WorkPurpose::REQUEST, sample.wall_ms, work))
                    .transpose();
                if matches!(&work, Ok(Some(_))) {
                    self.work
                        .record(WorkPurpose::REQUEST, sample.wall_ms, started.elapsed());
                }
                Prepared::Request(work?)
            }
            Operation::Describe(request) if request.signup.is_some() => {
                let mut certificate_id = [0; 16];
                getrandom::fill(&mut certificate_id).map_err(|_| StoreError::RetryLater)?;
                let options = SignupOptions {
                    certificate_id,
                    require_work: self.work_bits(WorkPurpose::SIGNUP, sample.wall_ms)? > 0,
                };
                let work = self
                    .store()?
                    .prepare_signup_work(context, request, options, sample)?
                    .map(|work| self.work.verify(WorkPurpose::SIGNUP, sample.wall_ms, work))
                    .transpose();
                if matches!(&work, Ok(Some(_))) {
                    self.work
                        .record(WorkPurpose::SIGNUP, sample.wall_ms, started.elapsed());
                }
                Prepared::Signup {
                    options,
                    work: work?,
                }
            }
            _ => Prepared::None,
        };
        Ok(result)
    }
}
