//! Typed single-frame operations that use root/slot/grant possession in their own bodies.

use super::{ClientError, MailboxSession, ReceivedFrames};
use hub_core::{
    codec::CanonicalBody,
    mailbox_next::{ops::FrameKind, replies, requests},
};

impl MailboxSession {
    /// Maximum complete RecordGet reply, including reserved envelope fields and Hub header.
    pub const RECORD_GET_REPLY_WIRE_BYTES: usize =
        hub_core::mailbox_next::storage_types::client_acquisition::RECORD_REPLY_WIRE_BYTES;

    /// Reads an exact guarded capability response within its complete-wire bound.
    /// Unknown payload/head fields remain available for durable foreground evidence.
    pub async fn record_get_exact(
        &self,
        id: [u8; 16],
        request: &requests::RecordGet,
        wire_bytes: usize,
    ) -> Result<ReceivedFrames, ClientError> {
        if request.read_proof.is_none() {
            return Err(ClientError::Authentication);
        }
        self.record_page_exact(id, request, wire_bytes).await
    }
    pub(super) async fn record_page_exact(
        &self,
        id: [u8; 16],
        request: &requests::RecordGet,
        wire_bytes: usize,
    ) -> Result<ReceivedFrames, ClientError> {
        let frame = self.frame(id, FrameKind::RECORD_GET, request)?;
        self.exchange_bounded(frame, 1, wire_bytes.min(Self::RECORD_GET_REPLY_WIRE_BYTES))
            .await
    }
    /// Applies the same typed record response binding used by ordinary record_get.
    /// Exact-frame callers retain their receive permit while decoding or parking bytes.
    pub fn decode_record_get_reply(
        frame: &hub_core::mailbox_next::frame_decode::DecodedMailboxFrame,
        id: [u8; 16],
        request: &requests::RecordGet,
    ) -> Result<replies::RecordGetReply, ClientError> {
        if frame.frame.request_id != id
            || !matches!(
                frame.frame.kind,
                FrameKind::RECORD_GET_REPLY | FrameKind::ERROR
            )
        {
            return Err(ClientError::UnexpectedReply);
        }
        let reply: replies::RecordGetReply =
            super::session::decode_received(frame, id, FrameKind::RECORD_GET)?;
        let head = reply.head.decode()?;
        if reply.page_index != request.page_index
            || head.kind != request.kind
            || request.record_id.is_some_and(|id| id != head.record_id)
        {
            return Err(ClientError::UnexpectedReply);
        }
        Ok(reply)
    }
    /// Fetches signed discovery and an enrollment certificate only when signup was requested.
    /// The caller verifies the service pin before trusting carried endpoints or time.
    pub async fn describe(
        &self,
        id: [u8; 16],
        request: &requests::Describe,
    ) -> Result<replies::DescribeReply, ClientError> {
        let reply: replies::DescribeReply = self.request(id, FrameKind::DESCRIBE, request).await?;
        if reply.certificate.is_some() != request.signup.is_some() {
            return Err(self.unexpected_reply());
        }
        Ok(reply)
    }
    /// Publishes an included slot's possession proof and complete root-signed roster.
    pub async fn allocate(
        &self,
        id: [u8; 16],
        request: &requests::Allocate,
    ) -> Result<replies::ControlReply, ClientError> {
        self.control(
            id,
            FrameKind::ALLOCATE,
            request,
            request.roster.decode()?.revision,
        )
        .await
    }
    /// Publishes a higher signed slot set without granting the transporter root authority.
    pub async fn slot_set(
        &self,
        id: [u8; 16],
        request: &requests::SlotSet,
    ) -> Result<replies::ControlReply, ClientError> {
        self.control(
            id,
            FrameKind::SLOT_SET,
            request,
            request.roster.decode()?.revision,
        )
        .await
    }
    /// Sends the direct recovery-key reset proof for an explicitly authorized compromise reset.
    pub async fn reset(
        &self,
        id: [u8; 16],
        request: &requests::Reset,
    ) -> Result<replies::ControlReply, ClientError> {
        self.control(
            id,
            FrameKind::RESET,
            request,
            request.roster.decode()?.revision,
        )
        .await
    }
    /// Publishes the exact signed operating plan and current actor's proof.
    pub async fn plan_set(
        &self,
        id: [u8; 16],
        request: &requests::PlanSet,
    ) -> Result<replies::ControlReply, ClientError> {
        self.control(
            id,
            FrameKind::PLAN_SET,
            request,
            request.roster.decode()?.revision,
        )
        .await
    }
    async fn control<Q: CanonicalBody>(
        &self,
        id: [u8; 16],
        kind: FrameKind,
        request: &Q,
        revision: u64,
    ) -> Result<replies::ControlReply, ClientError> {
        let reply: replies::ControlReply = self.request(id, kind, request).await?;
        if reply.control_revision < revision {
            return Err(self.unexpected_reply());
        }
        Ok(reply)
    }
    /// Reads a capability-authorized authority page; owner reads use an authenticated reader.
    pub async fn record_get(
        &self,
        id: [u8; 16],
        request: &requests::RecordGet,
    ) -> Result<replies::RecordGetReply, ClientError> {
        if request.read_proof.is_none() {
            return Err(ClientError::Authentication);
        }
        self.record_page(id, request).await
    }
    pub(super) async fn record_page(
        &self,
        id: [u8; 16],
        request: &requests::RecordGet,
    ) -> Result<replies::RecordGetReply, ClientError> {
        let frames = self
            .record_page_exact(id, request, Self::RECORD_GET_REPLY_WIRE_BYTES)
            .await?;
        let frame = frames
            .frames()
            .first()
            .ok_or(ClientError::UnexpectedReply)?;
        Self::decode_record_get_reply(frame, id, request).map_err(|error| {
            if matches!(error, ClientError::UnexpectedReply) {
                self.unexpected_reply()
            } else {
                error
            }
        })
    }
    /// Sends one complete contact-grant PUT without an Auth exchange or a hidden retry.
    pub async fn put(
        &self,
        id: [u8; 16],
        request: &requests::Put,
    ) -> Result<replies::PutReply, ClientError> {
        if request.copy.decode()?.header.decode()?.grant_id.is_zero() {
            return Err(ClientError::Authentication);
        }
        self.request(id, FrameKind::PUT, request).await
    }
    /// Queries current grant-authorized retained IDs without exposing ACK timing.
    pub async fn status(
        &self,
        id: [u8; 16],
        request: &requests::Status,
    ) -> Result<replies::StatusReply, ClientError> {
        if request.grant_id.is_zero() {
            return Err(ClientError::Authentication);
        }
        self.status_reply(id, request).await
    }
    pub(super) async fn status_reply(
        &self,
        id: [u8; 16],
        request: &requests::Status,
    ) -> Result<replies::StatusReply, ClientError> {
        let reply: replies::StatusReply = self.request(id, FrameKind::STATUS, request).await?;
        if reply.states.len() != request.ids.len() {
            return Err(self.unexpected_reply());
        }
        Ok(reply)
    }
    /// Requests a purpose-bound offer without changing the frozen admission body.
    /// The caller checks its endpoint signature and corrected-time lifetime before solving.
    pub async fn work_challenge(
        &self,
        id: [u8; 16],
        request: &requests::WorkChallenge,
    ) -> Result<replies::WorkChallengeReply, ClientError> {
        let reply: replies::WorkChallengeReply =
            self.request(id, FrameKind::WORK_CHALLENGE, request).await?;
        let offer = reply.offer.decode()?;
        if offer.purpose != request.purpose
            || offer.entry_id != request.entry_id
            || offer.subject != request.subject
            || offer.body_hash != request.body_hash
        {
            return Err(self.unexpected_reply());
        }
        Ok(reply)
    }
    /// Sends the fixed-class request copy with invitation or purpose-bound work admission.
    pub async fn request_put(
        &self,
        id: [u8; 16],
        request: &requests::RequestPut,
    ) -> Result<replies::PutReply, ClientError> {
        self.request(id, FrameKind::REQUEST_PUT, request).await
    }
}
