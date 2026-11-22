//! Admission starts before connection setup so Auth shares the complete phone opportunity.

use super::{FetchError, FetchLease, MAX_FETCH_BYTES, MAX_FETCH_TIME, budget::Budget};

/// The most solving time one signup gives back to its opportunity and its store turn: a
/// service offer lives two minutes.
pub(crate) const MAX_WORK_SOLVE_TIME: std::time::Duration = std::time::Duration::from_secs(110);
use hub_core::{
    bounded::BoundedBytes,
    codec::{CanonicalBody, encode_canonical_body},
    mailbox::{
        ops::{FrameKind, MailboxFrame},
        replies::{ControlReply, DescribeReply, WorkChallengeReply},
        requests::Auth,
        requests::ControlMutation,
        requests::Describe,
        requests::WorkChallenge,
    },
};
use hub_net::protocols::mailbox::{AUTH_REPLY_WIRE_BYTES, AuthenticatedReader, MailboxSession};

/// One admitted account opportunity, including connection/Auth setup time and bytes.
/// Dropping its async owner does not release a lease held by admitted blocking work.
pub struct FetchOpportunity {
    pub(super) account: hub_core::ids::AccountId,
    pub(super) lease: FetchLease,
    pub(super) deadline: tokio::time::Instant,
    pub(super) budget: Budget,
}
impl FetchOpportunity {
    pub(crate) async fn final_mailbox_empty(
        &mut self,
        reader: &AuthenticatedReader,
    ) -> Result<bool, FetchError> {
        let mut id = [0; 16];
        hub_crypto::EntropySource::fill(&mut hub_crypto::OsEntropy, &mut id)?;
        let request = hub_core::mailbox::inbox::Pending {
            after_seq: 0,
            limit: 1,
            ext: Default::default(),
        };
        let frame = MailboxFrame {
            kind: FrameKind::PENDING,
            request_id: id,
            payload: BoundedBytes::new(encode_canonical_body(&request)?)
                .map_err(|_| FetchError::Budget)?,
            ext: Default::default(),
        };
        self.budget.reserve(
            &frame,
            hub_core::mailbox::replies::PendingReply::MAX_BODY_BYTES
                + MailboxFrame::MAX_WIRE_OVERHEAD_BYTES,
        )?;
        let reply = tokio::time::timeout_at(self.deadline, reader.pending(id, &request))
            .await
            .map_err(|_| FetchError::Deadline)??;
        Ok(reply.items.is_empty() && !reply.more)
    }
    /// Publishes one exact bounded owner grant page under the original wire/time allowance.
    pub(crate) async fn publish_grants(
        &mut self,
        reader: &AuthenticatedReader,
        id: [u8; 16],
        request: &hub_core::mailbox::requests::GrantBatch,
    ) -> Result<hub_core::mailbox::replies::GrantBatchReply, FetchError> {
        use hub_core::mailbox::replies::GrantBatchReply;
        if tokio::time::Instant::now() >= self.deadline {
            return Err(FetchError::Deadline);
        }
        let frame = MailboxFrame {
            kind: FrameKind::GRANT_BATCH,
            request_id: id,
            payload: BoundedBytes::new(encode_canonical_body(request)?)
                .map_err(|_| FetchError::Budget)?,
            ext: Default::default(),
        };
        self.budget.reserve(
            &frame,
            GrantBatchReply::MAX_BODY_BYTES + MailboxFrame::MAX_WIRE_OVERHEAD_BYTES,
        )?;
        tokio::time::timeout_at(self.deadline, reader.grant_batch(id, request))
            .await
            .map_err(|_| FetchError::Deadline)?
            .map_err(Into::into)
    }

    /// Uses the authenticated slot's current R5 blob without a separate endpoint.
    pub(crate) async fn set_push(
        &mut self,
        reader: &AuthenticatedReader,
        id: [u8; 16],
        request: &hub_core::mailbox::requests::PushSet,
    ) -> Result<hub_core::mailbox::replies::PushWakeReply, FetchError> {
        use hub_core::mailbox::replies::PushWakeReply;
        if tokio::time::Instant::now() >= self.deadline {
            return Err(FetchError::Deadline);
        }
        let frame = MailboxFrame {
            kind: FrameKind::PUSH_SET,
            request_id: id,
            payload: BoundedBytes::new(encode_canonical_body(request)?)
                .map_err(|_| FetchError::Budget)?,
            ext: Default::default(),
        };
        self.budget.reserve(
            &frame,
            PushWakeReply::MAX_BODY_BYTES + MailboxFrame::MAX_WIRE_OVERHEAD_BYTES,
        )?;
        tokio::time::timeout_at(self.deadline, reader.push_set(id, request))
            .await
            .map_err(|_| FetchError::Deadline)?
            .map_err(Into::into)
    }
    /// Sends only a content-free own-account sibling hint under this slot session.
    pub(crate) async fn wake_siblings(
        &mut self,
        reader: &AuthenticatedReader,
        id: [u8; 16],
        request: &hub_core::mailbox::requests::SiblingWake,
    ) -> Result<hub_core::mailbox::replies::PushWakeReply, FetchError> {
        use hub_core::mailbox::replies::PushWakeReply;
        if tokio::time::Instant::now() >= self.deadline {
            return Err(FetchError::Deadline);
        }
        let frame = MailboxFrame {
            kind: FrameKind::SIBLING_WAKE,
            request_id: id,
            payload: BoundedBytes::new(encode_canonical_body(request)?)
                .map_err(|_| FetchError::Budget)?,
            ext: Default::default(),
        };
        self.budget.reserve(
            &frame,
            PushWakeReply::MAX_BODY_BYTES + MailboxFrame::MAX_WIRE_OVERHEAD_BYTES,
        )?;
        tokio::time::timeout_at(self.deadline, reader.sibling_wake(id, request))
            .await
            .map_err(|_| FetchError::Deadline)?
            .map_err(Into::into)
    }
    /// Reads an exact owner record/page under the same complete-wire opportunity.
    pub(crate) async fn owned_record(
        &mut self,
        reader: &AuthenticatedReader,
        id: [u8; 16],
        kind: hub_core::mailbox::records::RecordKind,
        record_id: Option<[u8; 32]>,
        page_index: u32,
    ) -> Result<hub_core::mailbox::replies::RecordGetReply, FetchError> {
        use hub_core::mailbox::requests::RecordGet;
        if tokio::time::Instant::now() >= self.deadline {
            return Err(FetchError::Deadline);
        }
        let request = RecordGet {
            kind,
            record_id,
            page_index,
            read_proof: None,
            ext: Default::default(),
        };
        let frame = MailboxFrame {
            kind: FrameKind::RECORD_GET,
            request_id: id,
            payload: BoundedBytes::new(encode_canonical_body(&request)?)
                .map_err(|_| FetchError::Budget)?,
            ext: Default::default(),
        };
        let reserved = self
            .budget
            .reserve(&frame, MailboxSession::RECORD_GET_REPLY_WIRE_BYTES)?;
        let reply = tokio::time::timeout_at(self.deadline, reader.record_get(id, &request))
            .await
            .map_err(|_| FetchError::Deadline)??;
        let actual = encode_canonical_body(&reply)?
            .len()
            .checked_add(MailboxFrame::MAX_WIRE_OVERHEAD_BYTES)
            .ok_or(FetchError::Budget)?;
        self.budget.complete(reserved, actual)?;
        Ok(reply)
    }
    /// Publishes one already frozen record page under the original complete-wire
    /// allowance. A timeout retains its reservation and never advances local custody.
    pub(crate) async fn publish_record(
        &mut self,
        reader: &AuthenticatedReader,
        id: [u8; 16],
        request: &hub_core::mailbox::requests::RecordPut,
    ) -> Result<hub_core::mailbox::replies::RecordPutReply, FetchError> {
        use hub_core::mailbox::replies::RecordPutReply;
        if tokio::time::Instant::now() >= self.deadline {
            return Err(FetchError::Deadline);
        }
        let frame = MailboxFrame {
            kind: FrameKind::RECORD_PUT,
            request_id: id,
            payload: BoundedBytes::new(encode_canonical_body(request)?)
                .map_err(|_| FetchError::Budget)?,
            ext: Default::default(),
        };
        self.budget.reserve(
            &frame,
            RecordPutReply::MAX_BODY_BYTES + MailboxFrame::MAX_WIRE_OVERHEAD_BYTES,
        )?;
        tokio::time::timeout_at(self.deadline, reader.record_put(id, request))
            .await
            .map_err(|_| FetchError::Deadline)?
            .map_err(Into::into)
    }
    /// Obtains a no-signup description inside the original setup wire/time budget.
    /// The caller verifies its paired service signatures and exact connected endpoint.
    pub async fn describe(
        &mut self,
        session: &MailboxSession,
        id: [u8; 16],
    ) -> Result<DescribeReply, FetchError> {
        let request = Describe {
            signup: None,
            ext: Default::default(),
        };
        self.describe_request(session, id, &request).await
    }

    /// Uses the same admitted wire/time budget for an explicitly signed root signup.
    /// Ordinary discovery always calls `describe` with signup absent.
    pub(crate) async fn describe_request(
        &mut self,
        session: &MailboxSession,
        id: [u8; 16],
        request: &Describe,
    ) -> Result<DescribeReply, FetchError> {
        if tokio::time::Instant::now() >= self.deadline {
            return Err(FetchError::Deadline);
        }
        let frame = MailboxFrame {
            kind: FrameKind::DESCRIBE,
            request_id: id,
            payload: BoundedBytes::new(encode_canonical_body(request)?)
                .map_err(|_| FetchError::Budget)?,
            ext: Default::default(),
        };
        self.budget.reserve(
            &frame,
            DescribeReply::MAX_BODY_BYTES + MailboxFrame::MAX_WIRE_OVERHEAD_BYTES,
        )?;
        tokio::time::timeout_at(self.deadline, session.describe(id, request))
            .await
            .map_err(|_| FetchError::Deadline)?
            .map_err(Into::into)
    }

    /// MS-4: asks the service for the work offer a signup needs, within the same wire/time
    /// allowance as the signup itself.
    pub(crate) async fn work_challenge(
        &mut self,
        session: &MailboxSession,
        id: [u8; 16],
        request: &WorkChallenge,
    ) -> Result<WorkChallengeReply, FetchError> {
        if tokio::time::Instant::now() >= self.deadline {
            return Err(FetchError::Deadline);
        }
        let frame = MailboxFrame {
            kind: FrameKind::WORK_CHALLENGE,
            request_id: id,
            payload: BoundedBytes::new(encode_canonical_body(request)?)
                .map_err(|_| FetchError::Budget)?,
            ext: Default::default(),
        };
        self.budget.reserve(
            &frame,
            WorkChallengeReply::MAX_BODY_BYTES + MailboxFrame::MAX_WIRE_OVERHEAD_BYTES,
        )?;
        tokio::time::timeout_at(self.deadline, session.work_challenge(id, request))
            .await
            .map_err(|_| FetchError::Deadline)?
            .map_err(Into::into)
    }

    /// Gives back the time the device spent solving work, which needs no wire or service
    /// time, so a signup that had to solve work still gets its own network allowance;
    /// never more than an offer lives.
    pub(crate) fn allow_solved_work(&mut self, spent: std::time::Duration) {
        self.deadline += spent.min(MAX_WORK_SOLVE_TIME);
    }

    /// Replays only Allocate/SlotSet within the original setup wire/time allowance.
    /// This never grants root-free Reset or creates another opportunity budget.
    pub async fn publish_roster(
        &mut self,
        session: &MailboxSession,
        id: [u8; 16],
        kind: FrameKind,
        request: &ControlMutation,
    ) -> Result<ControlReply, FetchError> {
        if !matches!(kind, FrameKind::ALLOCATE | FrameKind::SLOT_SET) {
            return Err(FetchError::Identity);
        }
        if tokio::time::Instant::now() >= self.deadline {
            return Err(FetchError::Deadline);
        }
        let frame = MailboxFrame {
            kind,
            request_id: id,
            payload: BoundedBytes::new(encode_canonical_body(request)?)
                .map_err(|_| FetchError::Budget)?,
            ext: Default::default(),
        };
        let maximum = ControlReply::MAX_BODY_BYTES + MailboxFrame::MAX_WIRE_OVERHEAD_BYTES;
        self.budget.reserve(&frame, maximum)?;
        tokio::time::timeout_at(self.deadline, async {
            if kind == FrameKind::ALLOCATE {
                session.allocate(id, request).await
            } else {
                session.slot_set(id, request).await
            }
        })
        .await
        .map_err(|_| FetchError::Deadline)?
        .map_err(Into::into)
    }
    pub(super) fn new(account: hub_core::ids::AccountId, lease: FetchLease) -> Self {
        Self {
            account,
            lease,
            deadline: tokio::time::Instant::now() + MAX_FETCH_TIME,
            budget: Budget::new(),
        }
    }
    /// Account whose single-flight admission this opportunity retains.
    pub const fn account(&self) -> hub_core::ids::AccountId {
        self.account
    }
    /// Shared deadline for dialing and all other setup before authenticated fetch.
    pub const fn deadline(&self) -> tokio::time::Instant {
        self.deadline
    }
    /// Token retained by any admitted blocking setup/receive job until it finishes.
    pub fn lease(&self) -> FetchLease {
        self.lease.clone()
    }
    /// Complete application wire bytes charged, including failed Auth exchanges.
    pub fn charged_bytes(&self) -> usize {
        MAX_FETCH_BYTES - self.budget.bytes
    }
    /// Authenticates within the original deadline and conservatively charges its
    /// exact request plus the operation-bounded maximum response before sending.
    /// The shared network client bounds declared replies before allocating bodies.
    pub async fn authenticate(
        &mut self,
        session: &MailboxSession,
        id: [u8; 16],
        auth: &Auth,
    ) -> Result<AuthenticatedReader, FetchError> {
        if tokio::time::Instant::now() >= self.deadline {
            return Err(FetchError::Deadline);
        }
        let request = MailboxFrame {
            kind: FrameKind::AUTH,
            request_id: id,
            payload: BoundedBytes::new(encode_canonical_body(auth)?)
                .map_err(|_| FetchError::Budget)?,
            ext: Default::default(),
        };
        self.budget.reserve(&request, AUTH_REPLY_WIRE_BYTES)?;
        tokio::time::timeout_at(
            self.deadline,
            session.authenticate_bounded(id, auth, AUTH_REPLY_WIRE_BYTES),
        )
        .await
        .map_err(|_| FetchError::Deadline)?
        .map_err(Into::into)
    }
}
