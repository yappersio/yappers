use std::borrow::Cow;

use hub_core::{
    codec::decode_canonical_body,
    direct_message::{
        DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE, DIRECT_MESSAGE_REPLY_CONTENT_TYPE,
        DirectMessageAttachments, DirectMessageReply,
    },
    ids::{AccountId, DeliveryId},
    packet::PacketEnvelope,
    wire::{PacketKind, PayloadClass},
};
use hub_crypto::{
    DeviceKeyBundle, EntropySource, LocalMessageBinding, LocalMessageDirection,
    MAX_LOCAL_MESSAGE_BYTES, SealedLocalMessage, open_local_message, open_local_message_body,
    seal_local_message, seal_local_message_body,
};
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, StoreError, schema};

use super::{
    codec::{decode_record, encode_record},
    keys::{
        conversation_index_key, conversation_key, decode_sequence, delivery_index_key, record_key,
        validate_conversation,
    },
    model::{
        ArchiveLimits, ArchivedMessage, ArchivedMessageBody, DEFAULT_LIMITS,
        MESSAGE_ARCHIVE_CONTENT_TYPE, MessageArchiveInsertOutcome, MessageArchiveStoreError,
        PreparedMessageArchiveInsert,
    },
    retention::{
        all_record_metadata_in_write, load_affected_conversation_usage, load_global_usage_in_read,
        load_global_usage_in_write, persist_conversation_updates, persist_global_usage,
        remove_record_in_write, select_evictions,
    },
};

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
    let global = {
        let read = store.database().begin_read().map_err(StoreError::from)?;
        if let Some(prepared) = duplicate_prepared_in_read(
            &read,
            device,
            account_id,
            direction,
            peer_account_id,
            envelope,
            &body,
        )? {
            return Ok(prepared);
        }
        load_global_usage_in_read(&read)?
    };
    let archive_seq = global.next_seq;
    archive_seq
        .checked_add(1)
        .ok_or(MessageArchiveStoreError::SequenceExhausted)?;
    let admitted_at_ms = admitted_at_ms.max(global.last_admitted_at_ms);
    let binding = LocalMessageBinding::new(
        device,
        account_id,
        peer_account_id,
        direction,
        envelope.delivery_id,
        envelope.packet_id,
        envelope.created_at_ms,
        admitted_at_ms,
        archive_seq,
    );
    let sealed = body.seal(device, &binding, entropy)?;
    let message = ArchivedMessage {
        account_id,
        device_id: device.device_id(),
        device_generation: device.generation(),
        peer_account_id,
        direction,
        delivery_id: envelope.delivery_id,
        packet_id: envelope.packet_id,
        created_at_ms: envelope.created_at_ms,
        admitted_at_ms,
        archive_seq,
        reply_to: body.reply_to,
        body: body.kind,
        sealed,
    };
    let encoded = encode_record(&message)?;
    let encoded_bytes =
        u64::try_from(encoded.len()).map_err(|_| MessageArchiveStoreError::QuotaExceeded)?;
    if encoded_bytes > DEFAULT_LIMITS.total_bytes
        || DEFAULT_LIMITS.total_records == 0
        || DEFAULT_LIMITS.conversation_records == 0
    {
        return Err(MessageArchiveStoreError::QuotaExceeded);
    }
    Ok(PreparedMessageArchiveInsert::insert(
        global, message, encoded,
    ))
}

pub(crate) fn apply_prepared_in_write_default(
    write: &redb::WriteTransaction,
    prepared: &PreparedMessageArchiveInsert,
) -> Result<MessageArchiveInsertOutcome, MessageArchiveStoreError> {
    apply_prepared_in_write(write, prepared, DEFAULT_LIMITS)
}

pub(crate) fn apply_prepared_in_write(
    write: &redb::WriteTransaction,
    prepared: &PreparedMessageArchiveInsert,
    limits: ArchiveLimits,
) -> Result<MessageArchiveInsertOutcome, MessageArchiveStoreError> {
    if !prepared.is_valid() {
        return Err(MessageArchiveStoreError::PreparedStateChanged);
    }
    if let Some((message, encoded)) = prepared.existing_record() {
        return apply_prepared_existing_in_write(write, message, encoded);
    }
    let Some((expected_global, message, encoded)) = prepared.insert_record() else {
        return Err(MessageArchiveStoreError::PreparedStateChanged);
    };
    let encoded_bytes =
        u64::try_from(encoded.len()).map_err(|_| MessageArchiveStoreError::QuotaExceeded)?;
    if encoded_bytes > limits.total_bytes
        || limits.total_records == 0
        || limits.conversation_records == 0
    {
        return Err(MessageArchiveStoreError::QuotaExceeded);
    }
    let mut global = load_global_usage_in_write(write)?;
    if global != expected_global || message.archive_seq != global.next_seq {
        return Err(MessageArchiveStoreError::PreparedStateChanged);
    }
    let next_seq = message
        .archive_seq
        .checked_add(1)
        .ok_or(MessageArchiveStoreError::SequenceExhausted)?;
    let existing = all_record_metadata_in_write(write)?;
    let evictions = select_evictions(
        &existing,
        global,
        message.account_id,
        message.peer_account_id,
        message.admitted_at_ms,
        encoded_bytes,
        limits,
    )?;
    let mut conversation_updates = load_affected_conversation_usage(write, &evictions, message)?;
    for evicted in &evictions {
        remove_record_in_write(write, evicted)?;
        global.remove(evicted.encoded_bytes)?;
        conversation_updates
            .get_mut(&conversation_key(
                evicted.account_id,
                evicted.peer_account_id,
            ))
            .ok_or(MessageArchiveStoreError::Corrupt(
                "conversation usage update is missing",
            ))?
            .remove(evicted.encoded_bytes)?;
    }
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
    global.next_seq = next_seq;
    global.last_admitted_at_ms = message.admitted_at_ms;
    global.add(encoded_bytes)?;
    conversation_updates
        .get_mut(&conversation_key(
            message.account_id,
            message.peer_account_id,
        ))
        .ok_or(MessageArchiveStoreError::Corrupt(
            "target conversation usage update is missing",
        ))?
        .add(encoded_bytes)?;
    persist_conversation_updates(write, conversation_updates)?;
    persist_global_usage(write, global)?;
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

#[allow(clippy::too_many_arguments)]
fn duplicate_prepared_in_read(
    read: &redb::ReadTransaction,
    device: &DeviceKeyBundle,
    account_id: AccountId,
    direction: LocalMessageDirection,
    peer_account_id: AccountId,
    envelope: &PacketEnvelope,
    body: &ArchiveBody<'_>,
) -> Result<Option<PreparedMessageArchiveInsert>, MessageArchiveStoreError> {
    let delivery_key = delivery_index_key(account_id, envelope.delivery_id);
    let deliveries = read
        .open_table(schema::MESSAGE_ARCHIVE_DELIVERIES)
        .map_err(StoreError::from)?;
    let Some(sequence) = deliveries
        .get(delivery_key.as_slice())
        .map_err(StoreError::from)?
    else {
        return Ok(None);
    };
    let archive_seq = decode_sequence(sequence.value())?;
    drop(sequence);
    drop(deliveries);
    let key = record_key(account_id, archive_seq);
    let records = read
        .open_table(schema::MESSAGE_ARCHIVE_RECORDS)
        .map_err(StoreError::from)?;
    let value = records
        .get(key.as_slice())
        .map_err(StoreError::from)?
        .ok_or(MessageArchiveStoreError::Corrupt(
            "delivery index record is missing",
        ))?;
    let encoded = value.value().to_vec();
    let existing = decode_record(account_id, archive_seq, &encoded)?;
    let selectors_match = existing.device_id == device.device_id()
        && existing.device_generation == device.generation()
        && existing.peer_account_id == peer_account_id
        && existing.direction == direction
        && existing.delivery_id == envelope.delivery_id
        && existing.packet_id == envelope.packet_id
        && existing.created_at_ms == envelope.created_at_ms;
    if !selectors_match {
        return Err(MessageArchiveStoreError::DeliveryConflict);
    }
    if !body.matches(device, &existing)? {
        return Err(MessageArchiveStoreError::DeliveryConflict);
    }
    Ok(Some(PreparedMessageArchiveInsert::existing(
        existing, encoded,
    )))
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
    insert_in_write_with_limits(
        write,
        device,
        account_id,
        direction,
        envelope,
        plaintext,
        admitted_at_ms,
        entropy,
        DEFAULT_LIMITS,
    )
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn insert_in_write_with_limits(
    write: &redb::WriteTransaction,
    device: &DeviceKeyBundle,
    account_id: AccountId,
    direction: LocalMessageDirection,
    envelope: &PacketEnvelope,
    plaintext: &[u8],
    admitted_at_ms: u64,
    entropy: &mut impl EntropySource,
    limits: ArchiveLimits,
) -> Result<MessageArchiveInsertOutcome, MessageArchiveStoreError> {
    let (peer_account_id, body) = validate_admission(
        device,
        account_id,
        direction,
        envelope,
        plaintext,
        admitted_at_ms,
    )?;
    if let Some(outcome) = duplicate_outcome(
        write,
        device,
        account_id,
        direction,
        peer_account_id,
        envelope,
        &body,
    )? {
        return Ok(outcome);
    }

    let mut global = load_global_usage_in_write(write)?;
    let archive_seq = global.next_seq;
    let next_seq = archive_seq
        .checked_add(1)
        .ok_or(MessageArchiveStoreError::SequenceExhausted)?;
    let admitted_at_ms = admitted_at_ms.max(global.last_admitted_at_ms);
    let binding = LocalMessageBinding::new(
        device,
        account_id,
        peer_account_id,
        direction,
        envelope.delivery_id,
        envelope.packet_id,
        envelope.created_at_ms,
        admitted_at_ms,
        archive_seq,
    );
    let sealed = body.seal(device, &binding, entropy)?;
    let message = ArchivedMessage {
        account_id,
        device_id: device.device_id(),
        device_generation: device.generation(),
        peer_account_id,
        direction,
        delivery_id: envelope.delivery_id,
        packet_id: envelope.packet_id,
        created_at_ms: envelope.created_at_ms,
        admitted_at_ms,
        archive_seq,
        reply_to: body.reply_to,
        body: body.kind,
        sealed,
    };
    let encoded = encode_record(&message)?;
    let encoded_bytes =
        u64::try_from(encoded.len()).map_err(|_| MessageArchiveStoreError::QuotaExceeded)?;
    if encoded_bytes > limits.total_bytes
        || limits.total_records == 0
        || limits.conversation_records == 0
    {
        return Err(MessageArchiveStoreError::QuotaExceeded);
    }

    let existing = all_record_metadata_in_write(write)?;
    let evictions = select_evictions(
        &existing,
        global,
        account_id,
        peer_account_id,
        admitted_at_ms,
        encoded_bytes,
        limits,
    )?;
    let mut conversation_updates = load_affected_conversation_usage(write, &evictions, &message)?;
    for evicted in &evictions {
        remove_record_in_write(write, evicted)?;
        global.remove(evicted.encoded_bytes)?;
        conversation_updates
            .get_mut(&conversation_key(
                evicted.account_id,
                evicted.peer_account_id,
            ))
            .ok_or(MessageArchiveStoreError::Corrupt(
                "conversation usage update is missing",
            ))?
            .remove(evicted.encoded_bytes)?;
    }

    write
        .open_table(schema::MESSAGE_ARCHIVE_RECORDS)
        .map_err(StoreError::from)?
        .insert(
            record_key(account_id, archive_seq).as_slice(),
            encoded.as_slice(),
        )
        .map_err(StoreError::from)?;
    write
        .open_table(schema::MESSAGE_ARCHIVE_CONVERSATIONS)
        .map_err(StoreError::from)?
        .insert(
            conversation_index_key(account_id, peer_account_id, archive_seq).as_slice(),
            envelope.delivery_id.as_bytes().as_slice(),
        )
        .map_err(StoreError::from)?;
    write
        .open_table(schema::MESSAGE_ARCHIVE_DELIVERIES)
        .map_err(StoreError::from)?
        .insert(
            delivery_index_key(account_id, envelope.delivery_id).as_slice(),
            archive_seq.to_be_bytes().as_slice(),
        )
        .map_err(StoreError::from)?;

    global.next_seq = next_seq;
    global.last_admitted_at_ms = admitted_at_ms;
    global.add(encoded_bytes)?;
    conversation_updates
        .get_mut(&conversation_key(account_id, peer_account_id))
        .ok_or(MessageArchiveStoreError::Corrupt(
            "target conversation usage update is missing",
        ))?
        .add(encoded_bytes)?;
    persist_conversation_updates(write, conversation_updates)?;
    persist_global_usage(write, global)?;
    Ok(MessageArchiveInsertOutcome::Inserted { archive_seq })
}

/// What one archived DM keeps of its packet's plaintext (test round 1, T20):
/// what it seals, and the delivery it answers. A plain DM seals its whole
/// plaintext as text; a reply seals the text inside its
/// [`DirectMessageReply`], whose target the record keeps beside the sealed
/// text. A DM that carries files (test round 1, T29h) seals its whole
/// canonical [`DirectMessageAttachments`] as a body, and the record keeps its
/// reply target beside it too.
struct ArchiveBody<'plaintext> {
    sealed: Cow<'plaintext, [u8]>,
    reply_to: Option<DeliveryId>,
    kind: ArchivedMessageBody,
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

fn validate_admission<'plaintext>(
    device: &DeviceKeyBundle,
    account_id: AccountId,
    direction: LocalMessageDirection,
    envelope: &PacketEnvelope,
    plaintext: &'plaintext [u8],
    admitted_at_ms: u64,
) -> Result<(AccountId, ArchiveBody<'plaintext>), MessageArchiveStoreError> {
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
    let body = match envelope.content_type.as_str() {
        MESSAGE_ARCHIVE_CONTENT_TYPE => ArchiveBody {
            sealed: Cow::Borrowed(plaintext),
            reply_to: None,
            kind: ArchivedMessageBody::Text,
        },
        DIRECT_MESSAGE_REPLY_CONTENT_TYPE => {
            let reply = decode_canonical_body::<DirectMessageReply>(plaintext)
                .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?;
            if reply.reply_to == envelope.delivery_id {
                return Err(MessageArchiveStoreError::InvalidPlaintext);
            }
            ArchiveBody {
                sealed: Cow::Owned(reply.text.into_inner().into_bytes()),
                reply_to: Some(reply.reply_to),
                kind: ArchivedMessageBody::Text,
            }
        }
        DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE => {
            let attachments = decode_canonical_body::<DirectMessageAttachments>(plaintext)
                .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?;
            if attachments.reply_to == Some(envelope.delivery_id) {
                return Err(MessageArchiveStoreError::InvalidPlaintext);
            }
            ArchiveBody {
                sealed: Cow::Borrowed(plaintext),
                reply_to: attachments.reply_to,
                kind: ArchivedMessageBody::Attachments,
            }
        }
        _ => return Err(MessageArchiveStoreError::InvalidEnvelope),
    };
    if body.sealed.len() > MAX_LOCAL_MESSAGE_BYTES
        || (body.kind == ArchivedMessageBody::Text && std::str::from_utf8(&body.sealed).is_err())
    {
        return Err(MessageArchiveStoreError::InvalidPlaintext);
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
    Ok((peer, body))
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn duplicate_outcome(
    write: &redb::WriteTransaction,
    device: &DeviceKeyBundle,
    account_id: AccountId,
    direction: LocalMessageDirection,
    peer_account_id: AccountId,
    envelope: &PacketEnvelope,
    body: &ArchiveBody<'_>,
) -> Result<Option<MessageArchiveInsertOutcome>, MessageArchiveStoreError> {
    let delivery_key = delivery_index_key(account_id, envelope.delivery_id);
    let deliveries = write
        .open_table(schema::MESSAGE_ARCHIVE_DELIVERIES)
        .map_err(StoreError::from)?;
    let Some(sequence) = deliveries
        .get(delivery_key.as_slice())
        .map_err(StoreError::from)?
    else {
        return Ok(None);
    };
    let archive_seq = decode_sequence(sequence.value())?;
    drop(sequence);
    drop(deliveries);
    let key = record_key(account_id, archive_seq);
    let records = write
        .open_table(schema::MESSAGE_ARCHIVE_RECORDS)
        .map_err(StoreError::from)?;
    let value = records
        .get(key.as_slice())
        .map_err(StoreError::from)?
        .ok_or(MessageArchiveStoreError::Corrupt(
            "delivery index record is missing",
        ))?;
    let existing = decode_record(account_id, archive_seq, value.value())?;
    let selectors_match = existing.device_id == device.device_id()
        && existing.device_generation == device.generation()
        && existing.peer_account_id == peer_account_id
        && existing.direction == direction
        && existing.delivery_id == envelope.delivery_id
        && existing.packet_id == envelope.packet_id
        && existing.created_at_ms == envelope.created_at_ms;
    if !selectors_match {
        return Err(MessageArchiveStoreError::DeliveryConflict);
    }
    if !body.matches(device, &existing)? {
        return Err(MessageArchiveStoreError::DeliveryConflict);
    }
    Ok(Some(MessageArchiveInsertOutcome::AlreadyPresent {
        archive_seq,
    }))
}

#[cfg(test)]
mod prepared_apply_source_guards {
    #[test]
    fn prepared_apply_does_not_run_local_message_crypto() {
        let source = include_str!("admission.rs");
        let start = source
            .find("pub(crate) fn apply_prepared_in_write(")
            .expect("prepared apply must exist");
        let end = source[start..]
            .find("\nfn apply_prepared_existing_in_write(")
            .expect("prepared apply boundary must exist");
        let body = &source[start..start + end];
        assert!(!body.contains("seal_local_message"));
        assert!(!body.contains("open_local_message"));
    }
}
