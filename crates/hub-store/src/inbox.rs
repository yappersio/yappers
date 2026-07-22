mod audit;
mod codec;
mod persistence;
mod repository;

pub use repository::{
    InboxProcessingClaim, InboxReceiveContext, InboxReceiveKind, InboxReceiveOutcome,
    InboxRepository, InboxStoreError, ReplaySnapshot,
};

pub(crate) use audit::{
    audit_first_packet_receipt, audit_inbox, audit_relationship_receipt_reference,
};
pub(crate) use repository::require_sender_authority_guard;

#[cfg(test)]
mod replay_tests;
