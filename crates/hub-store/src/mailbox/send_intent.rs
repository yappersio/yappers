//! Durable compact intents and immutable network material in the application DB.
//! I02/I03: materialization never changes history, and retries regenerate only the outer seal.
use super::{MailboxError, MailboxPool, MailboxRepository, MailboxResult, schema};
use hub_core::{
    codec::{CanonicalBody, CanonicalBytes, decode_canonical_body, encode_canonical_body},
    ids::{AccountId, DeliveryId, DeviceId},
    mailbox::{
        copy::{Copy, Inner, InnerKind},
        ids::StoreId,
        storage_types::client_send::{
            ClientSendDestination, ClientSendRow, ClientSendTarget, ClientSendUsage,
            DeliveryProgress, SendPhase,
        },
        ticket::StoreTicket,
    },
};
use redb::{ReadableDatabase, ReadableTable};

mod artifact;
mod authoring;
mod availability;
mod compact;
mod epochs;
mod evidence;
mod frozen;
mod lifecycle;
mod live_receipt;
pub(crate) use live_receipt::{LiveSignal, apply_live_receipt_in_write};
mod material;
mod observation;
mod own_authoring;
mod own_pending;
mod own_prepare;
pub use observation::SendObservation;
pub use own_authoring::{ComposedOwnCarrier, OwnHistoryAuthor, OwnHistoryComposer};
pub(crate) use own_authoring::{
    stage_entry_in_write as stage_own_history_entry_in_write, stage_own_history_in_write,
};
mod persistence;
mod providers;
mod queries;
mod retirement;
mod variant_evidence;
pub use authoring::{AuthoredPacket, AuthoredRelationshipPacket};
pub use availability::SendAvailability;
pub(crate) use availability::{mark_unavailable, prune_outbox_in_write};
pub use compact::{CompactSend, PacketSendOptions};
pub(crate) use compact::{insert_compact_send_in_write, prepare_send_in_write};
pub use epochs::PreparedEpochVariant;
pub(crate) use evidence::apply_send_evidence_in_write;
pub use evidence::{SendEvidence, next_send_due, reduce_evidence};
pub(crate) use frozen::freeze_send_in_write;
pub use frozen::{FrozenSend, materialize_send};
pub(crate) use lifecycle::refresh_revision_in_write;
pub(crate) use lifecycle::{cancel_follow_up_in_write, cancel_revision_in_write};
pub(crate) use persistence::transition_send_in_write;
pub use queries::{SendPage, SendScanIssue, SendScanIssueKind, due_send_cursor};
pub use retirement::{
    MAX_UNFROZEN_AGE_MS, SendRetirementCursor, SendRetirementPage, carrier_needs_renewal,
    send_deadline,
};
pub use variant_evidence::{VariantEvidence, reduce_variant_evidence};

/// Staged packets and complete frozen Inner share one pool; no P/S ciphertext spool.
///
/// bound: live -- work in flight; freed when it is sent or settles.
pub const MAX_SEND_FROZEN_BYTES: u64 = 64 * 1024 * 1024;
/// Maximum simultaneously materialized network intents.
///
/// bound: live -- work in flight; freed when it is sent or settles.
pub const MAX_SEND_FROZEN_ITEMS: u32 = 4096;
/// Separately bounded compact metadata and ordered indexes.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_SEND_METADATA_BYTES: u64 = 16 * 1024 * 1024;
/// Every query/maintenance turn returns at most this many compact rows.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_SEND_PAGE: usize = 64;
/// Maximum encoded index/metadata bytes admitted to one bounded scan.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_SEND_SCAN_BYTES: usize = 1024 * 1024;
/// Committed copies are rechecked every six hours only while hard work is open.
pub const STATUS_RECHECK_MS: u64 = 6 * 60 * 60 * 1000;
const KEY_BYTES: usize = 54;
// Metadata key, due/created indexes and the tagged retirement index.
const INDEX_BYTES: u32 = 54 + 2 * (8 + 54 + 54) + (1 + 8 + 54 + 54);
const EVIDENCE_RESERVE: u32 = 256;

/// Local durable identity; own-history uses a transport ID distinct from semantic history.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct SendKey {
    /// Account owning this application's send work.
    pub account: AccountId,
    /// Immutable packet/carrier/receipt identity.
    pub logical_id: DeliveryId,
    /// Immutable artifact revision.
    pub revision: u32,
    /// Kind separates packets, receipt batches and own-history carriers.
    pub kind: InnerKind,
}
impl SendKey {
    /// Fixed big-endian index encoding, independent of canonical row serialization.
    pub fn encode(self) -> [u8; KEY_BYTES] {
        let mut key = [0; KEY_BYTES];
        for (to, from) in key.iter_mut().zip(
            self.account
                .as_bytes()
                .iter()
                .copied()
                .chain(self.logical_id.as_bytes().iter().copied())
                .chain(self.revision.to_be_bytes())
                .chain(self.kind.code().to_be_bytes()),
        ) {
            *to = from;
        }
        key
    }
    /// Identity retained in a decoded canonical row.
    pub const fn of(row: &ClientSendRow) -> Self {
        Self {
            account: row.account,
            logical_id: row.logical_id,
            revision: row.revision,
            kind: row.kind,
        }
    }
}
/// Exact compact state and optional materialized Inner; never an outer-ciphertext spool.
pub struct SendIntent {
    /// Current evidence and immutable preparation snapshot.
    pub row: ClientSendRow,
    /// Exact canonical frozen Inner, absent before materialization or after transport retirement.
    pub inner: Option<Vec<u8>>,
    /// Exact own-history, receipt or ticket-control artifact; replaced atomically by full Inner.
    pub artifact: Option<Vec<u8>>,
}
impl MailboxRepository<'_> {
    /// Loads one current intent without changing its retry deadline or frozen bytes.
    pub fn load_send(&self, key: SendKey) -> MailboxResult<Option<SendIntent>> {
        let read = self.store.database().begin_read()?;
        let Some(value) = read
            .open_table(schema::MAILBOX_SEND_META)?
            .get(key.encode().as_slice())?
            .map(|v| v.value().to_vec())
        else {
            return Ok(None);
        };
        let row: ClientSendRow = persistence::decode(&value)?;
        if SendKey::of(&row) != key {
            return Err(MailboxError::Integrity("send key mismatch"));
        }
        let inner = read
            .open_table(schema::MAILBOX_SEND_INNER)?
            .get(key.encode().as_slice())?
            .map(|v| v.value().to_vec());
        if let Some(bytes) = &inner
            && row.inner_hash != Some(*blake3::hash(bytes).as_bytes())
        {
            return Err(MailboxError::Integrity("frozen inner digest mismatch"));
        }
        let artifact = read
            .open_table(schema::MAILBOX_SEND_ARTIFACT)?
            .get(key.encode().as_slice())?
            .map(|value| value.value().to_vec());
        if let Some(bytes) = &artifact {
            if inner.is_some() || row.inner_hash.is_some() {
                return Err(MailboxError::Integrity("staged artifact mismatch"));
            }
            material::validate_staged(&row, bytes).map_err(|error| match error {
                MailboxError::ImmutableConflict => {
                    MailboxError::Integrity("staged artifact mismatch")
                }
                MailboxError::Canonical(hub_core::codec::CanonicalWireError::Unknown(part)) => {
                    MailboxError::Unsupported(part)
                }
                error => error,
            })?;
        }
        Ok(Some(SendIntent {
            row,
            inner,
            artifact,
        }))
    }
    /// Commits a reducer transition with exact generation and immutable-input checks.
    pub fn transition_send(
        &self,
        key: SendKey,
        expected: u64,
        row: &ClientSendRow,
    ) -> MailboxResult<ClientSendRow> {
        let write = crate::durable_write(&self.store.database())?;
        let row = transition_send_in_write(&write, key, expected, row)?;
        write.commit()?;
        Ok(row)
    }
    /// Applies a device observation or a serialized current-copy observation.
    /// Network callbacks that may race an epoch change must use `apply_copy_evidence`.
    pub fn apply_send_evidence(
        &self,
        key: SendKey,
        evidence: SendEvidence,
    ) -> MailboxResult<ClientSendRow> {
        let write = crate::durable_write(&self.store.database())?;
        let row = apply_send_evidence_in_write(&write, key, evidence)?;
        write.commit()?;
        Ok(row)
    }
    /// Releases only frozen network bytes after every hard and soft obligation is terminal.
    /// Compact positive progress remains available for late valid receipts and the history UI.
    pub fn release_send_inner(&self, key: SendKey) -> MailboxResult<bool> {
        let write = crate::durable_write(&self.store.database())?;
        let row = persistence::load(&write, key)?;
        if !retirement::can_release(&row)? {
            return Err(MailboxError::InvalidInput("send work is still open"));
        }
        let removed = material::release(&write, key)?;
        write.commit()?;
        Ok(removed)
    }
}
#[cfg(test)]
pub(crate) mod tests;
