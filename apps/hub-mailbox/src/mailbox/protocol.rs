//! Current operation decoding and reply construction; no legacy schemas or implicit success.

use super::service::Shared;
use hub_core::{
    bounded::BoundedBytes,
    codec::{CanonicalBody, decode_canonical_body, encode_canonical_body},
    mailbox::{
        error::{ErrorCode, ErrorReply},
        inbox::{Ack, Get, Pending},
        ops::{FrameKind, MailboxFrame},
        requests::*,
    },
};
use hub_mailbox_store::{
    Actor, ClockSample, MutationReply, MutationRequest, ReadyMutation, RequestContext, StoreError,
};

pub(super) enum Operation {
    Describe(Describe),
    Auth(Auth),
    Allocate(ControlMutation),
    SlotSet(ControlMutation),
    Reset(Reset),
    Plan(PlanSet),
    Grants(GrantBatch),
    RecordPut(RecordPut),
    RecordGet(RecordGet),
    Put(Put),
    Status(Status),
    Pending(Pending),
    Get(Get),
    Ack(Ack),
    Push(PushSet),
    Wake(SiblingWake),
    SpaceWake(SpaceWake),
    Challenge(WorkChallenge),
    Request(RequestPut),
}

pub(super) fn decode(frame: &MailboxFrame) -> Result<Operation, StoreError> {
    let bytes = frame.payload.as_slice();
    macro_rules! body {
        ($variant:ident) => {
            Operation::$variant(decode_canonical_body(bytes)?)
        };
    }
    Ok(match frame.kind {
        FrameKind::DESCRIBE => body!(Describe),
        FrameKind::AUTH => body!(Auth),
        FrameKind::ALLOCATE => body!(Allocate),
        FrameKind::SLOT_SET => body!(SlotSet),
        FrameKind::RESET => body!(Reset),
        FrameKind::PLAN_SET => body!(Plan),
        FrameKind::GRANT_BATCH => body!(Grants),
        FrameKind::RECORD_PUT => body!(RecordPut),
        FrameKind::RECORD_GET => body!(RecordGet),
        FrameKind::PUT => body!(Put),
        FrameKind::STATUS => body!(Status),
        FrameKind::PENDING => body!(Pending),
        FrameKind::GET => body!(Get),
        FrameKind::ACK => body!(Ack),
        FrameKind::PUSH_SET => body!(Push),
        FrameKind::SIBLING_WAKE => body!(Wake),
        FrameKind::SPACE_WAKE => body!(SpaceWake),
        FrameKind::WORK_CHALLENGE => body!(Challenge),
        FrameKind::REQUEST_PUT => body!(Request),
        _ => return Err(StoreError::Unsupported),
    })
}

impl Operation {
    pub(super) fn mutation(self) -> Option<MutationRequest> {
        Some(match self {
            Self::Put(value) => MutationRequest::Put(value),
            Self::Ack(value) => MutationRequest::Ack(value),
            Self::Grants(value) => MutationRequest::Grants(value),
            Self::RecordPut(value) => MutationRequest::Record(value),
            Self::Push(value) => MutationRequest::Push(value),
            Self::Wake(value) => MutationRequest::Wake(value),
            Self::SpaceWake(value) => MutationRequest::SpaceWake(value),
            _ => return None,
        })
    }
}

pub(super) struct Outcome {
    pub(super) frames: Vec<MailboxFrame>,
    pub(super) actor: Option<Actor>,
    /// Copy identities whose `Get` reply carried a body, for stats accounting.
    pub(super) delivered: Vec<[u8; 32]>,
}

impl Shared {
    pub(super) fn execute(
        &self,
        operation: Operation,
        context: &RequestContext,
        actor: Option<&Actor>,
        sample: ClockSample,
        kind: FrameKind,
        prepared: super::preparation::Prepared,
    ) -> Result<Outcome, StoreError> {
        #[cfg(test)]
        self.test_execution(kind)?;
        let id = context.request_id;
        let mut authenticated = None;
        let track_delivery = self.stats.is_enabled();
        let mut delivered = Vec::new();
        macro_rules! one {
            ($value:expr) => {
                vec![reply(kind, id, &$value)?]
            };
        }
        let frames = match operation {
            Operation::Describe(request) => {
                one!(self.describe(context, &request, sample, prepared)?)
            }
            Operation::Auth(request) => {
                let (actor, body) = self.store()?.authenticate(context, &request, sample)?;
                authenticated = Some(actor);
                one!(body)
            }
            Operation::Allocate(request) => one!(
                self.store()?
                    .allocate(context, &request, sample)?
                    .into_outcome()
            ),
            Operation::SlotSet(request) => one!(
                self.store()?
                    .slot_set(context, &request, sample)?
                    .into_outcome()
            ),
            Operation::Reset(request) => {
                one!(
                    self.store()?
                        .reset(context, &request, sample)?
                        .into_outcome()
                )
            }
            Operation::Plan(request) => one!(
                self.store()?
                    .plan_set(context, &request, sample)?
                    .into_outcome()
            ),
            Operation::RecordGet(request) => {
                one!(self.store()?.record_get(sample, actor, context, &request)?)
            }
            Operation::Status(request) => {
                one!(self.store()?.status(sample, actor, context, &request)?)
            }
            Operation::Pending(request) => one!(self.store()?.pending(
                sample,
                actor.ok_or(StoreError::Auth)?,
                context,
                &request
            )?),
            Operation::Get(request) => {
                let replies =
                    self.store()?
                        .get(sample, actor.ok_or(StoreError::Auth)?, context, &request)?;
                if track_delivery {
                    for result in &replies {
                        if let Ok(body) = result
                            && body.state == hub_core::mailbox::replies::GetState::BODY
                        {
                            delivered.push(*body.id.as_bytes());
                        }
                    }
                }
                replies
                    .into_iter()
                    .map(|result| match result {
                        Ok(body) => reply(kind, id, &body),
                        Err(error) => error_reply(kind, id, error.code()),
                    })
                    .collect::<Result<Vec<_>, _>>()?
            }
            Operation::Request(request) => {
                let result =
                    self.store()?
                        .request_put_verified(sample, context, &request, prepared.work());
                // The spam signal counts admissions and spam-like refusals.
                if result
                    .as_ref()
                    .err()
                    .is_none_or(super::signals::spam_refusal)
                {
                    self.signals.record_request(
                        &context.remote_endpoint,
                        prepared.source(),
                        result.is_ok(),
                        sample.wall_ms,
                    );
                }
                one!(result?.into_outcome())
            }
            Operation::Challenge(request) => one!(
                self.work_offer(
                    context,
                    &request,
                    self.store()?
                        .time_for_reply(sample)?
                        .ok_or(StoreError::Clock)?,
                    prepared.source(),
                )?
            ),
            mutation => {
                let request = mutation.mutation().ok_or(StoreError::Malformed)?;
                let ready = ReadyMutation {
                    context: context.clone(),
                    actor: actor.cloned(),
                    request,
                };
                let mut outcomes = self
                    .store()?
                    .commit_group(sample, &[ready])?
                    .into_outcome()
                    .into_iter();
                vec![mutation_reply(
                    kind,
                    id,
                    outcomes.next().ok_or(StoreError::Integrity)??,
                )?]
            }
        };
        Ok(Outcome {
            frames,
            actor: authenticated,
            delivered,
        })
    }
}

pub(super) fn reply<T: CanonicalBody>(
    request: FrameKind,
    id: [u8; 16],
    body: &T,
) -> Result<MailboxFrame, StoreError> {
    let kind = FrameKind::from_code(request.code() | 0x80).ok_or(StoreError::Malformed)?;
    Ok(MailboxFrame {
        kind,
        request_id: id,
        payload: BoundedBytes::new(encode_canonical_body(body)?)
            .map_err(|_| StoreError::Malformed)?,
        ext: Default::default(),
    })
}

pub(super) fn error_reply(
    request: FrameKind,
    id: [u8; 16],
    code: ErrorCode,
) -> Result<MailboxFrame, StoreError> {
    Ok(MailboxFrame {
        kind: FrameKind::ERROR,
        request_id: id,
        payload: BoundedBytes::new(encode_canonical_body(&ErrorReply {
            code,
            retry_after_ms: if code == ErrorCode::RETRY_LATER {
                super::policy::RETRY_AFTER_MS
            } else {
                0
            },
            current_revision: 0,
            unsupported_kind: if code == ErrorCode::UNSUPPORTED {
                request
            } else {
                FrameKind::NONE
            },
            ext: Default::default(),
        })?)
        .map_err(|_| StoreError::Malformed)?,
        ext: Default::default(),
    })
}

pub(super) fn mutation_reply(
    kind: FrameKind,
    id: [u8; 16],
    outcome: MutationReply,
) -> Result<MailboxFrame, StoreError> {
    match outcome {
        MutationReply::Put(body) => reply(kind, id, &body),
        MutationReply::Ack(body) => reply(kind, id, &body),
        MutationReply::Grants(body) => reply(kind, id, &body),
        MutationReply::Record(body) => reply(kind, id, &body),
        MutationReply::Push(body) => reply(kind, id, &body),
    }
}
