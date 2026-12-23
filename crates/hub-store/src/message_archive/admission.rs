//! Shared packet preparation and transactional archive admission.

mod copied;
pub(crate) use copied::{
    PreparedCopiedMessage, apply_copied_message_in_write, prepare_copied_message,
    prepare_copied_message_in_write,
};

use std::borrow::Cow;

// Re-preparation releases the writer; concurrent archive allocation cannot turn
// an otherwise idempotent copied message into a one-shot session failure.
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub(super) const MAX_COPIED_PREPARED_ATTEMPTS: usize = 8;

use hub_core::{
    codec::decode_canonical_body,
    direct_message::{
        DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE, DIRECT_MESSAGE_CONTENT_TYPE,
        DIRECT_MESSAGE_DELETE_CONTENT_TYPE, DIRECT_MESSAGE_EDIT_CONTENT_TYPE,
        DIRECT_MESSAGE_GIF_CONTENT_TYPE, DIRECT_MESSAGE_PIN_CONTENT_TYPE,
        DIRECT_MESSAGE_POLL_CONTENT_TYPE, DIRECT_MESSAGE_POLL_END_CONTENT_TYPE,
        DIRECT_MESSAGE_POLL_VOTE_CONTENT_TYPE, DIRECT_MESSAGE_REACTION_CONTENT_TYPE, DirectMessage,
        DirectMessageAttachments, DirectMessageDelete, DirectMessageEdit, DirectMessageGif,
        DirectMessagePin, DirectMessagePoll, DirectMessagePollEnd, DirectMessagePollVote,
        DirectMessageReaction,
    },
    ids::{AccountId, DeliveryId, PacketId},
    packet::PacketEnvelope,
    wire::{PacketKind, PayloadClass},
};
use hub_crypto::{
    DeviceKeyBundle, EntropySource, LocalMessageBinding, LocalMessageDirection,
    MAX_LOCAL_MESSAGE_BYTES, SealedLocalMessage, open_local_message_body, seal_local_message_body,
};
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, schema};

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
        ArchivedAttachmentRef, ArchivedMessage, ArchivedMessageBody, ArchivedMessageOrigin,
        GlobalUsage, MessageArchiveInsertOutcome, MessageArchiveStoreError,
        PreparedMessageArchiveInsert, PreparedRecord, PreparedWebxdcInstance,
    },
    usage::{
        load_conversation_usage_in_write, load_global_usage_in_read, load_global_usage_in_write,
        persist_conversation_usage, persist_global_usage,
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

/// What one DM packet does to the archive, prepared outside the write: archives a message, or
/// edits or deletes one (P-MULTI-DEVICE-DM, D4).
pub(crate) enum PreparedDirectMessage {
    Reaction(super::reactions::PreparedReaction),
    PollDefinition(super::polls::PreparedPollDefinition),
    PollVote(super::polls::PreparedPollVote),
    PollEnd(super::polls::PreparedPollEnd),
    Pin(PreparedPin),
    Message(Box<PreparedMessageArchiveInsert>),
    Edit(PreparedEdit),
    Delete(DeleteChange),
}

/// #142: one pin packet, clamped to the receiver's clock and ready to apply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PreparedPin {
    pub account: AccountId,
    pub peer: AccountId,
    pub actor: AccountId,
    pub target: DeliveryId,
    pub pin_delivery_id: DeliveryId,
    pub pinned: bool,
    pub changed_at_ms: u64,
}

impl PreparedDirectMessage {
    pub(super) fn carrier_entry_in_write(
        &self,
        write: &redb::WriteTransaction,
        history_seq: u64,
    ) -> Result<super::model::MessageArchiveHistoryEntry, MessageArchiveStoreError> {
        use super::model::MessageArchiveHistoryEntry;
        match self {
            Self::Message(prepared) => {
                let message = prepared
                    .existing_record()
                    .map(|(message, _)| message)
                    .or_else(|| prepared.insert_record().map(|record| record.message))
                    .ok_or(MessageArchiveStoreError::PreparedStateChanged)?;
                Ok(MessageArchiveHistoryEntry::Message {
                    history_seq,
                    message: message.clone(),
                })
            }
            Self::Edit(prepared) => Ok(prepared.carrier_entry(history_seq)),
            Self::Delete(change) => Ok(MessageArchiveHistoryEntry::Delete {
                history_seq,
                peer_account_id: change.peer_account_id,
                author_account_id: change.author_account_id,
                target: change.target,
                deleted_at_ms: change.deleted_at_ms,
            }),
            Self::Reaction(_) => {
                let LogSubject::Reaction {
                    account_id,
                    peer_account_id,
                    target,
                    reactor,
                } = self.log_subject()?
                else {
                    return Err(MessageArchiveStoreError::InvalidRecord);
                };
                let key =
                    super::reactions::log_subject_key(account_id, peer_account_id, target, reactor);
                let table = write.open_table(crate::schema::MESSAGE_ARCHIVE_REACTIONS)?;
                let raw = table
                    .get(key.as_slice())?
                    .ok_or(MessageArchiveStoreError::PreparedStateChanged)?;
                Ok(MessageArchiveHistoryEntry::Reaction {
                    history_seq,
                    reaction: super::reactions::archived_reaction(&key, raw.value())?,
                })
            }
            Self::Pin(pin) => {
                let key = super::pins::key(pin.account, pin.peer, pin.target);
                let table = write.open_table(crate::schema::MESSAGE_ARCHIVE_DM_PINS)?;
                let raw = table
                    .get(key.as_slice())?
                    .ok_or(MessageArchiveStoreError::PreparedStateChanged)?;
                let stored = super::pins::decode(&key, raw.value())?;
                Ok(MessageArchiveHistoryEntry::Pin {
                    history_seq,
                    peer_account_id: pin.peer,
                    target: stored.target,
                    pin_delivery_id: stored.pin_delivery_id,
                    actor: stored.actor,
                    pinned: stored.pinned,
                    changed_at_ms: stored.changed_at_ms,
                })
            }
            Self::PollDefinition(prepared) => {
                let definition = prepared.definition();
                let key = super::polls::target_key(
                    definition.account_id,
                    definition.peer_account_id,
                    definition.target,
                );
                let table = write.open_table(crate::schema::MESSAGE_ARCHIVE_POLLS)?;
                let raw = table
                    .get(key.as_slice())?
                    .ok_or(MessageArchiveStoreError::PreparedStateChanged)?;
                Ok(MessageArchiveHistoryEntry::Poll {
                    history_seq,
                    definition: super::polls::ArchivedPollDefinition::decode(
                        definition.account_id,
                        definition.peer_account_id,
                        definition.target,
                        raw.value(),
                    )?,
                })
            }
            Self::PollVote(prepared) => {
                let vote = prepared.vote();
                let key = super::polls::vote_key(
                    vote.account_id,
                    vote.peer_account_id,
                    vote.target,
                    vote.voter,
                );
                let table = write.open_table(crate::schema::MESSAGE_ARCHIVE_POLL_VOTES)?;
                let raw = table
                    .get(key.as_slice())?
                    .ok_or(MessageArchiveStoreError::PreparedStateChanged)?;
                Ok(MessageArchiveHistoryEntry::PollVote {
                    history_seq,
                    vote: super::polls::ArchivedPollVote::decode(
                        vote.account_id,
                        vote.peer_account_id,
                        vote.target,
                        vote.voter,
                        raw.value(),
                    )?,
                })
            }
            Self::PollEnd(prepared) => {
                let end = prepared.end();
                let key = super::polls::target_key(end.account_id, end.peer_account_id, end.target);
                let table = write.open_table(crate::schema::MESSAGE_ARCHIVE_POLL_ENDS)?;
                let raw = table
                    .get(key.as_slice())?
                    .ok_or(MessageArchiveStoreError::PreparedStateChanged)?;
                Ok(MessageArchiveHistoryEntry::PollEnd {
                    history_seq,
                    end: super::polls::ArchivedPollEnd::decode(
                        end.account_id,
                        end.peer_account_id,
                        end.target,
                        raw.value(),
                    )?,
                })
            }
        }
    }
    /// The history log subject whose row the change appends: the DM, its edit, its delete or
    /// the reaction.
    pub(super) fn log_subject(&self) -> Result<LogSubject, MessageArchiveStoreError> {
        match self {
            Self::Reaction(row) => row.log_subject(),
            Self::PollDefinition(row) => Ok(row.log_subject()),
            Self::PollVote(row) => Ok(row.log_subject()),
            Self::PollEnd(row) => Ok(row.log_subject()),
            Self::Pin(pin) => Ok(LogSubject::Pin {
                account_id: pin.account,
                peer_account_id: pin.peer,
                target: pin.target,
            }),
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
    if content_type == DIRECT_MESSAGE_PIN_CONTENT_TYPE {
        let peer_account_id =
            validate_envelope(device, account_id, direction, envelope, admitted_at_ms)?;
        let author_account_id = match direction {
            LocalMessageDirection::Outgoing => account_id,
            LocalMessageDirection::Incoming => peer_account_id,
        };
        let body = decode_canonical_body::<DirectMessagePin>(plaintext)
            .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?;
        if body.target == envelope.delivery_id {
            return Err(MessageArchiveStoreError::InvalidPlaintext);
        }
        return Ok(PreparedDirectMessage::Pin(PreparedPin {
            account: account_id,
            peer: peer_account_id,
            actor: author_account_id,
            target: body.target,
            pin_delivery_id: envelope.delivery_id,
            pinned: body.pinned,
            changed_at_ms: envelope
                .created_at_ms
                .min(admitted_at_ms.saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS)),
        }));
    }
    if content_type == DIRECT_MESSAGE_POLL_CONTENT_TYPE
        || content_type == DIRECT_MESSAGE_POLL_VOTE_CONTENT_TYPE
        || content_type == DIRECT_MESSAGE_POLL_END_CONTENT_TYPE
    {
        let peer_account_id =
            validate_envelope(device, account_id, direction, envelope, admitted_at_ms)?;
        let actor = match direction {
            LocalMessageDirection::Outgoing => account_id,
            LocalMessageDirection::Incoming => peer_account_id,
        };
        return if content_type == DIRECT_MESSAGE_POLL_CONTENT_TYPE {
            let body = decode_canonical_body::<DirectMessagePoll>(plaintext)
                .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?;
            super::polls::prepare_poll_definition(
                store,
                device,
                super::polls::PollDefinitionChange {
                    account: account_id,
                    peer: peer_account_id,
                    actor,
                    delivery: envelope.delivery_id,
                    created_at_ms: envelope.created_at_ms,
                    body: &body,
                },
                admitted_at_ms,
                entropy,
            )
            .map(PreparedDirectMessage::PollDefinition)
        } else if content_type == DIRECT_MESSAGE_POLL_VOTE_CONTENT_TYPE {
            let body = decode_canonical_body::<DirectMessagePollVote>(plaintext)
                .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?;
            super::polls::prepare_poll_vote(
                store,
                device,
                super::polls::PollVoteChange {
                    account: account_id,
                    peer: peer_account_id,
                    voter: actor,
                    delivery: envelope.delivery_id,
                    voted_at_ms: envelope.created_at_ms,
                    body: &body,
                },
                admitted_at_ms,
                entropy,
            )
            .map(PreparedDirectMessage::PollVote)
        } else {
            let body = decode_canonical_body::<DirectMessagePollEnd>(plaintext)
                .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?;
            super::polls::prepare_poll_end(
                store,
                device,
                super::polls::PollEndChange {
                    account: account_id,
                    peer: peer_account_id,
                    actor,
                    delivery: envelope.delivery_id,
                    ended_at_ms: envelope.created_at_ms,
                    body: &body,
                },
                admitted_at_ms,
                entropy,
            )
            .map(PreparedDirectMessage::PollEnd)
        };
    }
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
        .map(Box::new)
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
            revision: edit.ext.revision.unwrap_or(0),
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
        PreparedDirectMessage::PollDefinition(row) => {
            super::polls::apply_packet_poll_definition_in_write(write, row)
        }
        PreparedDirectMessage::PollVote(row) => {
            super::polls::apply_packet_poll_vote_in_write(write, row)
        }
        PreparedDirectMessage::PollEnd(row) => {
            super::polls::apply_packet_poll_end_in_write(write, row)
        }
        PreparedDirectMessage::Pin(pin) => Ok(
            match super::pins::apply_pin_in_write(
                write,
                pin.account,
                pin.peer,
                super::pins::ArchivedPin {
                    target: pin.target,
                    pinned: pin.pinned,
                    changed_at_ms: pin.changed_at_ms,
                    pin_delivery_id: pin.pin_delivery_id,
                    actor: pin.actor,
                },
            )? {
                super::pins::PinOutcome::Applied => ChangeOutcome::Applied,
                super::pins::PinOutcome::Pending => ChangeOutcome::Pending,
                super::pins::PinOutcome::Older | super::pins::PinOutcome::MissingTarget => {
                    ChangeOutcome::Dropped
                }
            },
        ),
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
        ArchivedMessageOrigin::Delivered,
        entropy,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "Archive admission binds validated author, body, identity, clear policy and original time before writing."
)]
fn prepare_validated_record(
    store: &Store,
    device: &DeviceKeyBundle,
    account_id: AccountId,
    identity: ArchiveIdentity,
    body: &ArchiveBody<'_>,
    admitted_at_ms: u64,
    apply_clear: bool,
    origin: ArchivedMessageOrigin,
    entropy: &mut impl EntropySource,
) -> Result<PreparedMessageArchiveInsert, MessageArchiveStoreError> {
    let global = {
        let read = store.database().begin_read()?;
        let existing = existing_record(
            &read.open_table(schema::MESSAGE_ARCHIVE_DELIVERIES)?,
            &read.open_table(schema::MESSAGE_ARCHIVE_RECORDS)?,
            account_id,
            identity.delivery_id,
        )?;
        if let Some((existing, encoded)) = existing {
            return Ok(prepare_over_existing(
                store,
                device,
                identity,
                body,
                admitted_at_ms,
                origin,
                existing,
                encoded,
                entropy,
            )?
            .with_webxdc(
                prepared_webxdc(body, account_id, &identity),
                hub_crypto::WebxdcStorageKey::for_device(device),
            ));
        }
        load_global_usage_in_read(&read)?
    };
    let (message, encoded) = seal_new_record(
        device,
        account_id,
        identity,
        body,
        global,
        admitted_at_ms,
        origin,
        entropy,
    )?;
    let pending =
        super::reactions::prepare_pending_reactions(store, device, &message, apply_clear)?;
    let pending_polls = super::polls::prepare_pending_polls(store, device, &message)?;
    Ok(
        PreparedMessageArchiveInsert::insert(global, message, encoded, body.attachments.clone())
            .with_pending_reactions(pending)?
            .with_pending_polls(pending_polls)?
            .with_webxdc(
                prepared_webxdc(body, account_id, &identity),
                hub_crypto::WebxdcStorageKey::for_device(device),
            ),
    )
}

/// #182: what an incoming copy does when this device already holds its delivery. A friend copy
/// never changes a held record; an authoritative copy replaces a held friend copy even when the
/// text differs; every other mismatch keeps the old `DeliveryConflict`.
#[expect(
    clippy::too_many_arguments,
    reason = "one admission binds its held record, incoming body and origin"
)]
fn prepare_over_existing(
    store: &Store,
    device: &DeviceKeyBundle,
    identity: ArchiveIdentity,
    body: &ArchiveBody<'_>,
    admitted_at_ms: u64,
    origin: ArchivedMessageOrigin,
    existing: ArchivedMessage,
    encoded: Vec<u8>,
    entropy: &mut impl EntropySource,
) -> Result<PreparedMessageArchiveInsert, MessageArchiveStoreError> {
    if origin.is_friend_copy() {
        // A record this device already holds always wins; the entry counts as already here.
        return Ok(PreparedMessageArchiveInsert::existing(existing, encoded));
    }
    if existing.is_friend_copy() {
        // A friend's copy names its own creation time and packet. The authoritative copy wins
        // them, including a different creation time: keeping the friend's would hide the real
        // timeline position and let a conflicting authoritative entry stay parked.
        let selectors_match = existing.device_id == device.device_id()
            && existing.device_generation == device.generation()
            && existing.peer_account_id == identity.peer_account_id
            && existing.direction == identity.direction
            && existing.delivery_id == identity.delivery_id;
        if !selectors_match {
            return Err(MessageArchiveStoreError::DeliveryConflict);
        }
        // C1: the incoming copy binds the record under its own packet id and admission time, so
        // the held seal no longer opens it. Re-seal every replacement, even the same text.
        let admitted_at_ms = existing.admitted_at_ms.max(admitted_at_ms);
        let binding = LocalMessageBinding::new(
            device,
            existing.account_id,
            identity.peer_account_id,
            identity.direction,
            identity.delivery_id,
            identity.packet_id,
            identity.created_at_ms,
            admitted_at_ms,
            existing.archive_seq,
        );
        let sealed = body.seal(device, &binding, entropy)?;
        let message = ArchivedMessage {
            origin: ArchivedMessageOrigin::Delivered,
            sealed,
            packet_id: identity.packet_id,
            created_at_ms: identity.created_at_ms,
            admitted_at_ms,
            ..existing
        };
        let encoded = encode_record(&message)?;
        return Ok(PreparedMessageArchiveInsert::replace(
            message,
            encoded,
            body.attachments.clone(),
        ));
    }
    require_same_message(device, identity, body, &existing)?;
    let pending = super::reactions::prepare_pending_reactions(store, device, &existing, false)?;
    let pending_polls = super::polls::prepare_pending_polls(store, device, &existing)?;
    PreparedMessageArchiveInsert::existing(existing, encoded)
        .with_pending_reactions(pending)?
        .with_pending_polls(pending_polls)
}

/// [`prepare_validated_record`] against `write`, so a batch of inserts sees the sequence and
/// usage its earlier rows already wrote. Pending reactions still come from the store, as they do
/// for a live admission.
#[expect(
    clippy::too_many_arguments,
    reason = "one admission binds its writer, device, account, identity, body and clock"
)]
fn prepare_validated_record_in_write(
    store: &Store,
    write: &redb::WriteTransaction,
    device: &DeviceKeyBundle,
    account_id: AccountId,
    identity: ArchiveIdentity,
    body: &ArchiveBody<'_>,
    admitted_at_ms: u64,
    apply_clear: bool,
    origin: ArchivedMessageOrigin,
    entropy: &mut impl EntropySource,
) -> Result<PreparedMessageArchiveInsert, MessageArchiveStoreError> {
    let existing = existing_record(
        &write.open_table(schema::MESSAGE_ARCHIVE_DELIVERIES)?,
        &write.open_table(schema::MESSAGE_ARCHIVE_RECORDS)?,
        account_id,
        identity.delivery_id,
    )?;
    if let Some((existing, encoded)) = existing {
        return Ok(prepare_over_existing(
            store,
            device,
            identity,
            body,
            admitted_at_ms,
            origin,
            existing,
            encoded,
            entropy,
        )?
        .with_webxdc(
            prepared_webxdc(body, account_id, &identity),
            hub_crypto::WebxdcStorageKey::for_device(device),
        ));
    }
    let global = load_global_usage_in_write(write)?;
    let (message, encoded) = seal_new_record(
        device,
        account_id,
        identity,
        body,
        global,
        admitted_at_ms,
        origin,
        entropy,
    )?;
    let pending =
        super::reactions::prepare_pending_reactions(store, device, &message, apply_clear)?;
    let pending_polls = super::polls::prepare_pending_polls(store, device, &message)?;
    Ok(
        PreparedMessageArchiveInsert::insert(global, message, encoded, body.attachments.clone())
            .with_pending_reactions(pending)?
            .with_pending_polls(pending_polls)?
            .with_webxdc(
                prepared_webxdc(body, account_id, &identity),
                hub_crypto::WebxdcStorageKey::for_device(device),
            ),
    )
}

/// Writes the mini app instance row a DM with app metadata names, if any. The
/// first message that created the instance wins; a re-delivery only heals a
/// missing row.
fn apply_webxdc_in_write(
    write: &redb::WriteTransaction,
    webxdc: Option<&PreparedWebxdcInstance>,
    webxdc_key: Option<&hub_crypto::WebxdcStorageKey>,
    now_ms: u64,
) -> Result<(), MessageArchiveStoreError> {
    let Some(webxdc) = webxdc else {
        return Ok(());
    };
    let key = webxdc_key.ok_or(MessageArchiveStoreError::PreparedStateChanged)?;
    crate::webxdc_state::insert_instance_in_write_at(
        write,
        key,
        &crate::WebxdcInstance {
            account: webxdc.account,
            instance: webxdc.instance,
            created_by: webxdc.created_by,
            place: crate::WebxdcPlace::Dm {
                peer: webxdc.peer,
                message_delivery_id: webxdc.message_delivery_id,
            },
            salt: webxdc.salt,
            manifest_name: webxdc.manifest_name.clone(),
            icon_hash: webxdc.icon_hash,
            bundle_hash: webxdc.bundle_hash,
            bundle: crate::WebxdcBundleRef::from(&webxdc.bundle),
            next_sequence: 1,
            next_serial: 1,
            dropped_updates: 0,
            last_seen_serial: 0,
            created_at_ms: webxdc.created_at_ms,
            mode: webxdc.mode,
        },
        now_ms,
    )?;
    Ok(())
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
    if let Some(replacement) = prepared.replace_record() {
        let message = replacement.message;
        if message.direction == LocalMessageDirection::Incoming
            && crate::account_blocks::sent_while_blocked_in_write(
                write,
                message.account_id,
                message.peer_account_id,
                message.created_at_ms,
            )?
        {
            return Ok(MessageArchiveInsertOutcome::Deleted);
        }
        if super::sibling_changes::suppressed_in_write(
            write,
            message.account_id,
            message.peer_account_id,
            super::changes::author_of(message),
            message.delivery_id,
            message.created_at_ms,
            message.admitted_at_ms,
            copied,
        )? {
            super::changes::discard_pending_in_write(
                write,
                message.account_id,
                message.peer_account_id,
                message.delivery_id,
            )?;
            return Ok(MessageArchiveInsertOutcome::Deleted);
        }
        apply_replacement_in_write(write, &replacement)?;
        apply_webxdc_in_write(
            write,
            prepared.webxdc(),
            prepared.webxdc_key(),
            message.admitted_at_ms,
        )?;
        return Ok(MessageArchiveInsertOutcome::Inserted {
            archive_seq: message.archive_seq,
        });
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
        apply_webxdc_in_write(
            write,
            prepared.webxdc(),
            prepared.webxdc_key(),
            message.admitted_at_ms,
        )?;
        if let Some(plan) = prepared.pending_polls() {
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
        super::changes::author_of(message),
        message.delivery_id,
        message.created_at_ms,
        message.admitted_at_ms,
        // A clear's time floor keeps out copies of what was cleared. A message that arrives live
        // was never shown here, whatever its date: only the exact list of cleared ones, which
        // is always read, may keep it out.
        copied,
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
    if let Some(plan) = prepared.pending_polls() {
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
    write.open_table(schema::MESSAGE_ARCHIVE_RECORDS)?.insert(
        record_key(message.account_id, message.archive_seq).as_slice(),
        encoded,
    )?;
    write
        .open_table(schema::MESSAGE_ARCHIVE_CONVERSATIONS)?
        .insert(
            conversation_index_key(
                message.account_id,
                message.peer_account_id,
                message.archive_seq,
            )
            .as_slice(),
            message.delivery_id.as_bytes().as_slice(),
        )?;
    write
        .open_table(schema::MESSAGE_ARCHIVE_DELIVERIES)?
        .insert(
            delivery_index_key(message.account_id, message.delivery_id).as_slice(),
            message.archive_seq.to_be_bytes().as_slice(),
        )?;
    write.open_table(schema::MESSAGE_ARCHIVE_TIMELINE)?.insert(
        timeline_key(
            message.account_id,
            message.peer_account_id,
            message.created_at_ms,
            message.archive_seq,
        )
        .as_slice(),
        message.delivery_id.as_bytes().as_slice(),
    )?;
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
            .open_table(schema::MESSAGE_ARCHIVE_OWN_FLOORS)?
            .insert(conversation.as_slice(), message.archive_seq)?;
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
    if message.direction == LocalMessageDirection::Incoming {
        let attachment_bytes = attachments
            .iter()
            .try_fold(0_u64, |total, attachment| {
                total.checked_add(attachment.ciphertext_bytes)
            })
            .ok_or(MessageArchiveStoreError::Corrupt(
                "archive attachment size overflow",
            ))?;
        conversation_usage.add_incoming_attachments(attachment_bytes)?;
    }
    persist_conversation_usage(write, conversation, conversation_usage)?;
    persist_global_usage(write, global)?;
    if let Some(edit) = settled.edit {
        write_overlay_in_write(write, &edit)?;
    }
    if let Some(plan) = prepared.pending_reactions() {
        plan.apply_in_write(write)?;
    }
    if let Some(plan) = prepared.pending_polls() {
        plan.apply_in_write(write)?;
    }
    super::pending_cleanup::enqueue_in_write(write, message.account_id, message.delivery_id)?;
    super::pins::promote_pending_in_write(
        write,
        message.account_id,
        message.peer_account_id,
        message.delivery_id,
    )?;
    apply_webxdc_in_write(
        write,
        prepared.webxdc(),
        prepared.webxdc_key(),
        message.admitted_at_ms,
    )?;
    Ok(MessageArchiveInsertOutcome::Inserted {
        archive_seq: message.archive_seq,
    })
}

/// #182: writes an authoritative copy over a held friend copy at the same archive sequence,
/// keeping every index and the history row that already names the delivery.
fn apply_replacement_in_write(
    write: &redb::WriteTransaction,
    replacement: &PreparedRecord<'_>,
) -> Result<(), MessageArchiveStoreError> {
    let message = replacement.message;
    let key = record_key(message.account_id, message.archive_seq);
    let previous = {
        let records = write.open_table(schema::MESSAGE_ARCHIVE_RECORDS)?;
        let Some(previous) = records.get(key.as_slice())? else {
            return Err(MessageArchiveStoreError::PreparedStateChanged);
        };
        previous.value().to_vec()
    };
    let previous_len = previous.len();
    let previous = decode_record(message.account_id, message.archive_seq, &previous)?;
    if previous.delivery_id != message.delivery_id || !previous.is_friend_copy() {
        return Err(MessageArchiveStoreError::PreparedStateChanged);
    }
    let new_len = replacement.encoded.len();
    let previous_attachment_bytes = super::attachments::delivery_attachment_bytes_in_write(
        write,
        message.account_id,
        message.delivery_id,
    )?;
    let new_attachment_bytes = replacement
        .attachments
        .iter()
        .try_fold(0_u64, |total, attachment| {
            total.checked_add(attachment.ciphertext_bytes)
        })
        .ok_or(MessageArchiveStoreError::Corrupt(
            "archive attachment size overflow",
        ))?;
    super::attachments::remove_attachment_rows_in_write(
        write,
        message.account_id,
        message.delivery_id,
    )?;
    if previous.created_at_ms != message.created_at_ms {
        let mut timeline = write.open_table(schema::MESSAGE_ARCHIVE_TIMELINE)?;
        timeline.remove(
            timeline_key(
                message.account_id,
                message.peer_account_id,
                previous.created_at_ms,
                previous.archive_seq,
            )
            .as_slice(),
        )?;
        timeline.insert(
            timeline_key(
                message.account_id,
                message.peer_account_id,
                message.created_at_ms,
                message.archive_seq,
            )
            .as_slice(),
            message.delivery_id.as_bytes().as_slice(),
        )?;
    }
    write
        .open_table(schema::MESSAGE_ARCHIVE_RECORDS)?
        .insert(key.as_slice(), replacement.encoded)?;
    super::attachments::insert_attachment_rows_in_write(
        write,
        message.account_id,
        message.peer_account_id,
        message.delivery_id,
        message.direction,
        replacement.attachments,
    )?;
    let mut global = load_global_usage_in_write(write)?;
    global.bytes = adjust_usage_bytes(global.bytes, previous_len, new_len)?;
    // M1: the replacement may carry the newest admission, and the audit requires the global
    // allocator metadata to cover every record's admission time.
    global.last_admitted_at_ms = global.last_admitted_at_ms.max(message.admitted_at_ms);
    let conversation = conversation_key(message.account_id, message.peer_account_id);
    let mut conversation_usage = load_conversation_usage_in_write(write, conversation)?;
    conversation_usage.bytes = adjust_usage_bytes(conversation_usage.bytes, previous_len, new_len)?;
    let old_incoming = previous.direction == LocalMessageDirection::Incoming;
    let new_incoming = message.direction == LocalMessageDirection::Incoming;
    conversation_usage.incoming_attachment_bytes = adjust_usage_u64(
        conversation_usage.incoming_attachment_bytes,
        if old_incoming {
            previous_attachment_bytes
        } else {
            0
        },
        if new_incoming {
            new_attachment_bytes
        } else {
            0
        },
    )?;
    persist_conversation_usage(write, conversation, conversation_usage)?;
    persist_global_usage(write, global)?;
    Ok(())
}

fn adjust_usage_bytes(
    held: u64,
    previous_len: usize,
    new_len: usize,
) -> Result<u64, MessageArchiveStoreError> {
    let previous_len = u64::try_from(previous_len)
        .map_err(|_| MessageArchiveStoreError::Corrupt("archive record size overflow"))?;
    let new_len = u64::try_from(new_len)
        .map_err(|_| MessageArchiveStoreError::Corrupt("archive record size overflow"))?;
    adjust_usage_u64(held, previous_len, new_len)
}

fn adjust_usage_u64(held: u64, previous: u64, new: u64) -> Result<u64, MessageArchiveStoreError> {
    held.saturating_sub(previous)
        .checked_add(new)
        .ok_or(MessageArchiveStoreError::Corrupt("archive usage overflow"))
}

fn apply_prepared_existing_in_write(
    write: &redb::WriteTransaction,
    expected: &ArchivedMessage,
    expected_encoded: &[u8],
) -> Result<MessageArchiveInsertOutcome, MessageArchiveStoreError> {
    let delivery_key = delivery_index_key(expected.account_id, expected.delivery_id);
    let deliveries = write.open_table(schema::MESSAGE_ARCHIVE_DELIVERIES)?;
    let Some(sequence) = deliveries.get(delivery_key.as_slice())? else {
        return Err(MessageArchiveStoreError::PreparedStateChanged);
    };
    let archive_seq = decode_sequence(sequence.value())?;
    drop(sequence);
    drop(deliveries);
    if archive_seq != expected.archive_seq {
        return Err(MessageArchiveStoreError::PreparedStateChanged);
    }
    let key = record_key(expected.account_id, archive_seq);
    let records = write.open_table(schema::MESSAGE_ARCHIVE_RECORDS)?;
    let value = records
        .get(key.as_slice())?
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
    let Some(sequence) = deliveries.get(delivery_index_key(account_id, delivery_id).as_slice())?
    else {
        return Ok(None);
    };
    let archive_seq = decode_sequence(sequence.value())?;
    let value = records
        .get(record_key(account_id, archive_seq).as_slice())?
        .ok_or(MessageArchiveStoreError::Corrupt(
            "delivery index record is missing",
        ))?;
    let encoded = value.value().to_vec();
    let existing = decode_record(account_id, archive_seq, &encoded)?;
    Ok(Some((existing, encoded)))
}

/// Refuses an admission whose delivery is archived as anything but this very message, sealed by
/// this device. DH-2: the packet id is the carrier's, not the message's: a sibling's copy of
/// the same delivery that came in another packet is this very message.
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
        && existing.created_at_ms == identity.created_at_ms;
    if !selectors_match || !body.matches(device, existing)? {
        return Err(MessageArchiveStoreError::DeliveryConflict);
    }
    Ok(())
}

/// Seals `body` with this device's key as the record taking the archive's next sequence.
#[expect(
    clippy::too_many_arguments,
    reason = "one sealed record binds its device, account, identity, body, usage, time and origin"
)]
fn seal_new_record(
    device: &DeviceKeyBundle,
    account_id: AccountId,
    identity: ArchiveIdentity,
    body: &ArchiveBody<'_>,
    global: GlobalUsage,
    admitted_at_ms: u64,
    origin: ArchivedMessageOrigin,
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
        origin,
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
        &write.open_table(schema::MESSAGE_ARCHIVE_DELIVERIES)?,
        &write.open_table(schema::MESSAGE_ARCHIVE_RECORDS)?,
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
        ArchivedMessageOrigin::Delivered,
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
/// the whole canonical body it seals, extension region included, and the
/// delivery it answers, which the record keeps beside the sealed body. A DM
/// with text seals its [`DirectMessage`]; one that carries files (test round
/// 1, T29h) its [`DirectMessageAttachments`], whose files also go to the
/// audience index (R-FRIEND-3).
struct ArchiveBody<'plaintext> {
    sealed: Cow<'plaintext, [u8]>,
    reply_to: Option<DeliveryId>,
    kind: ArchivedMessageBody,
    attachments: Vec<ArchivedAttachmentRef>,
    /// Note 33, S3: the instance metadata and bundle a DM with app metadata names, and the
    /// instance's mode and carried state (Yapps contract 4.2).
    webxdc: Option<ArchiveWebxdc>,
}

/// A DM's app metadata, its bundle file, its mode, and its carried state with the device that
/// imported it.
type ArchiveWebxdc = (
    hub_core::webxdc::WebxdcAppMeta,
    hub_core::direct_message::DirectMessageAttachment,
    Option<hub_core::webxdc_records::AppMode>,
    Option<(
        hub_core::webxdc_records::AppCarryRef,
        hub_core::ids::DeviceId,
    )>,
);

impl ArchiveBody<'_> {
    fn seal(
        &self,
        device: &DeviceKeyBundle,
        binding: &LocalMessageBinding,
        entropy: &mut impl EntropySource,
    ) -> Result<SealedLocalMessage, MessageArchiveStoreError> {
        Ok(seal_local_message_body(
            device,
            binding,
            &self.sealed,
            entropy,
        )?)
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
        let opened = open_local_message_body(device, &binding, &existing.sealed)?;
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
    let author = match direction {
        LocalMessageDirection::Outgoing => account_id,
        LocalMessageDirection::Incoming => peer,
    };
    let body = archive_body(
        envelope.content_type.as_str(),
        envelope.delivery_id,
        author,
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

/// The body checks every admission runs, from a packet, a mailbox copy, a sibling or a
/// friend's share: what a DM of `content_type` delivered as `delivery_id` and written by
/// `author` seals from its `plaintext`. A1: the delivery id must be the one `author`'s
/// salt in the body commits to, so no account's message is admitted under an id of the
/// other side of the conversation.
fn archive_body<'plaintext>(
    content_type: &str,
    delivery_id: DeliveryId,
    author: AccountId,
    plaintext: &'plaintext [u8],
) -> Result<ArchiveBody<'plaintext>, MessageArchiveStoreError> {
    let bound = |id_salt: &hub_core::direct_message::DeliveryIdSalt| {
        if hub_core::direct_message::dm_delivery_id(author, id_salt) == delivery_id {
            Ok(())
        } else {
            Err(MessageArchiveStoreError::DeliveryIdNotBound)
        }
    };
    // Each body's own shape check holds its text to the character limit.
    let body = match content_type {
        DIRECT_MESSAGE_CONTENT_TYPE => {
            let message = decode_canonical_body::<DirectMessage>(plaintext)
                .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?;
            bound(&message.id_salt)?;
            if message.reply_to == Some(delivery_id) {
                return Err(MessageArchiveStoreError::InvalidPlaintext);
            }
            ArchiveBody {
                sealed: Cow::Borrowed(plaintext),
                reply_to: message.reply_to,
                kind: ArchivedMessageBody::Text,
                attachments: Vec::new(),
                webxdc: None,
            }
        }
        DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE => {
            let attachments = decode_canonical_body::<DirectMessageAttachments>(plaintext)
                .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?;
            bound(&attachments.id_salt)?;
            if attachments.reply_to == Some(delivery_id) {
                return Err(MessageArchiveStoreError::InvalidPlaintext);
            }
            let webxdc = attachments.ext.app.as_ref().and_then(|app| {
                attachments
                    .attachments
                    .as_slice()
                    .iter()
                    .find(|attachment| attachment.content_id == app.content_id)
                    .map(|bundle| {
                        let carry = attachments.ext.app_carry.and_then(|carry| {
                            attachments
                                .attachments
                                .as_slice()
                                .iter()
                                .find(|file| file.content_id == carry.content_id)
                                .map(|file| (carry, file.provider_device_id))
                        });
                        (app.clone(), bundle.clone(), attachments.ext.app_mode, carry)
                    })
            });
            ArchiveBody {
                sealed: Cow::Borrowed(plaintext),
                reply_to: attachments.reply_to,
                kind: ArchivedMessageBody::Attachments,
                attachments: attachment_refs(&attachments),
                webxdc,
            }
        }
        DIRECT_MESSAGE_GIF_CONTENT_TYPE => {
            let gif = decode_canonical_body::<DirectMessageGif>(plaintext)
                .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?;
            bound(&gif.id_salt)?;
            if gif.reply_to == Some(delivery_id) {
                return Err(MessageArchiveStoreError::InvalidPlaintext);
            }
            ArchiveBody {
                sealed: Cow::Borrowed(plaintext),
                reply_to: gif.reply_to,
                kind: ArchivedMessageBody::Gif,
                attachments: Vec::new(),
                webxdc: None,
            }
        }
        _ => return Err(MessageArchiveStoreError::InvalidEnvelope),
    };
    if body.sealed.len() > MAX_LOCAL_MESSAGE_BYTES {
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

/// The instance row a DM with app metadata writes beside the DM: the sender is
/// its creator, the other account of the conversation its peer.
fn prepared_webxdc(
    body: &ArchiveBody<'_>,
    account_id: AccountId,
    identity: &ArchiveIdentity,
) -> Option<PreparedWebxdcInstance> {
    let (app, bundle, mode, carry) = body.webxdc.clone()?;
    let created_by = match identity.direction {
        LocalMessageDirection::Outgoing => account_id,
        LocalMessageDirection::Incoming => identity.peer_account_id,
    };
    let mode = crate::WebxdcMode {
        carry: carry.map(|(carry, device)| crate::WebxdcCarry {
            source: crate::WebxdcCarrySource::Attachment {
                content_id: carry.content_id,
            },
            hash: carry.hash,
            size: carry.size,
            author_account: created_by,
            author_device: device,
            applied: false,
        }),
        ..crate::WebxdcMode::of(mode.unwrap_or_default())
    };
    Some(PreparedWebxdcInstance {
        account: account_id,
        instance: app.instance,
        created_by,
        mode,
        peer: identity.peer_account_id,
        message_delivery_id: identity.delivery_id,
        salt: app.salt,
        manifest_name: app.manifest_name.as_str().to_owned(),
        icon_hash: app.icon_hash,
        bundle_hash: app.bundle_hash,
        bundle,
        created_at_ms: identity.created_at_ms,
    })
}
