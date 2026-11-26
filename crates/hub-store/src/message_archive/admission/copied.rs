//! Shared sibling-message preparation and one-writer effects (I03).
//! Both live history and own-history mailbox admission use this exact reducer.

#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::*;
use crate::{CopiedArchiveMessage, MessageArchiveRepository, PacketActivityRecord};
use hub_core::wire::{ActivityDirection, ContentType};

use super::super::model::ArchivedMessageOrigin;

/// Closed local encryption and identity validation prepared before taking a writer.
pub(crate) struct PreparedCopiedMessage {
    record: PreparedMessageArchiveInsert,
    activity: Option<PacketActivityRecord>,
}

/// Validates and seals a copied message using the existing archive rules.
pub(crate) fn prepare_copied_message(
    store: &Store,
    device: &DeviceKeyBundle,
    account: AccountId,
    copied: CopiedArchiveMessage<'_>,
    admitted_at_ms: u64,
    origin: ArchivedMessageOrigin,
    entropy: &mut impl EntropySource,
) -> Result<PreparedCopiedMessage, MessageArchiveStoreError> {
    if copied.created_at_ms == 0
        || admitted_at_ms == 0
        || copied.delivery_id.as_bytes().iter().all(|byte| *byte == 0)
        || copied.packet_id.as_bytes().iter().all(|byte| *byte == 0)
    {
        return Err(MessageArchiveStoreError::InvalidEnvelope);
    }
    validate_conversation(account, copied.peer_account_id)?;
    let author = match copied.direction {
        LocalMessageDirection::Outgoing => account,
        LocalMessageDirection::Incoming => copied.peer_account_id,
    };
    let body = archive_body(copied.content_type, copied.delivery_id, author, copied.body)?;
    let identity = ArchiveIdentity {
        peer_account_id: copied.peer_account_id,
        direction: copied.direction,
        delivery_id: copied.delivery_id,
        packet_id: copied.packet_id,
        created_at_ms: copied.created_at_ms,
    };
    let record = prepare_validated_record(
        store,
        device,
        account,
        identity,
        &body,
        admitted_at_ms,
        true,
        origin,
        entropy,
    )?;
    let activity = PacketActivityRecord {
        account_id: account,
        direction: match copied.direction {
            LocalMessageDirection::Outgoing => ActivityDirection::SENT,
            LocalMessageDirection::Incoming => ActivityDirection::RECEIVED,
        },
        author_device_id: copied.sibling_device_id,
        author_device_generation: copied.sibling_device_generation,
        peer_account: copied.peer_account_id,
        delivery_id: copied.delivery_id,
        packet_id: copied.packet_id,
        delivery_revision: 0,
        packet_kind: PacketKind::GENERIC,
        content_type: ContentType::new(copied.content_type.to_owned())
            .map_err(|_| MessageArchiveStoreError::InvalidEnvelope)?,
        byte_count: u64::try_from(copied.body.len())
            .map_err(|_| MessageArchiveStoreError::InvalidEnvelope)?,
        created_at_ms: copied.created_at_ms,
    };
    Ok(PreparedCopiedMessage {
        record,
        // #182: a friend copy never adds a packet-activity row.
        activity: (!origin.is_friend_copy()).then_some(activity),
    })
}

/// [`prepare_copied_message`] against `write`, for a batch whose earlier rows are not committed
/// yet: the sequence and usage counters come from the transaction.
#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare_copied_message_in_write(
    store: &Store,
    write: &redb::WriteTransaction,
    device: &DeviceKeyBundle,
    account: AccountId,
    copied: CopiedArchiveMessage<'_>,
    admitted_at_ms: u64,
    origin: ArchivedMessageOrigin,
    entropy: &mut impl EntropySource,
) -> Result<PreparedCopiedMessage, MessageArchiveStoreError> {
    if copied.created_at_ms == 0
        || admitted_at_ms == 0
        || copied.delivery_id.as_bytes().iter().all(|byte| *byte == 0)
        || copied.packet_id.as_bytes().iter().all(|byte| *byte == 0)
    {
        return Err(MessageArchiveStoreError::InvalidEnvelope);
    }
    validate_conversation(account, copied.peer_account_id)?;
    let author = match copied.direction {
        LocalMessageDirection::Outgoing => account,
        LocalMessageDirection::Incoming => copied.peer_account_id,
    };
    let body = archive_body(copied.content_type, copied.delivery_id, author, copied.body)?;
    let identity = ArchiveIdentity {
        peer_account_id: copied.peer_account_id,
        direction: copied.direction,
        delivery_id: copied.delivery_id,
        packet_id: copied.packet_id,
        created_at_ms: copied.created_at_ms,
    };
    let record = prepare_validated_record_in_write(
        store,
        write,
        device,
        account,
        identity,
        &body,
        admitted_at_ms,
        true,
        origin,
        entropy,
    )?;
    let activity = PacketActivityRecord {
        account_id: account,
        direction: match copied.direction {
            LocalMessageDirection::Outgoing => ActivityDirection::SENT,
            LocalMessageDirection::Incoming => ActivityDirection::RECEIVED,
        },
        author_device_id: copied.sibling_device_id,
        author_device_generation: copied.sibling_device_generation,
        peer_account: copied.peer_account_id,
        delivery_id: copied.delivery_id,
        packet_id: copied.packet_id,
        delivery_revision: 0,
        packet_kind: PacketKind::GENERIC,
        content_type: ContentType::new(copied.content_type.to_owned())
            .map_err(|_| MessageArchiveStoreError::InvalidEnvelope)?,
        byte_count: u64::try_from(copied.body.len())
            .map_err(|_| MessageArchiveStoreError::InvalidEnvelope)?,
        created_at_ms: copied.created_at_ms,
    };
    Ok(PreparedCopiedMessage {
        record,
        // #182: a friend copy never adds a packet-activity row.
        activity: (!origin.is_friend_copy()).then_some(activity),
    })
}

/// Applies archive identity/body dedup, pending effects and activity in one writer.
pub(crate) fn apply_copied_message_in_write(
    write: &redb::WriteTransaction,
    prepared: &PreparedCopiedMessage,
) -> Result<MessageArchiveInsertOutcome, MessageArchiveStoreError> {
    let outcome = apply_prepared_in_write(write, &prepared.record, true)?;
    if matches!(outcome, MessageArchiveInsertOutcome::Inserted { .. })
        && let Some(activity) = &prepared.activity
    {
        crate::local_packet_activity::insert_in_write(write, activity)?;
    }
    Ok(outcome)
}

impl MessageArchiveRepository<'_> {
    /// Admits an authenticated sibling's exact message using the shared prepared
    /// effect. Concurrent local allocation is retried without changing its identity.
    pub fn admit_copied(
        &self,
        device: &DeviceKeyBundle,
        account: AccountId,
        copied: CopiedArchiveMessage<'_>,
        admitted_at_ms: u64,
        entropy: &mut impl EntropySource,
    ) -> Result<MessageArchiveInsertOutcome, MessageArchiveStoreError> {
        self.admit_copied_message(
            device,
            account,
            copied,
            admitted_at_ms,
            ArchivedMessageOrigin::Delivered,
            entropy,
        )
    }

    /// #182: admits one entry of a friend's shared page. A held delivery always wins, a held
    /// friend copy is replaced only by an authoritative copy, and no activity row is written.
    pub fn admit_friend_copy(
        &self,
        device: &DeviceKeyBundle,
        account: AccountId,
        copied: CopiedArchiveMessage<'_>,
        admitted_at_ms: u64,
        entropy: &mut impl EntropySource,
    ) -> Result<MessageArchiveInsertOutcome, MessageArchiveStoreError> {
        self.admit_copied_message(
            device,
            account,
            copied,
            admitted_at_ms,
            ArchivedMessageOrigin::FriendCopy,
            entropy,
        )
    }

    fn admit_copied_message(
        &self,
        device: &DeviceKeyBundle,
        account: AccountId,
        copied: CopiedArchiveMessage<'_>,
        admitted_at_ms: u64,
        origin: ArchivedMessageOrigin,
        entropy: &mut impl EntropySource,
    ) -> Result<MessageArchiveInsertOutcome, MessageArchiveStoreError> {
        for attempt in 0..MAX_COPIED_PREPARED_ATTEMPTS {
            let prepared = prepare_copied_message(
                self.store,
                device,
                account,
                copied,
                admitted_at_ms,
                origin,
                entropy,
            )?;
            let write = crate::durable_write(&self.store.database())?;
            let outcome = match apply_copied_message_in_write(&write, &prepared) {
                Err(MessageArchiveStoreError::PreparedStateChanged)
                    if attempt + 1 < MAX_COPIED_PREPARED_ATTEMPTS =>
                {
                    drop(write);
                    continue;
                }
                result => result?,
            };
            write.commit()?;
            return Ok(outcome);
        }
        Err(MessageArchiveStoreError::PreparedStateChanged)
    }
}
