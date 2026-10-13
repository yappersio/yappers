//! Edits and deletes of archived DMs (P-MULTI-DEVICE-DM, D4).
//!
//! Only a DM's author changes it: the account that wrote it, the peer for a received DM and the
//! local account for a sent one, in the DM's own conversation. An edit keeps the newest overlay
//! by `(edited_at_ms, edit delivery)` beside the untouched record. A delete removes the record
//! with every row derived from it, its overlay included, and leaves a tombstone naming the
//! peer, the author and when, which refuses a late original, edit or copy for as long as the
//! store keeps it; a clear keeps tombstones.
//!
//! An edit or delete whose DM has not arrived waits as a pending row naming its author, at most
//! [`MAX_PENDING_CHANGES_PER_CONVERSATION`] per conversation (the oldest goes first), and when the
//! DM is admitted it applies or is dropped. An edit's text is sealed with this device's key as
//! it arrives, bound to the edit's own delivery, packet and time
//! ([`super::model::EDIT_BINDING_SEQ`]), so the same sealed text moves from a pending row to the
//! overlay unopened: applying a change never runs message crypto.
//!
//! The pending table holds two key spaces: each row by account, DM and the change's own
//! delivery, and the same rows by account, peer, arrival time and delivery, which orders a
//! conversation's rows for the bound.

use hub_core::{
    direct_message::DIRECT_MESSAGE_ATTACHMENTS_TEXT_BYTES,
    ids::{AccountId, DeliveryId, DeviceId, PacketId},
};
use hub_crypto::{
    DeviceKeyBundle, EntropySource, LocalMessageBinding, LocalMessageDirection,
    MAX_SEALED_LOCAL_MESSAGE_BYTES, SealedLocalMessage, open_local_message, seal_local_message,
};
use redb::{ReadableDatabase, ReadableTable};

use crate::{StoreError, schema};

use super::{
    codec::{
        CHECKSUM_BYTES, SliceReader, checksum, decode_direction, decode_record, direction_code,
    },
    history::{LogSubject, append_log_in_write},
    keys::{
        ACCOUNT_BYTES, DELIVERY_BYTES, conversation_key, decode_sequence, delivery_index_key,
        record_key,
    },
    model::{
        ArchivedEdit, ArchivedMessage, ArchivedMessageBody, EDIT_BINDING_SEQ,
        MessageArchiveRepository, MessageArchiveStoreError,
    },
    usage::{
        load_conversation_usage_in_write, load_global_usage_in_write, metadata_from_record,
        persist_conversation_usage, persist_global_usage, remove_record_in_write,
    },
};

/// How many edits, deletes and reactions may wait for their DMs in one conversation.
pub(crate) const MAX_PENDING_CHANGES_PER_CONVERSATION: usize = 1_024;

const VALUE_VERSION: u16 = 1;
const EDIT_CHECKSUM_CONTEXT: &str = "hub.message-archive-edit.v1";
const TOMBSTONE_CHECKSUM_CONTEXT: &str = "hub.message-archive-tombstone.v1";
const PENDING_CHECKSUM_CONTEXT: &str = "hub.message-archive-pending.v1";
const TOMBSTONE_BYTES: usize = 2 + ACCOUNT_BYTES * 2 + 8 + CHECKSUM_BYTES;
const MAX_EDIT_BYTES: usize = 2
    + DeviceId::BYTE_LEN
    + 4
    + ACCOUNT_BYTES
    + 1
    + DELIVERY_BYTES
    + PacketId::BYTE_LEN
    + 8
    + 8
    + 4
    + MAX_SEALED_LOCAL_MESSAGE_BYTES
    + CHECKSUM_BYTES;
const PENDING_EDIT_KIND: u8 = 1;
const PENDING_DELETE_KIND: u8 = 2;
const PENDING_REACTION_KIND: u8 = 3;
const PENDING_TARGET_TAG: u8 = 1;
const PENDING_ORDER_TAG: u8 = 2;
const PENDING_TARGET_KEY_BYTES: usize = 1 + ACCOUNT_BYTES + DELIVERY_BYTES * 2;
const PENDING_ORDER_KEY_BYTES: usize = 1 + ACCOUNT_BYTES * 2 + 8 + DELIVERY_BYTES;

/// An edit of the DM delivered as `target`, delivered itself as `edit_delivery_id` in packet
/// `edit_packet_id`, written by `author_account_id` at `edited_at_ms`.
pub(crate) struct EditChange<'text> {
    pub author_account_id: AccountId,
    pub peer_account_id: AccountId,
    pub target: DeliveryId,
    pub edit_delivery_id: DeliveryId,
    pub edit_packet_id: PacketId,
    pub edited_at_ms: u64,
    pub text: &'text str,
}

/// An edit whose text is sealed, ready to apply without crypto.
pub(crate) struct PreparedEdit {
    author_account_id: AccountId,
    edit: ArchivedEdit,
}

impl PreparedEdit {
    /// The history log subject the edit's row is appended under: its DM's newest edit.
    pub(super) const fn log_subject(&self) -> LogSubject {
        LogSubject::Edit {
            account_id: self.edit.account_id,
            peer_account_id: self.edit.peer_account_id,
            target: self.edit.target,
        }
    }
}

/// A delete for everyone of the DM delivered as `target`, delivered itself as
/// `delete_delivery_id`, written by `author_account_id` at `deleted_at_ms`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DeleteChange {
    pub account_id: AccountId,
    pub author_account_id: AccountId,
    pub peer_account_id: AccountId,
    pub target: DeliveryId,
    pub delete_delivery_id: DeliveryId,
    pub deleted_at_ms: u64,
    pub admitted_at_ms: u64,
}

/// What one edit or delete did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChangeOutcome {
    /// The DM is changed.
    Applied,
    /// The DM has not arrived: the change waits for it.
    Pending,
    /// Nothing changed: the DM is deleted, the change is not its author's or not of its
    /// conversation, or a newer edit is applied.
    Dropped,
}

/// A DM deleted for everyone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Tombstone {
    pub peer_account_id: AccountId,
    pub author_account_id: AccountId,
    pub deleted_at_ms: u64,
}

/// One change waiting for its DM.
enum PendingChange {
    Reaction(super::reactions::PendingReaction),
    Edit(PreparedEdit),
    Delete(DeleteChange),
}

impl PendingChange {
    fn author_account_id(&self) -> AccountId {
        match self {
            Self::Reaction(row) => row.reactor,
            Self::Edit(edit) => edit.author_account_id,
            Self::Delete(delete) => delete.author_account_id,
        }
    }

    fn peer_account_id(&self) -> AccountId {
        match self {
            Self::Reaction(row) => row.peer,
            Self::Edit(edit) => edit.edit.peer_account_id,
            Self::Delete(delete) => delete.peer_account_id,
        }
    }

    fn admitted_at_ms(&self) -> u64 {
        match self {
            Self::Reaction(row) => row.admitted_at_ms,
            Self::Edit(edit) => edit.edit.admitted_at_ms,
            Self::Delete(delete) => delete.admitted_at_ms,
        }
    }

    fn source(&self) -> DeliveryId {
        match self {
            Self::Reaction(row) => row.delivery,
            Self::Edit(edit) => edit.edit.edit_delivery_id,
            Self::Delete(delete) => delete.delete_delivery_id,
        }
    }
}

/// What the changes that waited for a DM do as it is admitted.
pub(super) struct SettledChanges {
    /// A delete of its author removed it: the DM is not archived.
    pub deleted: bool,
    /// The newest edit of its author, applied once the record is written.
    pub edit: Option<ArchivedEdit>,
}

/// The account that wrote `message`: the local account for a sent DM, the peer for a received
/// one.
pub(super) const fn author_of(message: &ArchivedMessage) -> AccountId {
    match message.direction {
        LocalMessageDirection::Outgoing => message.account_id,
        LocalMessageDirection::Incoming => message.peer_account_id,
    }
}

/// Whether `edit`, written by `author`, may change `message`: its author, in its conversation,
/// and for a DM that carries files a caption within that DM's bound.
pub(super) fn edit_fits(message: &ArchivedMessage, author: AccountId, edit: &ArchivedEdit) -> bool {
    message.peer_account_id == edit.peer_account_id
        && message.direction == edit.direction
        && author_of(message) == author
        && (message.body != ArchivedMessageBody::Attachments
            || edit.text_bytes() <= DIRECT_MESSAGE_ATTACHMENTS_TEXT_BYTES)
}

/// Seals `change`'s text with this device's key for `account_id`.
pub(crate) fn prepare_edit(
    device: &DeviceKeyBundle,
    account_id: AccountId,
    change: EditChange<'_>,
    admitted_at_ms: u64,
    entropy: &mut impl EntropySource,
) -> Result<PreparedEdit, MessageArchiveStoreError> {
    let direction = if change.author_account_id == account_id {
        LocalMessageDirection::Outgoing
    } else if change.author_account_id == change.peer_account_id {
        LocalMessageDirection::Incoming
    } else {
        return Err(MessageArchiveStoreError::InvalidEnvelope);
    };
    if account_id == change.peer_account_id
        || change.target == change.edit_delivery_id
        || change.target.as_bytes() == &[0; DELIVERY_BYTES]
        || change.edited_at_ms == 0
        || admitted_at_ms == 0
        || change.text.trim().is_empty()
    {
        return Err(MessageArchiveStoreError::InvalidPlaintext);
    }
    let binding = LocalMessageBinding::new(
        device,
        account_id,
        change.peer_account_id,
        direction,
        change.edit_delivery_id,
        change.edit_packet_id,
        change.edited_at_ms,
        admitted_at_ms,
        EDIT_BINDING_SEQ,
    );
    let sealed = seal_local_message(device, &binding, change.text.as_bytes(), entropy)?;
    Ok(PreparedEdit {
        author_account_id: change.author_account_id,
        edit: ArchivedEdit {
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
            peer_account_id: change.peer_account_id,
            direction,
            target: change.target,
            edit_delivery_id: change.edit_delivery_id,
            edit_packet_id: change.edit_packet_id,
            edited_at_ms: change.edited_at_ms,
            admitted_at_ms,
            sealed,
        },
    })
}

/// Applies `prepared` (see the module documentation).
pub(super) fn copied_edit_is_replay_in_write(
    write: &redb::WriteTransaction,
    device: &DeviceKeyBundle,
    account: AccountId,
    peer: AccountId,
    direction: LocalMessageDirection,
    body: &hub_core::dm_history::DmHistoryEdit,
) -> Result<bool, MessageArchiveStoreError> {
    let pending = write
        .open_table(schema::MESSAGE_ARCHIVE_PENDING)
        .map_err(StoreError::from)?;
    let existing = pending
        .get(pending_target_key(account, body.target, body.edit_delivery_id).as_slice())
        .map_err(StoreError::from)?
        .map(|value| decode_pending(account, body.target, value.value()))
        .transpose()?;
    let edit = match existing {
        Some(PendingChange::Edit(prepared)) => Some(prepared.edit),
        Some(_) => return Err(MessageArchiveStoreError::DeliveryConflict),
        None => write
            .open_table(schema::MESSAGE_ARCHIVE_EDITS)
            .map_err(StoreError::from)?
            .get(delivery_index_key(account, body.target).as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_edit(account, body.target, value.value()))
            .transpose()?
            .filter(|edit| edit.edit_delivery_id() == body.edit_delivery_id),
    };
    let Some(edit) = edit else {
        return Ok(false);
    };
    if edit.peer_account_id != peer
        || edit.direction != direction
        || edit.edit_packet_id != body.edit_packet_id
        || edit.edited_at_ms != body.edited_at_ms
        || open_local_message(device, &edit.binding(device)?, &edit.sealed)? != body.text.as_str()
    {
        return Err(MessageArchiveStoreError::DeliveryConflict);
    }
    Ok(true)
}

pub(super) fn discard_pending_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
) -> Result<(), MessageArchiveStoreError> {
    let _pending = take_pending_in_conversation_in_write(write, account, peer, target, false)?;
    super::pending_cleanup::enqueue_in_write(write, account, target)?;
    Ok(())
}

/// Applies `prepared` (see the module documentation).
pub(crate) fn apply_edit_in_write(
    write: &redb::WriteTransaction,
    prepared: &PreparedEdit,
) -> Result<ChangeOutcome, MessageArchiveStoreError> {
    let edit = &prepared.edit;
    if let Some(tombstone) =
        super::sibling_changes::copied_tombstone_in_write(write, edit.account_id, edit.target)?
    {
        return if tombstone.peer_account_id == edit.peer_account_id {
            Ok(ChangeOutcome::Dropped)
        } else {
            Err(MessageArchiveStoreError::DeliveryConflict)
        };
    }
    if tombstone_in_write(write, edit.account_id, edit.target)?.is_some() {
        return Ok(ChangeOutcome::Dropped);
    }
    match record_in_write(write, edit.account_id, edit.target)? {
        Some((message, _)) if edit_fits(&message, prepared.author_account_id, edit) => {
            write_overlay_in_write(write, edit)
        }
        Some(_) => Ok(ChangeOutcome::Dropped),
        None => {
            insert_pending_in_write(
                write,
                edit.account_id,
                edit.target,
                &PendingChange::Edit(PreparedEdit {
                    author_account_id: prepared.author_account_id,
                    edit: edit.clone(),
                }),
            )?;
            Ok(ChangeOutcome::Pending)
        }
    }
}

/// Applies `change` (see the module documentation).
pub(crate) fn apply_delete_in_write(
    write: &redb::WriteTransaction,
    change: &DeleteChange,
) -> Result<ChangeOutcome, MessageArchiveStoreError> {
    if change.account_id == change.peer_account_id
        || change.target == change.delete_delivery_id
        || change.deleted_at_ms == 0
        || change.admitted_at_ms == 0
        || (change.author_account_id != change.account_id
            && change.author_account_id != change.peer_account_id)
    {
        return Err(MessageArchiveStoreError::InvalidPlaintext);
    }
    if let Some(tombstone) =
        super::sibling_changes::copied_tombstone_in_write(write, change.account_id, change.target)?
    {
        return if tombstone.peer_account_id == change.peer_account_id {
            Ok(ChangeOutcome::Dropped)
        } else {
            Err(MessageArchiveStoreError::DeliveryConflict)
        };
    }
    if tombstone_in_write(write, change.account_id, change.target)?.is_some() {
        return Ok(ChangeOutcome::Dropped);
    }
    let Some((message, encoded_bytes)) = record_in_write(write, change.account_id, change.target)?
    else {
        insert_pending_in_write(
            write,
            change.account_id,
            change.target,
            &PendingChange::Delete(*change),
        )?;
        return Ok(ChangeOutcome::Pending);
    };
    if message.peer_account_id != change.peer_account_id
        || author_of(&message) != change.author_account_id
    {
        return Ok(ChangeOutcome::Dropped);
    }
    let record = metadata_from_record(&message, encoded_bytes);
    remove_record_in_write(write, &record)?;
    let mut global = load_global_usage_in_write(write)?;
    global.remove(encoded_bytes)?;
    persist_global_usage(write, global)?;
    let conversation = conversation_key(message.account_id, message.peer_account_id);
    let mut usage = load_conversation_usage_in_write(write, conversation)?;
    usage.remove(encoded_bytes)?;
    persist_conversation_usage(write, conversation, usage)?;
    take_pending_in_conversation_in_write(
        write,
        change.account_id,
        change.peer_account_id,
        change.target,
        false,
    )?;
    write_tombstone_in_write(
        write,
        change.account_id,
        change.target,
        Tombstone {
            peer_account_id: change.peer_account_id,
            author_account_id: change.author_account_id,
            deleted_at_ms: change.deleted_at_ms,
        },
    )?;
    super::pending_cleanup::enqueue_in_write(write, change.account_id, change.target)?;
    Ok(ChangeOutcome::Applied)
}

/// Settles the changes that waited for `message` as it is admitted: a tombstone or a delete of
/// its author keeps it out (the delete leaves its tombstone), and the newest edit of its author
/// is handed back for after the record is written. Matching reactions stay paired and
/// invisible until the separate prepared-settlement path authenticates them.
pub(super) fn settle_pending_in_write(
    write: &redb::WriteTransaction,
    message: &ArchivedMessage,
) -> Result<SettledChanges, MessageArchiveStoreError> {
    if tombstone_in_write(write, message.account_id, message.delivery_id)?.is_some() {
        discard_pending_in_write(
            write,
            message.account_id,
            message.peer_account_id,
            message.delivery_id,
        )?;
        return Ok(SettledChanges {
            deleted: true,
            edit: None,
        });
    }
    let author = author_of(message);
    let mut delete = None;
    let mut newest: Option<ArchivedEdit> = None;
    for pending in take_pending_in_conversation_in_write(
        write,
        message.account_id,
        message.peer_account_id,
        message.delivery_id,
        true,
    )? {
        if pending.author_account_id() != author
            || pending.peer_account_id() != message.peer_account_id
        {
            continue;
        }
        match pending {
            PendingChange::Reaction(_) => {}
            PendingChange::Delete(change) => {
                if delete.is_none() {
                    delete = Some(change);
                }
            }
            PendingChange::Edit(prepared) => {
                let fits = edit_fits(message, prepared.author_account_id, &prepared.edit);
                if fits
                    && newest
                        .as_ref()
                        .is_none_or(|kept| prepared.edit.supersedes(kept))
                {
                    newest = Some(prepared.edit);
                }
            }
        }
    }
    if let Some(change) = delete {
        discard_pending_in_write(
            write,
            message.account_id,
            message.peer_account_id,
            message.delivery_id,
        )?;
        write_tombstone_in_write(
            write,
            message.account_id,
            message.delivery_id,
            Tombstone {
                peer_account_id: message.peer_account_id,
                author_account_id: author,
                deleted_at_ms: change.deleted_at_ms,
            },
        )?;
        super::pending_cleanup::enqueue_in_write(write, message.account_id, message.delivery_id)?;
        return Ok(SettledChanges {
            deleted: true,
            edit: None,
        });
    }
    Ok(SettledChanges {
        deleted: false,
        edit: newest,
    })
}

/// Writes `edit` as its DM's overlay unless the overlay it has is newer.
pub(super) fn write_overlay_in_write(
    write: &redb::WriteTransaction,
    edit: &ArchivedEdit,
) -> Result<ChangeOutcome, MessageArchiveStoreError> {
    let key = delivery_index_key(edit.account_id, edit.target);
    let mut edits = write
        .open_table(schema::MESSAGE_ARCHIVE_EDITS)
        .map_err(StoreError::from)?;
    let current = edits
        .get(key.as_slice())
        .map_err(StoreError::from)?
        .map(|value| decode_edit(edit.account_id, edit.target, value.value()))
        .transpose()?;
    if current.is_some_and(|current| !edit.supersedes(&current)) {
        return Ok(ChangeOutcome::Dropped);
    }
    edits
        .insert(key.as_slice(), encode_edit(edit)?.as_slice())
        .map_err(StoreError::from)?;
    drop(edits);
    append_log_in_write(
        write,
        LogSubject::Edit {
            account_id: edit.account_id,
            peer_account_id: edit.peer_account_id,
            target: edit.target,
        },
    )?;
    Ok(ChangeOutcome::Applied)
}

/// Writes the tombstone of `target` and its history log row.
pub(super) fn write_tombstone_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    target: DeliveryId,
    tombstone: Tombstone,
) -> Result<(), MessageArchiveStoreError> {
    write
        .open_table(schema::MESSAGE_ARCHIVE_TOMBSTONES)
        .map_err(StoreError::from)?
        .insert(
            delivery_index_key(account_id, target).as_slice(),
            encode_tombstone(tombstone).as_slice(),
        )
        .map_err(StoreError::from)?;
    append_log_in_write(
        write,
        LogSubject::Delete {
            account_id,
            peer_account_id: tombstone.peer_account_id,
            target,
        },
    )?;
    super::pending_cleanup::enqueue_in_write(write, account_id, target)?;
    Ok(())
}

pub(super) fn tombstone_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    target: DeliveryId,
) -> Result<Option<Tombstone>, MessageArchiveStoreError> {
    write
        .open_table(schema::MESSAGE_ARCHIVE_TOMBSTONES)
        .map_err(StoreError::from)?
        .get(delivery_index_key(account_id, target).as_slice())
        .map_err(StoreError::from)?
        .map(|value| decode_tombstone(value.value()))
        .transpose()
}

/// The record `account_id` archived under `delivery_id`, with its encoded size.
pub(super) fn record_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    delivery_id: DeliveryId,
) -> Result<Option<(ArchivedMessage, u64)>, MessageArchiveStoreError> {
    let sequence = write
        .open_table(schema::MESSAGE_ARCHIVE_DELIVERIES)
        .map_err(StoreError::from)?
        .get(delivery_index_key(account_id, delivery_id).as_slice())
        .map_err(StoreError::from)?
        .map(|value| decode_sequence(value.value()))
        .transpose()?;
    let Some(archive_seq) = sequence else {
        return Ok(None);
    };
    let records = write
        .open_table(schema::MESSAGE_ARCHIVE_RECORDS)
        .map_err(StoreError::from)?;
    let value = records
        .get(record_key(account_id, archive_seq).as_slice())
        .map_err(StoreError::from)?
        .ok_or(MessageArchiveStoreError::Corrupt(
            "delivery index record is missing",
        ))?;
    let message = decode_record(account_id, archive_seq, value.value())?;
    if message.delivery_id != delivery_id {
        return Err(MessageArchiveStoreError::Corrupt(
            "delivery index does not match its record",
        ));
    }
    let encoded_bytes = u64::try_from(value.value().len())
        .map_err(|_| MessageArchiveStoreError::Corrupt("archive record size overflow"))?;
    Ok(Some((message, encoded_bytes)))
}

fn pending_target_key(
    account_id: AccountId,
    target: DeliveryId,
    source: DeliveryId,
) -> [u8; PENDING_TARGET_KEY_BYTES] {
    let mut key = [0; PENDING_TARGET_KEY_BYTES];
    key[0] = PENDING_TARGET_TAG;
    key[1..1 + ACCOUNT_BYTES].copy_from_slice(account_id.as_bytes());
    key[1 + ACCOUNT_BYTES..1 + ACCOUNT_BYTES + DELIVERY_BYTES].copy_from_slice(target.as_bytes());
    key[1 + ACCOUNT_BYTES + DELIVERY_BYTES..].copy_from_slice(source.as_bytes());
    key
}

fn pending_order_key(
    account_id: AccountId,
    peer_account_id: AccountId,
    admitted_at_ms: u64,
    source: DeliveryId,
) -> [u8; PENDING_ORDER_KEY_BYTES] {
    let mut key = [0; PENDING_ORDER_KEY_BYTES];
    key[0] = PENDING_ORDER_TAG;
    key[1..1 + ACCOUNT_BYTES].copy_from_slice(account_id.as_bytes());
    key[1 + ACCOUNT_BYTES..1 + ACCOUNT_BYTES * 2].copy_from_slice(peer_account_id.as_bytes());
    key[1 + ACCOUNT_BYTES * 2..1 + ACCOUNT_BYTES * 2 + 8]
        .copy_from_slice(&admitted_at_ms.to_be_bytes());
    key[1 + ACCOUNT_BYTES * 2 + 8..].copy_from_slice(source.as_bytes());
    key
}

/// Writes `pending` for `target` in both key spaces, then drops the conversation's oldest rows
/// past [`MAX_PENDING_CHANGES_PER_CONVERSATION`].
fn insert_pending_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    target: DeliveryId,
    pending: &PendingChange,
) -> Result<(), MessageArchiveStoreError> {
    let peer_account_id = pending.peer_account_id();
    let mut table = write
        .open_table(schema::MESSAGE_ARCHIVE_PENDING)
        .map_err(StoreError::from)?;
    // A replay must retain its original arrival/order row, rather than leave an orphan order
    // key while replacing a freshly sealed duplicate under the same source delivery.
    if table
        .get(pending_target_key(account_id, target, pending.source()).as_slice())
        .map_err(StoreError::from)?
        .is_some()
    {
        return Ok(());
    }
    table
        .insert(
            pending_target_key(account_id, target, pending.source()).as_slice(),
            encode_pending(pending)?.as_slice(),
        )
        .map_err(StoreError::from)?;
    table
        .insert(
            pending_order_key(
                account_id,
                peer_account_id,
                pending.admitted_at_ms(),
                pending.source(),
            )
            .as_slice(),
            target.as_bytes().as_slice(),
        )
        .map_err(StoreError::from)?;
    let start = pending_order_key(
        account_id,
        peer_account_id,
        0,
        DeliveryId::from_bytes([0; 16]),
    );
    let end = pending_order_key(
        account_id,
        peer_account_id,
        u64::MAX,
        DeliveryId::from_bytes([u8::MAX; 16]),
    );
    let mut rows = Vec::new();
    let mut rejected = Vec::new();
    for row in table
        .range(start.as_slice()..=end.as_slice())
        .map_err(StoreError::from)?
    {
        let (key, value) = row.map_err(StoreError::from)?;
        let row = (key.value().to_vec(), value.value().to_vec());
        // A malformed order row is quarantined, not counted, and never refuses the insert.
        if row.0.len() != PENDING_ORDER_KEY_BYTES || row.1.len() != DELIVERY_BYTES {
            rejected.push(row);
        } else {
            rows.push(row);
        }
    }
    for (key, value) in &rejected {
        super::repair::quarantine_pending(write, key, value)?;
        table.remove(key.as_slice()).map_err(StoreError::from)?;
    }
    let excess = rows
        .len()
        .saturating_sub(MAX_PENDING_CHANGES_PER_CONVERSATION);
    for (key, value) in rows.into_iter().take(excess) {
        table.remove(key.as_slice()).map_err(StoreError::from)?;
        let (Ok(evicted), Ok(source)) = (
            <[u8; DELIVERY_BYTES]>::try_from(value.as_slice()),
            <[u8; DELIVERY_BYTES]>::try_from(&key[key.len() - DELIVERY_BYTES..]),
        ) else {
            continue;
        };
        table
            .remove(
                pending_target_key(
                    account_id,
                    DeliveryId::from_bytes(evicted),
                    DeliveryId::from_bytes(source),
                )
                .as_slice(),
            )
            .map_err(StoreError::from)?;
    }
    Ok(())
}

/// One pending row of a target in one conversation, with its order twin.
struct TargetPendingRow {
    target_key: Vec<u8>,
    target_value: Vec<u8>,
    order_key: Vec<u8>,
    pending: PendingChange,
}

/// A target's pending rows in one conversation, and the target's malformed or unpaired rows.
#[derive(Default)]
struct TargetPendingRows {
    rows: Vec<TargetPendingRow>,
    /// Originals for the quarantine, each with whether it is reaction ciphertext that does not
    /// decode.
    malformed: Vec<(Vec<u8>, Vec<u8>, bool)>,
}

impl TargetPendingRows {
    fn reject(&mut self, key: Vec<u8>, value: Vec<u8>, reaction: bool) {
        self.malformed.push((key, value, reaction));
    }
}

/// This conversation's pending rows for `target`, read by the target's own key. Another peer's
/// rows are left for the pending cleanup. The conversation's order rows, which
/// [`MAX_PENDING_CHANGES_PER_CONVERSATION`] caps, are read instead when the target holds more
/// rows than that (only other peers' rows can make it) or a row that does not decode, which
/// only its order twin can tie to a conversation. Nothing malformed refuses the read: this
/// conversation's malformed rows come back apart, for the caller to quarantine or skip.
fn conversation_rows_for_target(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
) -> Result<TargetPendingRows, MessageArchiveStoreError> {
    let start = pending_target_key(account, target, DeliveryId::from_bytes([0; 16]));
    let end = pending_target_key(account, target, DeliveryId::from_bytes([255; 16]));
    let mut found = TargetPendingRows::default();
    for (count, item) in table
        .range(start.as_slice()..=end.as_slice())
        .map_err(StoreError::from)?
        .enumerate()
    {
        let (key, value) = item.map_err(StoreError::from)?;
        let pending = (value.value().len() <= pending_recovery_value_bound())
            .then(|| decode_pending(account, target, value.value()).ok())
            .flatten()
            .filter(|pending| key.value().ends_with(pending.source().as_bytes()));
        let (Some(pending), true) = (pending, count < MAX_PENDING_CHANGES_PER_CONVERSATION) else {
            return conversation_rows_by_order(table, account, peer, target);
        };
        if pending.peer_account_id() != peer {
            continue;
        }
        let (key, value) = (key.value().to_vec(), value.value().to_vec());
        if !pending_row_is_paired(table, &key, &value)? {
            found.reject(key, value, false);
            continue;
        }
        let order = pending_order_key(account, peer, pending.admitted_at_ms(), pending.source());
        found.rows.push(TargetPendingRow {
            target_key: key,
            target_value: value,
            order_key: order.to_vec(),
            pending,
        });
    }
    Ok(found)
}

/// [`conversation_rows_for_target`] by the conversation's order rows.
fn conversation_rows_by_order(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
) -> Result<TargetPendingRows, MessageArchiveStoreError> {
    let start = pending_order_key(account, peer, 0, DeliveryId::from_bytes([0; 16]));
    let end = pending_order_key(account, peer, u64::MAX, DeliveryId::from_bytes([255; 16]));
    let mut found = TargetPendingRows::default();
    for item in table
        .range(start.as_slice()..=end.as_slice())
        .map_err(StoreError::from)?
    {
        let (order, marker) = item.map_err(StoreError::from)?;
        let (order, marker) = (order.value().to_vec(), marker.value().to_vec());
        if marker.len() == DELIVERY_BYTES && marker != target.as_bytes() {
            continue;
        }
        if order.len() != PENDING_ORDER_KEY_BYTES || marker.len() != DELIVERY_BYTES {
            found.reject(order, marker, false);
            continue;
        }
        let source = DeliveryId::from_bytes(
            order[PENDING_ORDER_KEY_BYTES - DELIVERY_BYTES..]
                .try_into()
                .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
        );
        let key = pending_target_key(account, target, source).to_vec();
        let value = table
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| value.value().to_vec());
        let Some(value) = value else {
            found.reject(order, marker, false);
            continue;
        };
        let checked = (value.len() <= pending_recovery_value_bound()
            && pending_row_is_paired(table, &key, &value)?)
        .then(|| decode_pending(account, target, &value).ok())
        .flatten();
        match checked {
            Some(pending)
                if pending_order_key(account, peer, pending.admitted_at_ms(), source)
                    .as_slice()
                    == order =>
            {
                found.rows.push(TargetPendingRow {
                    target_key: key,
                    target_value: value,
                    order_key: order,
                    pending,
                });
            }
            // The target row pairs with another order row: this one is the stray.
            Some(_) => found.reject(order, marker, false),
            None => {
                let reaction = pending_reaction_encoding(&value)
                    && (value.len() > pending_recovery_value_bound()
                        || decode_pending(account, target, &value).is_err());
                found.reject(key, value, reaction);
                found.reject(order, marker, false);
            }
        }
    }
    Ok(found)
}

/// Takes this conversation's pending rows for `target`. A malformed or unpaired row moves to
/// the quarantine instead of refusing the admission; with `retain_reactions`, reaction rows,
/// malformed ones included, stay for the reaction path.
fn take_pending_in_conversation_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
    retain_reactions: bool,
) -> Result<Vec<PendingChange>, MessageArchiveStoreError> {
    let mut table = write
        .open_table(schema::MESSAGE_ARCHIVE_PENDING)
        .map_err(StoreError::from)?;
    let found = conversation_rows_for_target(&table, account, peer, target)?;
    for (key, value, reaction) in &found.malformed {
        if retain_reactions && *reaction {
            continue;
        }
        super::repair::quarantine_pending(write, key, value)?;
        table.remove(key.as_slice()).map_err(StoreError::from)?;
    }
    let mut taken = Vec::with_capacity(found.rows.len());
    for row in found.rows {
        if retain_reactions && matches!(row.pending, PendingChange::Reaction(_)) {
            continue;
        }
        table
            .remove(row.target_key.as_slice())
            .map_err(StoreError::from)?;
        table
            .remove(row.order_key.as_slice())
            .map_err(StoreError::from)?;
        taken.push(row.pending);
    }
    Ok(taken)
}

pub(super) const PENDING_TARGET_PREFIX_BYTES: usize = 1 + ACCOUNT_BYTES + DELIVERY_BYTES;
pub(super) fn pending_target_prefix(account: AccountId, target: DeliveryId) -> Vec<u8> {
    pending_target_key(account, target, DeliveryId::from_bytes([0; 16]))
        [..PENDING_TARGET_PREFIX_BYTES]
        .to_vec()
}
pub(super) fn pending_recovery_value_bound() -> usize {
    MAX_EDIT_BYTES + 3 + ACCOUNT_BYTES + CHECKSUM_BYTES
}

/// Metadata only. Malformed/unpaired originals stay in place for quarantine;
/// valid foreign or terminal sources lose both key spaces in the same writer.
pub(super) fn cleanup_pending_pair_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    target: DeliveryId,
    key: &[u8],
    value: &[u8],
    keep_peer: Option<AccountId>,
) -> Result<bool, MessageArchiveStoreError> {
    let prefix = pending_target_prefix(account, target);
    if key.len() != PENDING_TARGET_KEY_BYTES
        || !key.starts_with(&prefix)
        || value.len() > pending_recovery_value_bound()
    {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let pending = decode_pending(account, target, value)?;
    if &key[PENDING_TARGET_PREFIX_BYTES..] != pending.source().as_bytes() {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let mut table = write
        .open_table(schema::MESSAGE_ARCHIVE_PENDING)
        .map_err(StoreError::from)?;
    if table
        .get(key)
        .map_err(StoreError::from)?
        .is_none_or(|stored| stored.value() != value)
        || !pending_row_is_paired(&table, key, value)?
    {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    if keep_peer == Some(pending.peer_account_id()) {
        return Ok(false);
    }
    let order = pending_order_key(
        account,
        pending.peer_account_id(),
        pending.admitted_at_ms(),
        pending.source(),
    );
    table.remove(key).map_err(StoreError::from)?;
    table.remove(order.as_slice()).map_err(StoreError::from)?;
    Ok(true)
}

pub(super) fn encode_edit(edit: &ArchivedEdit) -> Result<Vec<u8>, MessageArchiveStoreError> {
    let sealed = edit.sealed.encode()?;
    let sealed_len =
        u32::try_from(sealed.len()).map_err(|_| MessageArchiveStoreError::InvalidRecord)?;
    let mut encoded = Vec::with_capacity(MAX_EDIT_BYTES);
    encoded.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    encoded.extend_from_slice(edit.device_id.as_bytes());
    encoded.extend_from_slice(&edit.device_generation.to_be_bytes());
    encoded.extend_from_slice(edit.peer_account_id.as_bytes());
    encoded.push(direction_code(edit.direction));
    encoded.extend_from_slice(edit.edit_delivery_id.as_bytes());
    encoded.extend_from_slice(edit.edit_packet_id.as_bytes());
    encoded.extend_from_slice(&edit.edited_at_ms.to_be_bytes());
    encoded.extend_from_slice(&edit.admitted_at_ms.to_be_bytes());
    encoded.extend_from_slice(&sealed_len.to_be_bytes());
    encoded.extend_from_slice(&sealed);
    let checksum = checksum(EDIT_CHECKSUM_CONTEXT, &encoded);
    encoded.extend_from_slice(checksum.as_bytes());
    Ok(encoded)
}

/// An edit overlay of `account_id`'s DM `target`, as stored.
pub(super) fn decode_edit(
    account_id: AccountId,
    target: DeliveryId,
    encoded: &[u8],
) -> Result<ArchivedEdit, MessageArchiveStoreError> {
    if encoded.len() < 2 + CHECKSUM_BYTES || encoded.len() > MAX_EDIT_BYTES {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let body_len = encoded.len() - CHECKSUM_BYTES;
    if checksum(EDIT_CHECKSUM_CONTEXT, &encoded[..body_len]).as_bytes() != &encoded[body_len..] {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let mut reader = SliceReader::new(&encoded[..body_len]);
    if reader.u16()? != VALUE_VERSION {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let device_id = DeviceId::from_bytes(reader.array()?);
    let device_generation = reader.u32()?;
    let peer_account_id = AccountId::from_bytes(reader.array()?);
    let direction = decode_direction(reader.u8()?)?;
    let edit_delivery_id = DeliveryId::from_bytes(reader.array()?);
    let edit_packet_id = PacketId::from_bytes(reader.array()?);
    let edited_at_ms = reader.u64()?;
    let admitted_at_ms = reader.u64()?;
    let sealed_len = reader.u32()? as usize;
    if reader.remaining() != sealed_len {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let sealed = SealedLocalMessage::decode(reader.take(sealed_len)?)?;
    if device_generation == 0
        || edited_at_ms == 0
        || admitted_at_ms == 0
        || account_id == peer_account_id
        || edit_delivery_id == target
    {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    Ok(ArchivedEdit {
        account_id,
        device_id,
        device_generation,
        peer_account_id,
        direction,
        target,
        edit_delivery_id,
        edit_packet_id,
        edited_at_ms,
        admitted_at_ms,
        sealed,
    })
}

fn encode_tombstone(tombstone: Tombstone) -> Vec<u8> {
    let mut encoded = Vec::with_capacity(TOMBSTONE_BYTES);
    encoded.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    encoded.extend_from_slice(tombstone.peer_account_id.as_bytes());
    encoded.extend_from_slice(tombstone.author_account_id.as_bytes());
    encoded.extend_from_slice(&tombstone.deleted_at_ms.to_be_bytes());
    let checksum = checksum(TOMBSTONE_CHECKSUM_CONTEXT, &encoded);
    encoded.extend_from_slice(checksum.as_bytes());
    encoded
}

pub(super) fn decode_tombstone(encoded: &[u8]) -> Result<Tombstone, MessageArchiveStoreError> {
    if encoded.len() != TOMBSTONE_BYTES {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let body_len = encoded.len() - CHECKSUM_BYTES;
    if checksum(TOMBSTONE_CHECKSUM_CONTEXT, &encoded[..body_len]).as_bytes() != &encoded[body_len..]
    {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let mut reader = SliceReader::new(&encoded[..body_len]);
    if reader.u16()? != VALUE_VERSION {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let tombstone = Tombstone {
        peer_account_id: AccountId::from_bytes(reader.array()?),
        author_account_id: AccountId::from_bytes(reader.array()?),
        deleted_at_ms: reader.u64()?,
    };
    if tombstone.deleted_at_ms == 0 || reader.remaining() != 0 {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    Ok(tombstone)
}

fn encode_pending(pending: &PendingChange) -> Result<Vec<u8>, MessageArchiveStoreError> {
    let mut encoded = Vec::new();
    encoded.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    match pending {
        PendingChange::Reaction(row) => {
            encoded.push(PENDING_REACTION_KIND);
            encoded.extend_from_slice(row.reactor.as_bytes());
            encoded.extend_from_slice(row.peer.as_bytes());
            encoded.extend_from_slice(row.encoded());
        }
        PendingChange::Edit(prepared) => {
            encoded.push(PENDING_EDIT_KIND);
            encoded.extend_from_slice(prepared.author_account_id.as_bytes());
            encoded.extend_from_slice(&encode_edit(&prepared.edit)?);
        }
        PendingChange::Delete(change) => {
            encoded.push(PENDING_DELETE_KIND);
            encoded.extend_from_slice(change.author_account_id.as_bytes());
            encoded.extend_from_slice(change.peer_account_id.as_bytes());
            encoded.extend_from_slice(change.delete_delivery_id.as_bytes());
            encoded.extend_from_slice(&change.deleted_at_ms.to_be_bytes());
            encoded.extend_from_slice(&change.admitted_at_ms.to_be_bytes());
        }
    }
    let checksum = checksum(PENDING_CHECKSUM_CONTEXT, &encoded);
    encoded.extend_from_slice(checksum.as_bytes());
    Ok(encoded)
}

fn decode_pending(
    account_id: AccountId,
    target: DeliveryId,
    encoded: &[u8],
) -> Result<PendingChange, MessageArchiveStoreError> {
    if encoded.len() < 3 + ACCOUNT_BYTES + CHECKSUM_BYTES {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    if pending_reaction_encoding(encoded) && encoded.len() > MAX_PENDING_REACTION_BYTES {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let body_len = encoded.len() - CHECKSUM_BYTES;
    if checksum(PENDING_CHECKSUM_CONTEXT, &encoded[..body_len]).as_bytes() != &encoded[body_len..] {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let mut reader = SliceReader::new(&encoded[..body_len]);
    if reader.u16()? != VALUE_VERSION {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let kind = reader.u8()?;
    let author_account_id = AccountId::from_bytes(reader.array()?);
    let pending = match kind {
        PENDING_REACTION_KIND => {
            let peer = AccountId::from_bytes(reader.array()?);
            let rest = reader.remaining();
            PendingChange::Reaction(super::reactions::PendingReaction::decode(
                account_id,
                peer,
                target,
                author_account_id,
                reader.take(rest)?,
            )?)
        }
        PENDING_EDIT_KIND => {
            let rest = reader.remaining();
            let edit = decode_edit(account_id, target, reader.take(rest)?)?;
            PendingChange::Edit(PreparedEdit {
                author_account_id,
                edit,
            })
        }
        PENDING_DELETE_KIND => {
            let change = DeleteChange {
                account_id,
                author_account_id,
                peer_account_id: AccountId::from_bytes(reader.array()?),
                target,
                delete_delivery_id: DeliveryId::from_bytes(reader.array()?),
                deleted_at_ms: reader.u64()?,
                admitted_at_ms: reader.u64()?,
            };
            if reader.remaining() != 0 || change.deleted_at_ms == 0 || change.admitted_at_ms == 0 {
                return Err(MessageArchiveStoreError::InvalidRecord);
            }
            PendingChange::Delete(change)
        }
        _ => return Err(MessageArchiveStoreError::InvalidRecord),
    };
    if pending.peer_account_id() == account_id {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    Ok(pending)
}

/// The DM `account_id` and target of an edit or tombstone key.
pub(super) fn decode_change_key(
    key: &[u8],
) -> Result<(AccountId, DeliveryId), MessageArchiveStoreError> {
    if key.len() != ACCOUNT_BYTES + DELIVERY_BYTES {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let account_id = AccountId::from_bytes(
        key[..ACCOUNT_BYTES]
            .try_into()
            .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
    );
    let target = DeliveryId::from_bytes(
        key[ACCOUNT_BYTES..]
            .try_into()
            .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
    );
    Ok((account_id, target))
}

/// Whether a pending table row decodes and its other key space holds its twin.
pub(super) fn pending_row_is_paired(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    key: &[u8],
    value: &[u8],
) -> Result<bool, MessageArchiveStoreError> {
    // An order twin must name the same target and metadata, not merely an
    // existing row. This also keeps malformed payloads from sheltering an order
    // original that repair would otherwise remove without quarantine.
    if key.first() == Some(&PENDING_ORDER_TAG) && key.len() == PENDING_ORDER_KEY_BYTES {
        let (Ok(account), Ok(target), Ok(source)) = (
            <[u8; ACCOUNT_BYTES]>::try_from(&key[1..1 + ACCOUNT_BYTES]),
            <[u8; DELIVERY_BYTES]>::try_from(value),
            <[u8; DELIVERY_BYTES]>::try_from(&key[key.len() - DELIVERY_BYTES..]),
        ) else {
            return Ok(false);
        };
        let account = AccountId::from_bytes(account);
        let target = DeliveryId::from_bytes(target);
        let source = DeliveryId::from_bytes(source);
        let Some(twin) = table
            .get(pending_target_key(account, target, source).as_slice())
            .map_err(StoreError::from)?
        else {
            return Ok(false);
        };
        let Ok(pending) = decode_pending(account, target, twin.value()) else {
            return Ok(false);
        };
        return Ok(pending.source() == source
            && pending_order_key(
                account,
                pending.peer_account_id(),
                pending.admitted_at_ms(),
                source,
            )
            .as_slice()
                == key);
    }
    let twin = match key.first() {
        Some(&PENDING_TARGET_TAG) if key.len() == PENDING_TARGET_KEY_BYTES => {
            let account_id = AccountId::from_bytes(
                key[1..1 + ACCOUNT_BYTES]
                    .try_into()
                    .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
            );
            let target = DeliveryId::from_bytes(
                key[1 + ACCOUNT_BYTES..1 + ACCOUNT_BYTES + DELIVERY_BYTES]
                    .try_into()
                    .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
            );
            let Ok(pending) = decode_pending(account_id, target, value) else {
                return Ok(false);
            };
            if key[1 + ACCOUNT_BYTES + DELIVERY_BYTES..] != *pending.source().as_bytes() {
                return Ok(false);
            }
            pending_order_key(
                account_id,
                pending.peer_account_id(),
                pending.admitted_at_ms(),
                pending.source(),
            )
            .to_vec()
        }
        Some(&PENDING_ORDER_TAG) if key.len() == PENDING_ORDER_KEY_BYTES => {
            let (Ok(account), Ok(target), Ok(source)) = (
                <[u8; ACCOUNT_BYTES]>::try_from(&key[1..1 + ACCOUNT_BYTES]),
                <[u8; DELIVERY_BYTES]>::try_from(value),
                <[u8; DELIVERY_BYTES]>::try_from(&key[key.len() - DELIVERY_BYTES..]),
            ) else {
                return Ok(false);
            };
            pending_target_key(
                AccountId::from_bytes(account),
                DeliveryId::from_bytes(target),
                DeliveryId::from_bytes(source),
            )
            .to_vec()
        }
        _ => return Ok(false),
    };
    Ok(table
        .get(twin.as_slice())
        .map_err(StoreError::from)?
        .is_some_and(|twin| {
            key.first() != Some(&PENDING_TARGET_TAG)
                || twin.value() == &key[1 + ACCOUNT_BYTES..1 + ACCOUNT_BYTES + DELIVERY_BYTES]
        }))
}

impl MessageArchiveRepository<'_> {
    /// The newest edit of the DM `account_id` archived under `delivery_id`, `None` for a DM
    /// never edited or not held.
    pub fn edit(
        &self,
        account_id: AccountId,
        delivery_id: DeliveryId,
    ) -> Result<Option<ArchivedEdit>, MessageArchiveStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let edits = read
            .open_table(schema::MESSAGE_ARCHIVE_EDITS)
            .map_err(StoreError::from)?;
        edits
            .get(delivery_index_key(account_id, delivery_id).as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_edit(account_id, delivery_id, value.value()))
            .transpose()
    }
}

const MAX_PENDING_REACTION_BYTES: usize =
    3 + ACCOUNT_BYTES * 2 + CHECKSUM_BYTES + super::reactions::MAX_REACTION_VALUE_BYTES;

/// Raw kind probe is deliberately checksum-independent: corrupt reaction originals
/// are preserved for bounded quarantine, not mistaken for disposable legacy rows.
pub(super) fn pending_reaction_encoding(value: &[u8]) -> bool {
    value.get(2) == Some(&PENDING_REACTION_KIND)
}

pub(super) fn insert_pending_reaction_in_write(
    write: &redb::WriteTransaction,
    row: super::reactions::PendingReaction,
) -> Result<(), MessageArchiveStoreError> {
    let account = row.account;
    let target = row.target;
    insert_pending_in_write(write, account, target, &PendingChange::Reaction(row))
}

pub(super) struct PendingReactionSnapshot {
    pub(super) target_key: Vec<u8>,
    pub(super) target_value: Vec<u8>,
    pub(super) order_key: Vec<u8>,
    pub(super) reaction: super::reactions::PendingReaction,
}

/// This conversation's pending reactions for `target`. Wrong-conversation ciphertext is never
/// opened. A reaction row of this conversation that does not decode refuses the read: its
/// ciphertext stays in place for repair. Other malformed rows are skipped; the admission's
/// writer quarantines them.
pub(super) fn pending_reactions_for_target(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
) -> Result<Vec<PendingReactionSnapshot>, MessageArchiveStoreError> {
    let found = conversation_rows_for_target(table, account, peer, target)?;
    if found.malformed.iter().any(|(_, _, reaction)| *reaction) {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    Ok(found
        .rows
        .into_iter()
        .filter_map(|row| match row.pending {
            PendingChange::Reaction(reaction) => Some(PendingReactionSnapshot {
                target_key: row.target_key,
                target_value: row.target_value,
                order_key: row.order_key,
                reaction,
            }),
            _ => None,
        })
        .collect())
}

pub(super) fn consume_pending_reaction_snapshots(
    write: &redb::WriteTransaction,
    rows: &[PendingReactionSnapshot],
) -> Result<(), MessageArchiveStoreError> {
    let mut table = write
        .open_table(schema::MESSAGE_ARCHIVE_PENDING)
        .map_err(StoreError::from)?;
    for row in rows {
        if table
            .get(row.target_key.as_slice())
            .map_err(StoreError::from)?
            .is_none_or(|value| value.value() != row.target_value.as_slice())
            || table
                .get(row.order_key.as_slice())
                .map_err(StoreError::from)?
                .is_none_or(|value| value.value() != row.reaction.target.as_bytes())
        {
            return Err(MessageArchiveStoreError::PreparedStateChanged);
        }
    }
    for row in rows {
        table
            .remove(row.target_key.as_slice())
            .map_err(StoreError::from)?;
        table
            .remove(row.order_key.as_slice())
            .map_err(StoreError::from)?;
    }
    Ok(())
}

pub(super) fn pending_source_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    target: DeliveryId,
    source: DeliveryId,
) -> Result<bool, MessageArchiveStoreError> {
    Ok(write
        .open_table(schema::MESSAGE_ARCHIVE_PENDING)
        .map_err(StoreError::from)?
        .get(pending_target_key(account, target, source).as_slice())
        .map_err(StoreError::from)?
        .is_some())
}

#[derive(PartialEq, Eq)]
pub(super) struct PendingAuthorDeleteSnapshot {
    pub(super) target_key: Vec<u8>,
    pub(super) target_value: Vec<u8>,
    pub(super) order_key: Vec<u8>,
    pub(super) change: DeleteChange,
}
/// Inspect only delete metadata in this conversation. A valid author deletion
/// suppresses the target before reaction ciphertext is opened. Malformed rows are skipped.
pub(super) fn pending_author_delete_snapshot(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
    author: AccountId,
) -> Result<Option<PendingAuthorDeleteSnapshot>, MessageArchiveStoreError> {
    let mut selected: Option<PendingAuthorDeleteSnapshot> = None;
    for row in conversation_rows_for_target(table, account, peer, target)?.rows {
        let PendingChange::Delete(change) = row.pending else {
            continue;
        };
        // Only the exact fixed delete encoding is a proof.
        if row.target_value.len() != 3 + ACCOUNT_BYTES * 2 + DELIVERY_BYTES + 16 + CHECKSUM_BYTES
            || change.author_account_id != author
        {
            continue;
        }
        if selected
            .as_ref()
            .is_none_or(|old| change.delete_delivery_id < old.change.delete_delivery_id)
        {
            selected = Some(PendingAuthorDeleteSnapshot {
                target_key: row.target_key,
                target_value: row.target_value,
                order_key: row.order_key,
                change,
            });
        }
    }
    Ok(selected)
}
