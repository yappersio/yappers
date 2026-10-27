//! Non-wire service objects; authenticated actors cannot be constructed by callers.

use hub_core::mailbox_next::ids::{AllocationId, SlotId, StoreId};

/// Bounded, non-consuming inbox scan result; continuation is a hint, not an ACK.
pub type PendingPage = hub_core::mailbox_next::replies::PendingReply;
/// Exact immutable encrypted body returned to an authorized reader.
pub type StoredBody = hub_core::mailbox_next::copy::Copy;
/// One bounded publication page and its complete signed head.
pub type RecordPage = hub_core::mailbox_next::replies::RecordGetReply;

/// Reconciliation markers from an authenticated control view; never a credential.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ControlDigest {
    /// Hash of the exact accepted root roster bytes.
    pub roster_hash: [u8; 32],
    /// Commitment to complete current and retired grant decisions.
    pub grant_digest: [u8; 32],
    /// Highest accepted root control revision.
    pub control_revision: u64,
}

impl From<&hub_core::mailbox_next::replies::AuthReply> for ControlDigest {
    fn from(reply: &hub_core::mailbox_next::replies::AuthReply) -> Self {
        Self {
            roster_hash: reply.roster_hash,
            grant_digest: reply.grant_digest,
            control_revision: reply.control_revision,
        }
    }
}

/// Persistent message-image identity, preserved across normal restarts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Incarnation(pub(crate) [u8; 16]);
impl Incarnation {
    /// Fixed public image identity returned by authenticated service replies.
    pub const fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

/// Transport-derived authenticated connection and request binding.
/// This is not deserialized from peer input; the transport supplies its TLS exporter.
#[derive(Clone)]
pub struct RequestContext {
    /// Exact 32-byte TLS exporter using the mailbox session label/context.
    pub exporter: [u8; 32],
    /// Nonzero request ID unique among active requests on this connection.
    pub request_id: [u8; 16],
    /// Authenticated transport identity of the remote writer/reader.
    pub remote_endpoint: [u8; 32],
}

/// Session-bound authenticated reader; every use still checks current control.
#[derive(Clone)]
pub struct Actor {
    pub(crate) store: StoreId,
    pub(crate) allocation: AllocationId,
    pub(crate) slot: Option<SlotId>,
    pub(crate) exporter: [u8; 32],
    pub(crate) remote_endpoint: [u8; 32],
}
impl Actor {
    /// Allocation namespace proved at authentication.
    pub const fn allocation(&self) -> AllocationId {
        self.allocation
    }
    /// Device slot, or absent for a seed recovery reader.
    pub const fn slot(&self) -> Option<SlotId> {
        self.slot
    }
}

/// Outcome released only after an Immediate transaction commit succeeded.
#[must_use]
pub struct StoreCommit<T> {
    pub(crate) value: T,
}
impl<T> StoreCommit<T> {
    /// Borrows the committed result without implying application delivery.
    pub const fn outcome(&self) -> &T {
        &self.value
    }
    /// Takes the durable result for the network adapter's response.
    pub fn into_outcome(self) -> T {
        self.value
    }
}
