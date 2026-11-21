//! Own-account history reception composes shared archive effects and ACKs (I03).
//! No application receipt or live-history cursor is manufactured for a carrier.

mod commit;
mod prepare;
mod replay;

use super::inbox_state::local::LocalReceiveWitness;
use hub_core::{
    ids::{AccountId, DeliveryId},
    mailbox::storage_types::client_receive::{ClientAckRow, ClientHeldIdentity},
};

/// Complete outside-writer preparation; only its consuming commit grants ACK work.
pub struct PreparedOwnHistory {
    local: LocalReceiveWitness,
    authority: Option<[u8; 32]>,
    held: ClientHeldIdentity,
    acks: Vec<ClientAckRow>,
    effect: Effect,
    peer: Option<AccountId>,
    replay: Option<super::parked::ParkedReplayWitness>,
}

enum Effect {
    History(Box<crate::message_archive::PreparedCopiedHistory>),
    /// The account's own Space read positions: no archive change; the application adopts them
    /// after the commit (owner decision 2026-11-21).
    SpaceReads(Box<hub_core::sibling_wake::SiblingWakeReads>),
    Park(crate::ParkedUnknown),
    NotAddressed,
}

impl PreparedOwnHistory {
    /// Caller must retain this target's delivery lock until the commit finishes.
    pub fn delete_target(&self) -> Option<DeliveryId> {
        match &self.effect {
            Effect::History(effect) => effect.delete_target(),
            _ => None,
        }
    }
}

/// Atomic durable result used only after the receive writer committed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnHistoryCommit {
    /// Authenticated own-history transport identity, separate from its semantic item.
    pub logical_id: DeliveryId,
    /// Conversation changed or parked by the carrier, absent when not addressed.
    pub peer: Option<AccountId>,
    /// An existing archive effect changed this device's history.
    pub changed: bool,
    /// An own pending send was cancelled by the shared copied-delete reducer.
    pub cancelled: Option<DeliveryId>,
    /// Exact encrypted carrier and portable proof remain durably parked without interpretation.
    pub parked: bool,
    /// A device missing from the signed target snapshot needs sibling catch-up.
    pub catchup_pending: bool,
    /// Note 33, S3: the mini app instance an applied update moved.
    pub app_update: Option<hub_core::webxdc::WebxdcInstanceId>,
    /// A sibling's read marker moved this conversation's: its notices here are dismissed.
    pub read: bool,
    /// A sibling's Space read positions, for the application to adopt.
    pub space_reads: Option<Box<hub_core::sibling_wake::SiblingWakeReads>>,
}

#[cfg(test)]
mod tests;
