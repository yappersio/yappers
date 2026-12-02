//! Purpose-isolated verification finishes before admission to the durable writer queue.

use super::{
    policy::Limits, protocol::Operation, scheduler::Source, service::Shared, signals::SourceKey,
};
use hub_core::{
    codec::decode_canonical_body,
    mailbox::work::{AdmissionKind, WorkProof, WorkPurpose},
};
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
    /// A work challenge and the direct source it came from, if any.
    Challenge(Option<SourceKey>),
    Request {
        work: Option<VerifiedWork>,
        source: Option<SourceKey>,
    },
    Signup {
        options: SignupOptions,
        work: Option<VerifiedWork>,
        source: Option<SourceKey>,
    },
}

impl Prepared {
    pub(super) fn work(&self) -> Option<&VerifiedWork> {
        match self {
            Self::Request { work, .. } => work.as_ref(),
            _ => None,
        }
    }
    pub(super) fn source(&self) -> Option<SourceKey> {
        match self {
            Self::Challenge(source) | Self::Request { source, .. } => *source,
            _ => None,
        }
    }
    pub(super) fn signup(
        self,
    ) -> Result<(SignupOptions, Option<VerifiedWork>, Option<SourceKey>), StoreError> {
        match self {
            Self::Signup {
                options,
                work,
                source,
            } => Ok((options, work, source)),
            _ => Err(StoreError::Integrity),
        }
    }
}

/// Only Argon2 verification is bounded: one lane per purpose, each sized
/// from the cores, so signups and requests that carry work verify in
/// parallel and an attack on one purpose leaves the other its share.
/// Invitations and signups without work take no lane at all.
pub(super) struct WorkPools {
    request: Arc<Semaphore>,
    signup: Arc<Semaphore>,
    running: AtomicUsize,
    closed: AtomicBool,
    drained: Notify,
}

impl WorkPools {
    pub(super) fn new(limits: Limits) -> Self {
        Self {
            request: Arc::new(Semaphore::new(limits.verifications)),
            signup: Arc::new(Semaphore::new(limits.verifications)),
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
            Operation::Describe(body) => match &body.signup {
                Some(signup) if signup.decode()?.work.is_some() => Some(&self.signup),
                _ => None,
            },
            Operation::Request(body) => match body.admission.decode()?.kind {
                AdmissionKind::WORK => Some(&self.request),
                AdmissionKind::INVITATION => None,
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
        for lane in [&self.request, &self.signup] {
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
        source: Source,
    ) -> Result<Prepared, StoreError> {
        #[cfg(test)]
        self.test_preparation(_kind)?;
        let sample = self.sample()?;
        let started = Instant::now();
        let source = SourceKey::of(source);
        let result = match operation {
            Operation::Challenge(_) => Prepared::Challenge(source),
            Operation::Request(request) => {
                let work = self.prepare_request(request, context, source, sample.wall_ms);
                if let Err(error) = &work
                    && super::signals::spam_refusal(error)
                {
                    self.signals.record_request(
                        &context.remote_endpoint,
                        source,
                        false,
                        sample.wall_ms,
                    );
                }
                if matches!(&work, Ok(Some(_))) {
                    self.work
                        .record(WorkPurpose::REQUEST, sample.wall_ms, started.elapsed());
                }
                Prepared::Request {
                    work: work?,
                    source,
                }
            }
            Operation::Describe(request) if request.signup.is_some() => {
                let mut certificate_id = [0; 16];
                getrandom::fill(&mut certificate_id).map_err(|_| StoreError::RetryLater)?;
                // In-memory source load (direct connections only): the
                // signup's offer must carry it.
                let source_bits = self.signals.signup_bits(source, sample.wall_ms)?;
                let offered = request
                    .signup
                    .as_ref()
                    .map(|signup| signup.decode())
                    .transpose()?
                    .and_then(|signup| signup.work)
                    .map(|proof| proof.decode()?.offer.decode().map(|offer| offer.bits))
                    .transpose()?;
                if source_bits > 0 && offered.is_none_or(|bits| bits < source_bits) {
                    return Err(StoreError::WorkRequired);
                }
                let options = SignupOptions {
                    certificate_id,
                    require_work: self.work_bits(WorkPurpose::SIGNUP, sample.wall_ms)? > 0,
                };
                let work = self
                    .store()?
                    .prepare_signup_work(context, request, options, sample)?
                    .map(|work| {
                        self.verify_counted(
                            WorkPurpose::SIGNUP,
                            context,
                            source,
                            sample.wall_ms,
                            work,
                        )
                    })
                    .transpose();
                if matches!(&work, Ok(Some(_))) {
                    self.work
                        .record(WorkPurpose::SIGNUP, sample.wall_ms, started.elapsed());
                }
                Prepared::Signup {
                    options,
                    work: work?,
                    source,
                }
            }
            _ => Prepared::None,
        };
        Ok(result)
    }

    /// Runs the store's own preflight, then checks the in-memory sender
    /// signals against the offer of a request that still needs work (never
    /// against an exact retry), and verifies that work.
    fn prepare_request(
        &self,
        request: &hub_core::mailbox::requests::RequestPut,
        context: &RequestContext,
        source: Option<SourceKey>,
        now: u64,
    ) -> Result<Option<VerifiedWork>, StoreError> {
        let sample = self.sample()?;
        let store = self.store()?;
        let Some(pending) = store.prepare_request_work(sample, context, request)? else {
            return Ok(None);
        };
        let offered =
            decode_canonical_body::<WorkProof>(request.admission.decode()?.payload.as_slice())?
                .offer
                .decode()?
                .bits;
        let entry = request
            .copy
            .decode()?
            .header
            .decode()?
            .grant_id
            .into_bytes();
        let store_floor = store.request_work_floor(entry, &context.remote_endpoint, sample)?;
        let floor =
            self.signals
                .request_floor(store_floor, &context.remote_endpoint, source, now)?;
        if offered < floor {
            return Err(StoreError::WorkRequired);
        }
        self.verify_counted(WorkPurpose::REQUEST, context, source, now, pending)
            .map(Some)
    }

    /// MB-13: every cheap check (signature, binding, nonce, expiry) ran in
    /// the store's preflight; the Argon2 evaluation runs only while the
    /// sender's wrong-solution budget lasts, and a wrong one is counted.
    fn verify_counted(
        &self,
        purpose: WorkPurpose,
        context: &RequestContext,
        source: Option<SourceKey>,
        now: u64,
        work: hub_mailbox_store::WorkToVerify,
    ) -> Result<VerifiedWork, StoreError> {
        if !self
            .signals
            .solution_allowed(&context.remote_endpoint, source, now)?
        {
            return Err(StoreError::RetryLater);
        }
        self.work.verify(purpose, now, work).inspect_err(|error| {
            if matches!(error, StoreError::Denied) {
                self.signals
                    .record_failed_solution(&context.remote_endpoint, source, now);
            }
        })
    }
}
