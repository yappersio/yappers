use std::borrow::Cow;

// Re-preparation releases the writer; concurrent archive allocation cannot turn
// an otherwise idempotent copied message into a one-shot session failure.
pub(super) const MAX_COPIED_PREPARED_ATTEMPTS: usize = 8;

use hub_core::{
    codec::decode_canonical_body,
    direct_message::{
        DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE, DIRECT_MESSAGE_DELETE_CONTENT_TYPE,
        DIRECT_MESSAGE_EDIT_CONTENT_TYPE, DIRECT_MESSAGE_REACTION_CONTENT_TYPE,
        DIRECT_MESSAGE_REPLY_CONTENT_TYPE, DirectMessageAttachments, DirectMessageDelete,
        DirectMessageEdit, DirectMessageReaction, DirectMessageReply,
    },
    ids::{AccountId, DeliveryId, PacketId},
    packet::PacketEnvelope,
    wire::{ActivityDirection, ContentType, PacketKind, PayloadClass},
};
use hub_crypto::{
    DeviceKeyBundle, EntropySource, LocalMessageBinding, LocalMessageDirection,
    MAX_LOCAL_MESSAGE_BYTES, SealedLocalMessage, open_local_message, open_local_message_body,
    seal_local_message, seal_local_message_body,
};
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, StoreError, schema};

use super::{
    attachments::insert_attachment_rows_in_write,
    changes::{
        ChangeOutcome, DeleteChange, EditChange, PreparedEdit, apply_delete_in_write,
        apply_edit_in_write, prepare_edit, settle_pending_in_write, write_overlay_in_write,
    },
    codec::{decode_record, encode_record},
    history::{LogSubject, append_log_in_write},
    keys::{
        conversation_index_key, conversation_key, decode_sequence, delivery_index_key, record_key,
        timeline_key, validate_conversation,
    },
    model::{
        ArchivedAttachmentRef, ArchivedMessage, ArchivedMessageBody, CopiedArchiveMessage,
        GlobalUsage, MESSAGE_ARCHIVE_CONTENT_TYPE, MessageArchiveInsertOutcome,
        MessageArchiveRepository, MessageArchiveStoreError, PreparedMessageArchiveInsert,
        PreparedRecord,
    },
    usage::{
        durable_write, load_conversation_usage_in_write, load_global_usage_in_read,
        load_global_usage_in_write, persist_conversation_usage, persist_global_usage,
    },
};

/// Who an archived DM is: the conversation, which way it went, and the delivery, packet and
/// creation time it was sent under. Admission is idempotent for the same identity and body.
#[derive(Clone, Copy)]
struct ArchiveIdentity {
    peer_account_id: AccountId,
    direction: LocalMessageDirection,
    delivery_id: DeliveryId,
    packet_id: PacketId,
    created_at_ms: u64,
}

impl ArchiveIdentity {
    fn of_envelope(
        peer_account_id: AccountId,
        direction: LocalMessageDirection,
        envelope: &PacketEnvelope,
    ) -> Self {
        Self {
            peer_account_id,
            direction,
            delivery_id: envelope.delivery_id,
            packet_id: envelope.packet_id,
            created_at_ms: envelope.created_at_ms,
        }
    }
}

impl MessageArchiveRepository<'_> {
    /// Admits a DM a sibling device of `account_id` holds (P-MULTI-DEVICE-DM, D2): its body is
    /// validated as packet admission validates one, then sealed with this device's own key under
    /// the identity it has on the sibling, which the record keeps. An outgoing DM another device
    /// of the account sent admits here although this device did not author it; packet admission
    /// keeps refusing that. The same identity and body again is
    /// [`MessageArchiveInsertOutcome::AlreadyPresent`]; anything else under the delivery is
    /// [`MessageArchiveStoreError::DeliveryConflict`]. Like every admission it keeps the DM. A
    /// new copy is also packet activity sent or received on the sibling (P-ACCOUNT-LOG D2).
    pub fn admit_copied(
        &self,
        device: &DeviceKeyBundle,
        account_id: AccountId,
        copied: CopiedArchiveMessage<'_>,
        admitted_at_ms: u64,
        entropy: &mut impl EntropySource,
    ) -> Result<MessageArchiveInsertOutcome, MessageArchiveStoreError> {
        if copied.created_at_ms == 0
            || admitted_at_ms == 0
            || copied.delivery_id.as_bytes().iter().all(|byte| *byte == 0)
            || copied.packet_id.as_bytes().iter().all(|byte| *byte == 0)
        {
            return Err(MessageArchiveStoreError::InvalidEnvelope);
        }
        validate_conversation(account_id, copied.peer_account_id)?;
        let body = archive_body(copied.content_type, copied.delivery_id, copied.body)?;
        let identity = ArchiveIdentity {
            peer_account_id: copied.peer_account_id,
            direction: copied.direction,
            delivery_id: copied.delivery_id,
            packet_id: copied.packet_id,
            created_at_ms: copied.created_at_ms,
        };
        for attempt in 0..MAX_COPIED_PREPARED_ATTEMPTS {
            let prepared = prepare_validated_record(
                self.store,
                device,
                account_id,
                identity,
                &body,
                admitted_at_ms,
                true,
                entropy,
            )?;
            let mut write = self
                .store
                .database()
                .begin_write()
                .map_err(StoreError::from)?;
            durable_write(&mut write)?;
            let outcome = match apply_prepared_in_write(&write, &prepared, true) {
                Err(MessageArchiveStoreError::PreparedStateChanged)
                    if attempt + 1 < MAX_COPIED_PREPARED_ATTEMPTS =>
                {
                    drop(write);
                    continue;
                }
                result => result?,
            };
            if matches!(outcome, MessageArchiveInsertOutcome::Inserted { .. }) {
                crate::local_packet_activity::insert_in_write(
                    &write,
                    &copied_activity(account_id, &copied)?,
                )?;
            }
            write.commit().map_err(StoreError::from)?;
            return Ok(outcome);
        }
        Err(MessageArchiveStoreError::PreparedStateChanged)
    }
}

/// The packet-activity row of a DM copied from `copied`'s sibling, which sent or received it.
fn copied_activity(
    account_id: AccountId,
    copied: &CopiedArchiveMessage<'_>,
) -> Result<crate::PacketActivityRecord, MessageArchiveStoreError> {
    Ok(crate::PacketActivityRecord {
        account_id,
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
    })
}

/// What one DM packet does to the archive, prepared outside the write: archives a message, or
/// edits or deletes one (P-MULTI-DEVICE-DM, D4).
pub(crate) enum PreparedDirectMessage {
    Reaction(super::reactions::PreparedReaction),
    Message(PreparedMessageArchiveInsert),
    Edit(PreparedEdit),
    Delete(DeleteChange),
}

impl PreparedDirectMessage {
    /// The history log subject whose row the change appends: the DM, its edit, its delete or
    /// the reaction.
    pub(super) fn log_subject(&self) -> Result<LogSubject, MessageArchiveStoreError> {
        match self {
            Self::Reaction(row) => row.log_subject(),
            Self::Message(prepared) => {
                let message = prepared
                    .existing_record()
                    .map(|(message, _)| message)
                    .or_else(|| prepared.insert_record().map(|record| record.message))
                    .ok_or(MessageArchiveStoreError::PreparedStateChanged)?;
                Ok(LogSubject::Message {
                    account_id: message.account_id,
                    peer_account_id: message.peer_account_id,
                    delivery_id: message.delivery_id,
                })
            }
            Self::Edit(prepared) => Ok(prepared.log_subject()),
            Self::Delete(change) => Ok(LogSubject::Delete {
                account_id: change.account_id,
                peer_account_id: change.peer_account_id,
                target: change.target,
            }),
        }
    }
}

/// Validates `envelope` as packet admission does and prepares what its `plaintext` does to the
/// archive: an edit is sealed here, a message as [`prepare_insert`] seals it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare_direct_message(
    store: &Store,
    device: &DeviceKeyBundle,
    account_id: AccountId,
    direction: LocalMessageDirection,
    envelope: &PacketEnvelope,
    plaintext: &[u8],
    admitted_at_ms: u64,
    entropy: &mut impl EntropySource,
) -> Result<PreparedDirectMessage, MessageArchiveStoreError> {
    let content_type = envelope.content_type.as_str();
    if content_type != DIRECT_MESSAGE_EDIT_CONTENT_TYPE
        && content_type != DIRECT_MESSAGE_DELETE_CONTENT_TYPE
        && content_type != DIRECT_MESSAGE_REACTION_CONTENT_TYPE
    {
        return prepare_insert(
            store,
            device,
            account_id,
            direction,
            envelope,
            plaintext,
            admitted_at_ms,
            entropy,
        )
        .map(PreparedDirectMessage::Message);
    }
    let peer_account_id =
        validate_envelope(device, account_id, direction, envelope, admitted_at_ms)?;
    let author_account_id = match direction {
        LocalMessageDirection::Outgoing => account_id,
        LocalMessageDirection::Incoming => peer_account_id,
    };
    if content_type == DIRECT_MESSAGE_REACTION_CONTENT_TYPE {
        let body = decode_canonical_body::<DirectMessageReaction>(plaintext)
            .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?;
        return super::reactions::prepare_reaction(
            store,
            device,
            super::reactions::ReactionChange {
                account: account_id,
                peer: peer_account_id,
                reactor: author_account_id,
                delivery: envelope.delivery_id,
                reacted_at_ms: envelope.created_at_ms,
                body: &body,
            },
            admitted_at_ms,
            entropy,
        )
        .map(PreparedDirectMessage::Reaction);
    }
    if content_type == DIRECT_MESSAGE_EDIT_CONTENT_TYPE {
        let edit = decode_canonical_body::<DirectMessageEdit>(plaintext)
            .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?;
        let change = EditChange {
            author_account_id,
            peer_account_id,
            target: edit.target,
            edit_delivery_id: envelope.delivery_id,
            edit_packet_id: envelope.packet_id,
            edited_at_ms: envelope.created_at_ms,
            text: edit.text.as_str(),
        };
        return prepare_edit(device, account_id, change, admitted_at_ms, entropy)
            .map(PreparedDirectMessage::Edit);
    }
    let delete = decode_canonical_body::<DirectMessageDelete>(plaintext)
        .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?;
    if delete.target == envelope.delivery_id {
        return Err(MessageArchiveStoreError::InvalidPlaintext);
    }
    Ok(PreparedDirectMessage::Delete(DeleteChange {
        account_id,
        author_account_id,
        peer_account_id,
        target: delete.target,
        delete_delivery_id: envelope.delivery_id,
        deleted_at_ms: envelope.created_at_ms,
        admitted_at_ms,
    }))
}

/// Writes a prepared DM packet: a message is archived (or kept out by its delete), an edit or
/// delete applied or left waiting for its DM. A message counts as applied.
pub(crate) fn apply_prepared_direct_message_in_write(
    write: &redb::WriteTransaction,
    prepared: &PreparedDirectMessage,
) -> Result<ChangeOutcome, MessageArchiveStoreError> {
    match prepared {
        PreparedDirectMessage::Reaction(row) => {
            super::reactions::apply_packet_reaction_in_write(write, row)
        }
        PreparedDirectMessage::Message(prepared) => {
            Ok(match apply_prepared_in_write_default(write, prepared)? {
                MessageArchiveInsertOutcome::Deleted => ChangeOutcome::Dropped,
                MessageArchiveInsertOutcome::Inserted { .. }
                | MessageArchiveInsertOutcome::AlreadyPresent { .. } => ChangeOutcome::Applied,
            })
        }
        PreparedDirectMessage::Edit(prepared) => apply_edit_in_write(write, prepared),
        PreparedDirectMessage::Delete(change) => apply_delete_in_write(write, change),
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare_insert(
    store: &Store,
    device: &DeviceKeyBundle,
    account_id: AccountId,
    direction: LocalMessageDirection,
    envelope: &PacketEnvelope,
    plaintext: &[u8],
    admitted_at_ms: u64,
    entropy: &mut impl EntropySource,
) -> Result<PreparedMessageArchiveInsert, MessageArchiveStoreError> {
    let (peer_account_id, body) = validate_admission(
        device,
        account_id,
        direction,
        envelope,
        plaintext,
        admitted_at_ms,
    )?;
    let identity = ArchiveIdentity::of_envelope(peer_account_id, direction, envelope);
    prepare_validated_record(
        store,
        device,
        account_id,
        identity,
        &body,
        admitted_at_ms,
        direction != LocalMessageDirection::Outgoing,
        entropy,
    )
}

fn prepare_validated_record(
    store: &Store,
    device: &DeviceKeyBundle,
    account_id: AccountId,
    identity: ArchiveIdentity,
    body: &ArchiveBody<'_>,
    admitted_at_ms: u64,
    apply_clear: bool,
    entropy: &mut impl EntropySource,
) -> Result<PreparedMessageArchiveInsert, MessageArchiveStoreError> {
    let global = {
        let read = store.database().begin_read().map_err(StoreError::from)?;
        let existing = existing_record(
            &read
                .open_table(schema::MESSAGE_ARCHIVE_DELIVERIES)
                .map_err(StoreError::from)?,
            &read
                .open_table(schema::MESSAGE_ARCHIVE_RECORDS)
                .map_err(StoreError::from)?,
            account_id,
            identity.delivery_id,
        )?;
        if let Some((existing, encoded)) = existing {
            require_same_message(device, identity, &body, &existing)?;
            let pending =
                super::reactions::prepare_pending_reactions(store, device, &existing, false)?;
            return PreparedMessageArchiveInsert::existing(existing, encoded)
                .with_pending_reactions(pending);
        }
        load_global_usage_in_read(&read)?
    };
    let (message, encoded) = seal_new_record(
        device,
        account_id,
        identity,
        &body,
        global,
        admitted_at_ms,
        entropy,
    )?;
    let pending =
        super::reactions::prepare_pending_reactions(store, device, &message, apply_clear)?;
    PreparedMessageArchiveInsert::insert(global, message, encoded, body.attachments.clone())
        .with_pending_reactions(pending)
}

/// Writes a prepared admission: every DM is kept (R-STORE-1), so this is a fixed number of
/// point writes and never scans the archive. The usage counters only count. A DM its author
/// deleted is kept out ([`MessageArchiveInsertOutcome::Deleted`]), and the newest edit that
/// waited for it is applied with it (P-MULTI-DEVICE-DM, D4).
pub(crate) fn apply_prepared_in_write_default(
    write: &redb::WriteTransaction,
    prepared: &PreparedMessageArchiveInsert,
) -> Result<MessageArchiveInsertOutcome, MessageArchiveStoreError> {
    apply_prepared_in_write(write, prepared, false)
}

fn apply_prepared_in_write(
    write: &redb::WriteTransaction,
    prepared: &PreparedMessageArchiveInsert,
    copied: bool,
) -> Result<MessageArchiveInsertOutcome, MessageArchiveStoreError> {
    if !prepared.is_valid() {
        return Err(MessageArchiveStoreError::PreparedStateChanged);
    }
    if let Some(plan) = prepared.pending_reactions() {
        plan.validate_suppression_in_write(write)?;
    }
    if let Some((message, encoded)) = prepared.existing_record() {
        let outcome = apply_prepared_existing_in_write(write, message, encoded)?;
        if let Some(plan) = prepared
            .pending_reactions()
            .filter(|plan| plan.is_suppressed())
        {
            plan.suppress_in_write(write, message)?;
            return Ok(MessageArchiveInsertOutcome::Deleted);
        }
        if let Some(plan) = prepared.pending_reactions() {
            plan.apply_in_write(write)?;
        }
        return Ok(outcome);
    }
    let Some(PreparedRecord {
        expected_global,
        message,
        encoded,
        attachments,
    }) = prepared.insert_record()
    else {
        return Err(MessageArchiveStoreError::PreparedStateChanged);
    };
    if let Some(plan) = prepared
        .pending_reactions()
        .filter(|plan| plan.is_suppressed())
    {
        plan.suppress_in_write(write, message)?;
        return Ok(MessageArchiveInsertOutcome::Deleted);
    }
    let encoded_bytes = u64::try_from(encoded.len())
        .map_err(|_| MessageArchiveStoreError::Corrupt("archive record size overflow"))?;
    let mut global = load_global_usage_in_write(write)?;
    if global != expected_global || message.archive_seq != global.next_seq {
        return Err(MessageArchiveStoreError::PreparedStateChanged);
    }
    if message.direction == LocalMessageDirection::Incoming {
        // PM-16: a DM the peer wrote while this account blocked it is never shown, however it
        // came -- a sibling's copy included -- and a sibling's delete of one the peer wrote
        // before, written during the block, was the peer's and keeps nothing out.
        if crate::account_blocks::sent_while_blocked_in_write(
            write,
            message.account_id,
            message.peer_account_id,
            message.created_at_ms,
        )? {
            super::changes::discard_pending_in_write(
                write,
                message.account_id,
                message.peer_account_id,
                message.delivery_id,
            )?;
            return Ok(MessageArchiveInsertOutcome::Deleted);
        }
        super::sibling_changes::drop_blocked_copied_delete_in_write(
            write,
            message.account_id,
            message.peer_account_id,
            message.delivery_id,
        )?;
    }
    if super::sibling_changes::suppressed_in_write(
        write,
        message.account_id,
        message.peer_account_id,
        message.delivery_id,
        message.created_at_ms,
        message.admitted_at_ms,
        copied || message.direction != LocalMessageDirection::Outgoing,
    )? {
        super::changes::discard_pending_in_write(
            write,
            message.account_id,
            message.peer_account_id,
            message.delivery_id,
        )?;
        return Ok(MessageArchiveInsertOutcome::Deleted);
    }
    if let Some(plan) = prepared.pending_reactions() {
        plan.validate_in_write(write)?;
    }
    let settled = settle_pending_in_write(write, message)?;
    if settled.deleted {
        return Ok(MessageArchiveInsertOutcome::Deleted);
    }
    let next_seq = message
        .archive_seq
        .checked_add(1)
        .ok_or(MessageArchiveStoreError::SequenceExhausted)?;
    let conversation = conversation_key(message.account_id, message.peer_account_id);
    let mut conversation_usage = load_conversation_usage_in_write(write, conversation)?;
    write
        .open_table(schema::MESSAGE_ARCHIVE_RECORDS)
        .map_err(StoreError::from)?
        .insert(
            record_key(message.account_id, message.archive_seq).as_slice(),
            encoded,
        )
        .map_err(StoreError::from)?;
    write
        .open_table(schema::MESSAGE_ARCHIVE_CONVERSATIONS)
        .map_err(StoreError::from)?
        .insert(
            conversation_index_key(
                message.account_id,
                message.peer_account_id,
                message.archive_seq,
            )
            .as_slice(),
            message.delivery_id.as_bytes().as_slice(),
        )
        .map_err(StoreError::from)?;
    write
        .open_table(schema::MESSAGE_ARCHIVE_DELIVERIES)
        .map_err(StoreError::from)?
        .insert(
            delivery_index_key(message.account_id, message.delivery_id).as_slice(),
            message.archive_seq.to_be_bytes().as_slice(),
        )
        .map_err(StoreError::from)?;
    write
        .open_table(schema::MESSAGE_ARCHIVE_TIMELINE)
        .map_err(StoreError::from)?
        .insert(
            timeline_key(
                message.account_id,
                message.peer_account_id,
                message.created_at_ms,
                message.archive_seq,
            )
            .as_slice(),
            message.delivery_id.as_bytes().as_slice(),
        )
        .map_err(StoreError::from)?;
    append_log_in_write(
        write,
        LogSubject::Message {
            account_id: message.account_id,
            peer_account_id: message.peer_account_id,
            delivery_id: message.delivery_id,
        },
    )?;
    insert_attachment_rows_in_write(
        write,
        message.account_id,
        message.peer_account_id,
        message.delivery_id,
        message.direction,
        attachments,
    )?;
    if message.direction == LocalMessageDirection::Outgoing {
        write
            .open_table(schema::MESSAGE_ARCHIVE_OWN_FLOORS)
            .map_err(StoreError::from)?
            .insert(conversation.as_slice(), message.archive_seq)
            .map_err(StoreError::from)?;
    } else {
        // The conversation's incoming tip (schema 98), which the read watermark reads instead
        // of a prefix scan: one point read and write beside the record's own rows.
        super::sibling_changes::touch_incoming_tip_in_write(
            write,
            message.account_id,
            message.peer_account_id,
            message.archive_seq,
            super::sibling_changes::bounded_record_time(
                message.created_at_ms,
                message.admitted_at_ms,
            ),
        )?;
    }
    global.next_seq = next_seq;
    global.last_admitted_at_ms = message.admitted_at_ms;
    global.add(encoded_bytes)?;
    conversation_usage.add(encoded_bytes)?;
    persist_conversation_usage(write, conversation, conversation_usage)?;
    persist_global_usage(write, global)?;
    if let Some(edit) = settled.edit {
        write_overlay_in_write(write, &edit)?;
    }
    if let Some(plan) = prepared.pending_reactions() {
        plan.apply_in_write(write)?;
    }
    super::pending_cleanup::enqueue_in_write(write, message.account_id, message.delivery_id)?;
    Ok(MessageArchiveInsertOutcome::Inserted {
        archive_seq: message.archive_seq,
    })
}

fn apply_prepared_existing_in_write(
    write: &redb::WriteTransaction,
    expected: &ArchivedMessage,
    expected_encoded: &[u8],
) -> Result<MessageArchiveInsertOutcome, MessageArchiveStoreError> {
    let delivery_key = delivery_index_key(expected.account_id, expected.delivery_id);
    let deliveries = write
        .open_table(schema::MESSAGE_ARCHIVE_DELIVERIES)
        .map_err(StoreError::from)?;
    let Some(sequence) = deliveries
        .get(delivery_key.as_slice())
        .map_err(StoreError::from)?
    else {
        return Err(MessageArchiveStoreError::PreparedStateChanged);
    };
    let archive_seq = decode_sequence(sequence.value())?;
    drop(sequence);
    drop(deliveries);
    if archive_seq != expected.archive_seq {
        return Err(MessageArchiveStoreError::PreparedStateChanged);
    }
    let key = record_key(expected.account_id, archive_seq);
    let records = write
        .open_table(schema::MESSAGE_ARCHIVE_RECORDS)
        .map_err(StoreError::from)?;
    let value = records
        .get(key.as_slice())
        .map_err(StoreError::from)?
        .ok_or(MessageArchiveStoreError::PreparedStateChanged)?;
    if value.value() != expected_encoded {
        return Err(MessageArchiveStoreError::PreparedStateChanged);
    }
    let existing = decode_record(expected.account_id, archive_seq, value.value())?;
    if existing != *expected {
        return Err(MessageArchiveStoreError::PreparedStateChanged);
    }
    Ok(MessageArchiveInsertOutcome::AlreadyPresent { archive_seq })
}

/// The record `account_id` archived under `delivery_id`, with its encoding, when there is one.
fn existing_record(
    deliveries: &impl ReadableTable<&'static [u8], &'static [u8]>,
    records: &impl ReadableTable<&'static [u8], &'static [u8]>,
    account_id: AccountId,
    delivery_id: DeliveryId,
) -> Result<Option<(ArchivedMessage, Vec<u8>)>, MessageArchiveStoreError> {
    let Some(sequence) = deliveries
        .get(delivery_index_key(account_id, delivery_id).as_slice())
        .map_err(StoreError::from)?
    else {
        return Ok(None);
    };
    let archive_seq = decode_sequence(sequence.value())?;
    let value = records
        .get(record_key(account_id, archive_seq).as_slice())
        .map_err(StoreError::from)?
        .ok_or(MessageArchiveStoreError::Corrupt(
            "delivery index record is missing",
        ))?;
    let encoded = value.value().to_vec();
    let existing = decode_record(account_id, archive_seq, &encoded)?;
    Ok(Some((existing, encoded)))
}

/// Refuses an admission whose delivery is archived as anything but this very message, sealed by
/// this device.
fn require_same_message(
    device: &DeviceKeyBundle,
    identity: ArchiveIdentity,
    body: &ArchiveBody<'_>,
    existing: &ArchivedMessage,
) -> Result<(), MessageArchiveStoreError> {
    let selectors_match = existing.device_id == device.device_id()
        && existing.device_generation == device.generation()
        && existing.peer_account_id == identity.peer_account_id
        && existing.direction == identity.direction
        && existing.delivery_id == identity.delivery_id
        && existing.packet_id == identity.packet_id
        && existing.created_at_ms == identity.created_at_ms;
    if !selectors_match || !body.matches(device, existing)? {
        return Err(MessageArchiveStoreError::DeliveryConflict);
    }
    Ok(())
}

/// Seals `body` with this device's key as the record taking the archive's next sequence.
fn seal_new_record(
    device: &DeviceKeyBundle,
    account_id: AccountId,
    identity: ArchiveIdentity,
    body: &ArchiveBody<'_>,
    global: GlobalUsage,
    admitted_at_ms: u64,
    entropy: &mut impl EntropySource,
) -> Result<(ArchivedMessage, Vec<u8>), MessageArchiveStoreError> {
    let archive_seq = global.next_seq;
    archive_seq
        .checked_add(1)
        .ok_or(MessageArchiveStoreError::SequenceExhausted)?;
    let admitted_at_ms = admitted_at_ms.max(global.last_admitted_at_ms);
    let binding = LocalMessageBinding::new(
        device,
        account_id,
        identity.peer_account_id,
        identity.direction,
        identity.delivery_id,
        identity.packet_id,
        identity.created_at_ms,
        admitted_at_ms,
        archive_seq,
    );
    let sealed = body.seal(device, &binding, entropy)?;
    let message = ArchivedMessage {
        account_id,
        device_id: device.device_id(),
        device_generation: device.generation(),
        peer_account_id: identity.peer_account_id,
        direction: identity.direction,
        delivery_id: identity.delivery_id,
        packet_id: identity.packet_id,
        created_at_ms: identity.created_at_ms,
        admitted_at_ms,
        archive_seq,
        reply_to: body.reply_to,
        body: body.kind,
        sealed,
    };
    let encoded = encode_record(&message)?;
    Ok((message, encoded))
}

/// Admits a validated DM inside `write`: the existing record when the delivery holds this very
/// message, else a newly sealed one.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn insert_validated_in_write(
    write: &redb::WriteTransaction,
    device: &DeviceKeyBundle,
    account_id: AccountId,
    identity: ArchiveIdentity,
    body: &ArchiveBody<'_>,
    admitted_at_ms: u64,
    copied: bool,
    entropy: &mut impl EntropySource,
) -> Result<MessageArchiveInsertOutcome, MessageArchiveStoreError> {
    let existing = existing_record(
        &write
            .open_table(schema::MESSAGE_ARCHIVE_DELIVERIES)
            .map_err(StoreError::from)?,
        &write
            .open_table(schema::MESSAGE_ARCHIVE_RECORDS)
            .map_err(StoreError::from)?,
        account_id,
        identity.delivery_id,
    )?;
    if let Some((existing, _)) = existing {
        require_same_message(device, identity, body, &existing)?;
        return Ok(MessageArchiveInsertOutcome::AlreadyPresent {
            archive_seq: existing.archive_seq,
        });
    }
    let global = load_global_usage_in_write(write)?;
    let (message, encoded) = seal_new_record(
        device,
        account_id,
        identity,
        body,
        global,
        admitted_at_ms,
        entropy,
    )?;
    let prepared =
        PreparedMessageArchiveInsert::insert(global, message, encoded, body.attachments.clone());
    apply_prepared_in_write(write, &prepared, copied)
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn insert_in_write(
    write: &redb::WriteTransaction,
    device: &DeviceKeyBundle,
    account_id: AccountId,
    direction: LocalMessageDirection,
    envelope: &PacketEnvelope,
    plaintext: &[u8],
    admitted_at_ms: u64,
    entropy: &mut impl EntropySource,
) -> Result<MessageArchiveInsertOutcome, MessageArchiveStoreError> {
    let (peer_account_id, body) = validate_admission(
        device,
        account_id,
        direction,
        envelope,
        plaintext,
        admitted_at_ms,
    )?;
    insert_validated_in_write(
        write,
        device,
        account_id,
        ArchiveIdentity::of_envelope(peer_account_id, direction, envelope),
        &body,
        admitted_at_ms,
        false,
        entropy,
    )
}

/// What one archived DM keeps of its packet's plaintext (test round 1, T20):
/// what it seals, and the delivery it answers. A plain DM seals its whole
/// plaintext as text; a reply seals the text inside its
/// [`DirectMessageReply`], whose target the record keeps beside the sealed
/// text. A DM that carries files (test round 1, T29h) seals its whole
/// canonical [`DirectMessageAttachments`] as a body, and the record keeps its
/// reply target beside it too; its files go to the audience index
/// (R-FRIEND-3).
struct ArchiveBody<'plaintext> {
    sealed: Cow<'plaintext, [u8]>,
    reply_to: Option<DeliveryId>,
    kind: ArchivedMessageBody,
    attachments: Vec<ArchivedAttachmentRef>,
}

impl ArchiveBody<'_> {
    fn seal(
        &self,
        device: &DeviceKeyBundle,
        binding: &LocalMessageBinding,
        entropy: &mut impl EntropySource,
    ) -> Result<SealedLocalMessage, MessageArchiveStoreError> {
        Ok(match self.kind {
            ArchivedMessageBody::Text => {
                seal_local_message(device, binding, &self.sealed, entropy)?
            }
            ArchivedMessageBody::Attachments => {
                seal_local_message_body(device, binding, &self.sealed, entropy)?
            }
        })
    }

    /// Whether `existing`, archived under the same delivery, holds exactly
    /// this body.
    fn matches(
        &self,
        device: &DeviceKeyBundle,
        existing: &ArchivedMessage,
    ) -> Result<bool, MessageArchiveStoreError> {
        if existing.body != self.kind || existing.reply_to != self.reply_to {
            return Ok(false);
        }
        let binding = existing.binding(device)?;
        let opened = match self.kind {
            ArchivedMessageBody::Text => {
                open_local_message(device, &binding, &existing.sealed)?.into_bytes()
            }
            ArchivedMessageBody::Attachments => {
                open_local_message_body(device, &binding, &existing.sealed)?
            }
        };
        Ok(opened.as_slice() == &*self.sealed)
    }
}

/// The envelope and recipient checks of packet admission, then its body checks
/// ([`archive_body`]). An outgoing DM must come from this very device.
fn validate_admission<'plaintext>(
    device: &DeviceKeyBundle,
    account_id: AccountId,
    direction: LocalMessageDirection,
    envelope: &PacketEnvelope,
    plaintext: &'plaintext [u8],
    admitted_at_ms: u64,
) -> Result<(AccountId, ArchiveBody<'plaintext>), MessageArchiveStoreError> {
    let peer = validate_envelope(device, account_id, direction, envelope, admitted_at_ms)?;
    let body = archive_body(
        envelope.content_type.as_str(),
        envelope.delivery_id,
        plaintext,
    )?;
    Ok((peer, body))
}

/// The envelope and recipient checks of packet admission: the conversation's peer. An outgoing
/// packet must come from this very device.
fn validate_envelope(
    device: &DeviceKeyBundle,
    account_id: AccountId,
    direction: LocalMessageDirection,
    envelope: &PacketEnvelope,
    admitted_at_ms: u64,
) -> Result<AccountId, MessageArchiveStoreError> {
    envelope
        .validate_integrity()
        .map_err(|_| MessageArchiveStoreError::InvalidEnvelope)?;
    if envelope.kind != PacketKind::GENERIC
        || envelope.payload_class != PayloadClass::INLINE
        || envelope.schema_version != 1
        || envelope.created_at_ms == 0
        || admitted_at_ms == 0
    {
        return Err(MessageArchiveStoreError::InvalidEnvelope);
    }
    let peer = if direction == LocalMessageDirection::Outgoing {
        if envelope.from_account != account_id
            || envelope.from_device != device.device_id()
            || envelope.from_device_generation != device.generation()
        {
            return Err(MessageArchiveStoreError::WrongDevice);
        }
        envelope.to_account
    } else {
        let has_local_slot = envelope.recipient_key_slots.as_slice().iter().any(|slot| {
            slot.target_device == device.device_id()
                && slot.target_device_generation == device.generation()
                && slot.encryption_key_id == device.encryption_key().key_id()
        });
        if envelope.to_account != account_id || !has_local_slot {
            return Err(MessageArchiveStoreError::WrongDevice);
        }
        envelope.from_account
    };
    validate_conversation(account_id, peer)?;
    Ok(peer)
}

/// The body checks every admission runs, from a packet or a sibling: what a DM of
/// `content_type` delivered as `delivery_id` seals from its `plaintext`.
fn archive_body<'plaintext>(
    content_type: &str,
    delivery_id: DeliveryId,
    plaintext: &'plaintext [u8],
) -> Result<ArchiveBody<'plaintext>, MessageArchiveStoreError> {
    let body = match content_type {
        MESSAGE_ARCHIVE_CONTENT_TYPE => ArchiveBody {
            sealed: Cow::Borrowed(plaintext),
            reply_to: None,
            kind: ArchivedMessageBody::Text,
            attachments: Vec::new(),
        },
        DIRECT_MESSAGE_REPLY_CONTENT_TYPE => {
            let reply = decode_canonical_body::<DirectMessageReply>(plaintext)
                .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?;
            if reply.reply_to == delivery_id {
                return Err(MessageArchiveStoreError::InvalidPlaintext);
            }
            ArchiveBody {
                sealed: Cow::Owned(reply.text.into_inner().into_bytes()),
                reply_to: Some(reply.reply_to),
                kind: ArchivedMessageBody::Text,
                attachments: Vec::new(),
            }
        }
        DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE => {
            let attachments = decode_canonical_body::<DirectMessageAttachments>(plaintext)
                .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?;
            if attachments.reply_to == Some(delivery_id) {
                return Err(MessageArchiveStoreError::InvalidPlaintext);
            }
            ArchiveBody {
                sealed: Cow::Borrowed(plaintext),
                reply_to: attachments.reply_to,
                kind: ArchivedMessageBody::Attachments,
                attachments: attachment_refs(&attachments),
            }
        }
        _ => return Err(MessageArchiveStoreError::InvalidEnvelope),
    };
    if body.sealed.len() > MAX_LOCAL_MESSAGE_BYTES
        || (body.kind == ArchivedMessageBody::Text && std::str::from_utf8(&body.sealed).is_err())
    {
        return Err(MessageArchiveStoreError::InvalidPlaintext);
    }
    Ok(body)
}

/// The files `body` carries, as the audience index keeps them.
fn attachment_refs(body: &DirectMessageAttachments) -> Vec<ArchivedAttachmentRef> {
    body.attachments
        .as_slice()
        .iter()
        .map(|attachment| ArchivedAttachmentRef {
            ciphertext_blob_hash: attachment.ciphertext_blob_hash,
            content_id: attachment.content_id,
            ciphertext_bytes: attachment.ciphertext_bytes,
        })
        .collect()
}
