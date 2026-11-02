//! Bounded transport and durable receive seams; implementations own no polling loop.

use super::{FetchError, FetchLease};
use hub_core::{
    codec::CanonicalBytes,
    mailbox::{
        copy::Copy,
        frame_decode::DecodedMailboxFrame,
        ids::{CopyId, StoreId},
        inbox::AckEntry,
        ops::MailboxFrame,
        requests::AuthRole,
    },
};
use hub_net::{
    mailbox_probe::VerifiedStoreRoute,
    protocols::mailbox::{AuthenticatedReader, ClientError, ReceivedFrames},
};
use hub_store::mailbox::MailboxResult;
use std::future::Future;

/// A guarded response retaining receive-memory reservations during processing.
pub trait FetchReply: Send {
    /// Exact envelopes, including their independent unknown/malformed classifications.
    fn frames(&self) -> &[DecodedMailboxFrame];
    /// Complete received bytes, including fixed frame headers.
    fn wire_bytes(&self) -> usize;
}
impl FetchReply for ReceivedFrames {
    fn frames(&self) -> &[DecodedMailboxFrame] {
        self.frames()
    }
    fn wire_bytes(&self) -> usize {
        self.received_bytes()
    }
}

/// An already authenticated store path. Implementations reject a frame's declared
/// length before allocation when it exceeds the supplied remaining wire budget.
pub trait FetchTransport: Send + Sync {
    /// Guarded response type; test transports can retain synthetic decoded frames.
    type Reply: FetchReply;
    /// Pinned stable service identity, not a peer-provided route label.
    fn store_id(&self) -> StoreId;
    /// Rechecks local authority before every scheduled operation. A local disk
    /// failure remains typed and stops the opportunity; it is never a remote
    /// authentication refusal. Blocking implementations retain this lease.
    fn recheck(&self, _lease: FetchLease) -> impl Future<Output = Result<(), FetchError>> + Send {
        async { Ok(()) }
    }
    /// Exchanges one request within the explicit complete response allowance.
    fn exchange(
        &self,
        request: MailboxFrame,
        count: usize,
        wire_bytes: usize,
    ) -> impl Future<Output = Result<Self::Reply, ClientError>> + Send;
}

/// Current slot-authenticated connection matched to a verified signed route.
pub struct FetchEndpoint {
    store: StoreId,
    reader: AuthenticatedReader,
}
impl FetchEndpoint {
    /// Rejects a wrong role, expired route or mismatched authenticated endpoint.
    /// Dialing remains the shared client's responsibility, including relay privacy.
    pub fn new(
        route: &VerifiedStoreRoute,
        reader: AuthenticatedReader,
        now_ms: u64,
    ) -> Result<Self, FetchError> {
        if reader.role() != AuthRole::SLOT
            || reader.session().binding().remote_endpoint() != &route.endpoint()
            || now_ms < route.descriptor().issued_at
            || now_ms > route.descriptor().expires_at
        {
            return Err(FetchError::Identity);
        }
        Ok(Self {
            store: route.pin().store_id(),
            reader,
        })
    }
}
impl FetchTransport for FetchEndpoint {
    type Reply = ReceivedFrames;
    fn store_id(&self) -> StoreId {
        self.store
    }
    async fn exchange(
        &self,
        request: MailboxFrame,
        count: usize,
        wire_bytes: usize,
    ) -> Result<Self::Reply, ClientError> {
        self.reader
            .session()
            .exchange_bounded(request, count, wire_bytes)
            .await
    }
}

/// Results of a durable authenticated-identity lookup, never outer-ID inference.
pub struct ReceivePlan {
    /// Requested IDs still requiring a body; must be a distinct subset of the input.
    pub missing: Vec<CopyId>,
    /// Durable per-store ACK obligations, including known copies needing no Get.
    pub acknowledgements: Vec<CanonicalBytes<AckEntry, 99>>,
    /// False when local quarantine/history capacity requires leaving remote bits pending.
    pub can_get: bool,
}

/// Account-bound receive adapter. Disk/crypto work runs in bounded blocking jobs;
/// every such job retains its supplied lease until completion, even if its waiter
/// times out. No method fetches a governance closure within this phone opportunity.
pub trait FetchReceiver: Send {
    /// Suppresses a previously unsupported Pending operation until a higher
    /// format level. Other stores remain usable; this conveys no delivery state.
    fn store_unsupported(
        &mut self,
        store: StoreId,
        lease: FetchLease,
    ) -> impl Future<Output = MailboxResult<bool>> + Send;
    /// Looks up authenticated held IDs, queues their ACKs atomically and returns
    /// unknown IDs plus at most 64 durable ACK obligations for this store.
    /// IDs parked as unsupported at this FORMAT_LEVEL are omitted from missing
    /// without acquiring an ACK; later known entries still proceed.
    fn plan(
        &mut self,
        store: StoreId,
        ids: Vec<CopyId>,
        lease: FetchLease,
    ) -> impl Future<Output = MailboxResult<ReceivePlan>> + Send;
    /// Validates/decrypts one copy and commits its category-specific effects and
    /// ACK/receipt work atomically. Quarantine never creates a stored ACK.
    fn receive(
        &mut self,
        store: StoreId,
        copy: CanonicalBytes<Copy, 278762>,
        lease: FetchLease,
    ) -> impl Future<Output = MailboxResult<()>> + Send;
    /// Retains an unsupported exact response under the bounded evidence policy.
    /// Its claimed copy identity grants no permission or positive ACK.
    fn retain_unknown(
        &mut self,
        store: StoreId,
        copy: Option<CopyId>,
        frame: Vec<u8>,
        lease: FetchLease,
    ) -> impl Future<Output = MailboxResult<()>> + Send;
    /// Commits only the exact successfully acknowledged dispositions; lost responses
    /// leave durable work pending for an identical retry.
    fn acknowledged(
        &mut self,
        store: StoreId,
        entries: Vec<CanonicalBytes<AckEntry, 99>>,
        lease: FetchLease,
    ) -> impl Future<Output = MailboxResult<()>> + Send;
    /// Persists a scan hint without consuming any item. A new coordinator starts
    /// from zero so a restart revisits unresolved earlier entries.
    fn checkpoint(
        &mut self,
        store: StoreId,
        after_seq: u64,
        more: bool,
        lease: FetchLease,
    ) -> impl Future<Output = MailboxResult<()>> + Send;
}
