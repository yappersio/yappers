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
//! [`MAX_PENDING_CHANGES_PER_CONVERSATION`] per conversation (the oldest goes first; this
//! account's own delete that goes leaves its tombstone, so its DM never shows, while a peer's
//! goes without leaving this account's native tombstone or own-history delete), and when the DM
//! is admitted it applies or
//! is dropped. An edit's text is sealed with this device's key as
//! it arrives, bound to the edit's own delivery, packet and time
//! ([`super::model::EDIT_BINDING_SEQ`]), so the same sealed text moves from a pending row to the
//! overlay unopened: applying a change never runs message crypto.
//!
//! The pending table holds two key spaces: each row by account, DM and the change's own
//! delivery, and the same rows by account, peer, arrival time and delivery, which orders a
//! conversation's rows for the bound.

mod blocked;
pub(super) use blocked::remove_blocked_pending_in_write;

use hub_core::{
    ids::{AccountId, DeliveryId, DeviceId, PacketId},
    limits::ALLOWED_CLOCK_SKEW_MS,
};
use hub_crypto::{
    DeviceKeyBundle, EntropySource, LocalMessageBinding, LocalMessageDirection,
    MAX_SEALED_LOCAL_MESSAGE_BYTES, SealedLocalMessage, open_local_message, seal_local_message,
};
use redb::{ReadableDatabase, ReadableTable};

use crate::schema;

use super::{
    codec::{
        CHECKSUM_BYTES, SliceReader, checksum, decode_direction, decode_record, direction_code,
    },
    history::{LogSubject, append_log_in_write},
    keys::{ACCOUNT_BYTES, DELIVERY_BYTES, decode_sequence, delivery_index_key, record_key},
    model::{
        ArchivedEdit, ArchivedMessage, EDIT_BINDING_SEQ, MessageArchiveRepository,
        MessageArchiveStoreError,
    },
    usage::{metadata_from_record, remove_record_in_write},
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
    + 8
    + CHECKSUM_BYTES;
const PENDING_EDIT_KIND: u8 = 1;
const PENDING_DELETE_KIND: u8 = 2;
const PENDING_REACTION_KIND: u8 = 3;
/// A poll vote that arrived before its definition.
pub(super) const PENDING_POLL_VOTE_KIND: u8 = 4;
/// A poll end that arrived before its definition.
pub(super) const PENDING_POLL_END_KIND: u8 = 5;
/// A poll definition that arrived before its fallback message.
pub(super) const PENDING_POLL_DEFINITION_KIND: u8 = 6;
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
    /// CLK-A17: the edit's revision of its DM.
    pub revision: u64,
    pub text: &'text str,
}

/// An edit whose text is sealed, ready to apply without crypto.
pub(crate) struct PreparedEdit {
    author_account_id: AccountId,
    edit: ArchivedEdit,
}

impl PreparedEdit {
    pub(super) fn carrier_entry(
        &self,
        history_seq: u64,
    ) -> super::model::MessageArchiveHistoryEntry {
        super::model::MessageArchiveHistoryEntry::Edit {
            history_seq,
            edit: self.edit.clone(),
        }
    }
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
pub(crate) struct Tombstone {
    pub peer_account_id: AccountId,
    pub author_account_id: AccountId,
    pub deleted_at_ms: u64,
}

/// One change waiting for its DM.
enum PendingChange {
    Reaction(super::reactions::PendingReaction),
    Poll(PendingPoll),
    Edit(PreparedEdit),
    Delete(DeleteChange),
}

impl PendingChange {
    fn author_account_id(&self) -> AccountId {
        match self {
            Self::Reaction(row) => row.reactor,
            Self::Poll(row) => row.author_account_id(),
            Self::Edit(edit) => edit.author_account_id,
            Self::Delete(delete) => delete.author_account_id,
        }
    }

    fn peer_account_id(&self) -> AccountId {
        match self {
            Self::Reaction(row) => row.peer,
            Self::Poll(row) => row.peer_account_id(),
            Self::Edit(edit) => edit.edit.peer_account_id,
            Self::Delete(delete) => delete.peer_account_id,
        }
    }

    fn admitted_at_ms(&self) -> u64 {
        match self {
            Self::Reaction(row) => row.admitted_at_ms,
            Self::Poll(row) => row.admitted_at_ms(),
            Self::Edit(edit) => edit.edit.admitted_at_ms,
            Self::Delete(delete) => delete.admitted_at_ms,
        }
    }

    fn source(&self) -> DeliveryId {
        match self {
            Self::Reaction(row) => row.delivery,
            Self::Poll(row) => row.delivery(),
            Self::Edit(edit) => edit.edit.edit_delivery_id,
            Self::Delete(delete) => delete.delete_delivery_id,
        }
    }
}

/// A poll row waiting for its fallback message or definition.
#[derive(Clone)]
pub(super) enum PendingPoll {
    Definition(PendingPollDefinition),
    Vote(PendingPollVote),
    End(PendingPollEnd),
}

impl PendingPoll {
    pub(super) const fn author_account_id(&self) -> AccountId {
        match self {
            Self::Definition(row) => row.actor,
            Self::Vote(row) => row.vote.voter,
            Self::End(row) => row.end.actor,
        }
    }

    pub(super) const fn peer_account_id(&self) -> AccountId {
        match self {
            Self::Definition(row) => row.peer,
            Self::Vote(row) => row.vote.peer_account_id,
            Self::End(row) => row.end.peer_account_id,
        }
    }

    pub(super) const fn target(&self) -> DeliveryId {
        match self {
            Self::Definition(row) => row.target,
            Self::Vote(row) => row.vote.target,
            Self::End(row) => row.end.target,
        }
    }

    pub(super) const fn admitted_at_ms(&self) -> u64 {
        match self {
            Self::Definition(row) => row.definition.admitted_at_ms,
            Self::Vote(row) => row.vote.admitted_at_ms,
            Self::End(row) => row.end.admitted_at_ms,
        }
    }

    pub(super) const fn delivery(&self) -> DeliveryId {
        match self {
            Self::Definition(row) => row.definition.delivery,
            Self::Vote(row) => row.vote.delivery,
            Self::End(row) => row.end.delivery,
        }
    }

    pub(super) const fn signed_at_ms(&self) -> u64 {
        match self {
            Self::Definition(row) => row.definition.created_at_ms,
            Self::Vote(row) => row.vote.voted_at_ms,
            Self::End(row) => row.end.ended_at_ms,
        }
    }

    pub(super) fn encoded(&self) -> Result<Vec<u8>, MessageArchiveStoreError> {
        match self {
            Self::Definition(row) => row.definition.encode(),
            Self::Vote(row) => row.vote.encode(),
            Self::End(row) => row.end.encode(),
        }
    }

    const fn kind(&self) -> u8 {
        match self {
            Self::Definition(_) => PENDING_POLL_DEFINITION_KIND,
            Self::Vote(_) => PENDING_POLL_VOTE_KIND,
            Self::End(_) => PENDING_POLL_END_KIND,
        }
    }
}

#[derive(Clone)]
pub(super) struct PendingPollDefinition {
    pub(super) peer: AccountId,
    pub(super) target: DeliveryId,
    pub(super) actor: AccountId,
    pub(super) definition: super::polls::ArchivedPollDefinition,
}

impl PendingPollDefinition {
    pub(super) fn from_prepared(
        prepared: &super::polls::PreparedPollDefinition,
    ) -> Result<Self, MessageArchiveStoreError> {
        let definition = prepared.definition().clone();
        Ok(Self {
            peer: definition.peer_account_id,
            target: definition.target,
            actor: definition.actor,
            definition,
        })
    }

    fn decode(
        account: AccountId,
        peer: AccountId,
        target: DeliveryId,
        actor: AccountId,
        encoded: &[u8],
    ) -> Result<Self, MessageArchiveStoreError> {
        let definition =
            super::polls::ArchivedPollDefinition::decode(account, peer, target, encoded)?;
        if definition.actor != actor || definition.peer_account_id != peer {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        Ok(Self {
            peer,
            target,
            actor,
            definition,
        })
    }
}

#[derive(Clone)]
pub(super) struct PendingPollVote {
    pub(super) vote: super::polls::ArchivedPollVote,
}

impl PendingPollVote {
    pub(super) fn from_prepared(
        prepared: &super::polls::PreparedPollVote,
    ) -> Result<Self, MessageArchiveStoreError> {
        Ok(Self {
            vote: prepared.vote().clone(),
        })
    }

    fn decode(
        account: AccountId,
        peer: AccountId,
        target: DeliveryId,
        voter: AccountId,
        encoded: &[u8],
    ) -> Result<Self, MessageArchiveStoreError> {
        let vote = super::polls::ArchivedPollVote::decode(account, peer, target, voter, encoded)?;
        if vote.voter != voter {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        Ok(Self { vote })
    }
}

#[derive(Clone)]
pub(super) struct PendingPollEnd {
    pub(super) end: super::polls::ArchivedPollEnd,
}

impl PendingPollEnd {
    pub(super) fn from_prepared(
        prepared: &super::polls::PreparedPollEnd,
    ) -> Result<Self, MessageArchiveStoreError> {
        Ok(Self {
            end: prepared.end().clone(),
        })
    }

    fn decode(
        account: AccountId,
        peer: AccountId,
        target: DeliveryId,
        actor: AccountId,
        encoded: &[u8],
    ) -> Result<Self, MessageArchiveStoreError> {
        let end = super::polls::ArchivedPollEnd::decode(account, peer, target, encoded)?;
        if end.actor != actor {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        Ok(Self { end })
    }
}

/// One pending poll row with both key spaces.
#[derive(Clone)]
pub(super) struct PendingPollSnapshot {
    pub(super) target_key: Vec<u8>,
    pub(super) target_value: Vec<u8>,
    pub(super) order_key: Vec<u8>,
    pub(super) poll: PendingPoll,
}

pub(super) fn insert_pending_poll_definition_in_write(
    write: &redb::WriteTransaction,
    row: PendingPollDefinition,
) -> Result<(), MessageArchiveStoreError> {
    let (account, target) = (row.definition.account_id, row.target);
    insert_pending_in_write(
        write,
        account,
        target,
        &PendingChange::Poll(PendingPoll::Definition(row)),
    )
}

pub(super) fn insert_pending_poll_vote_in_write(
    write: &redb::WriteTransaction,
    row: PendingPollVote,
) -> Result<(), MessageArchiveStoreError> {
    let (account, target) = (row.vote.account_id, row.vote.target);
    insert_pending_in_write(
        write,
        account,
        target,
        &PendingChange::Poll(PendingPoll::Vote(row)),
    )
}

pub(super) fn insert_pending_poll_end_in_write(
    write: &redb::WriteTransaction,
    row: PendingPollEnd,
) -> Result<(), MessageArchiveStoreError> {
    let (account, target) = (row.end.account_id, row.end.target);
    insert_pending_in_write(
        write,
        account,
        target,
        &PendingChange::Poll(PendingPoll::End(row)),
    )
}

/// This target's pending poll rows, by the target's own key.
pub(super) fn pending_polls_for_target(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
) -> Result<Vec<PendingPollSnapshot>, MessageArchiveStoreError> {
    let table = write.open_table(schema::MESSAGE_ARCHIVE_PENDING)?;
    let found = conversation_rows_for_target(&table, account, peer, target)?;
    Ok(found
        .rows
        .into_iter()
        .filter_map(|row| match row.pending {
            PendingChange::Poll(poll) => Some(PendingPollSnapshot {
                target_key: row.target_key,
                target_value: row.target_value,
                order_key: row.order_key,
                poll,
            }),
            _ => None,
        })
        .collect())
}

/// This target's pending poll rows from a read transaction.
pub(super) fn pending_polls_for_target_in_read(
    read: &redb::ReadTransaction,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
) -> Result<Vec<PendingPollSnapshot>, MessageArchiveStoreError> {
    let table = read.open_table(schema::MESSAGE_ARCHIVE_PENDING)?;
    let found = conversation_rows_for_target(&table, account, peer, target)?;
    Ok(found
        .rows
        .into_iter()
        .filter_map(|row| match row.pending {
            PendingChange::Poll(poll) => Some(PendingPollSnapshot {
                target_key: row.target_key,
                target_value: row.target_value,
                order_key: row.order_key,
                poll,
            }),
            _ => None,
        })
        .collect())
}

pub(super) fn consume_pending_poll_snapshot(
    write: &redb::WriteTransaction,
    row: &PendingPollSnapshot,
) -> Result<(), MessageArchiveStoreError> {
    consume_pending_poll_snapshots(write, std::slice::from_ref(row))
}

pub(super) fn pending_poll_snapshot_present(
    write: &redb::WriteTransaction,
    row: &PendingPollSnapshot,
) -> Result<bool, MessageArchiveStoreError> {
    let table = write.open_table(schema::MESSAGE_ARCHIVE_PENDING)?;
    Ok(table
        .get(row.target_key.as_slice())?
        .is_some_and(|value| value.value() == row.target_value.as_slice())
        && table
            .get(row.order_key.as_slice())?
            .is_some_and(|value| value.value() == row.poll.target().as_bytes()))
}

pub(super) fn consume_pending_poll_snapshots(
    write: &redb::WriteTransaction,
    rows: &[PendingPollSnapshot],
) -> Result<(), MessageArchiveStoreError> {
    let mut table = write.open_table(schema::MESSAGE_ARCHIVE_PENDING)?;
    for row in rows {
        if table
            .get(row.target_key.as_slice())?
            .is_none_or(|value| value.value() != row.target_value.as_slice())
            || table
                .get(row.order_key.as_slice())?
                .is_none_or(|value| value.value() != row.poll.target().as_bytes())
        {
            return Err(MessageArchiveStoreError::PreparedStateChanged);
        }
    }
    for row in rows {
        table.remove(row.target_key.as_slice())?;
        table.remove(row.order_key.as_slice())?;
    }
    Ok(())
}

/// Whether a pending row claims a poll key space.
pub(super) fn pending_poll_encoding(value: &[u8]) -> bool {
    matches!(
        value.get(2),
        Some(&PENDING_POLL_VOTE_KIND)
            | Some(&PENDING_POLL_END_KIND)
            | Some(&PENDING_POLL_DEFINITION_KIND)
    )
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

/// Whether `edit`, written by `author`, may change `message`: its author, in its conversation.
/// Any edit's text fits any DM's, a caption's bound being a plain DM's.
pub(super) fn edit_fits(message: &ArchivedMessage, author: AccountId, edit: &ArchivedEdit) -> bool {
    message.peer_account_id == edit.peer_account_id
        && message.direction == edit.direction
        && author_of(message) == author
}

/// Seals `change`'s text with this device's key for `account_id`. A peer's edit dated more than
/// `ALLOWED_CLOCK_SKEW_MS` past its admission, the bound a reaction's row keeps, is refused as
/// [`MessageArchiveStoreError::EditNotDue`]: one from the far future would win every later edit,
/// and its time could not reach the app intact. This account's own edit applies as its device
/// dated it, as its own DMs list as written: a sibling's clock may run ahead.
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
    if direction == LocalMessageDirection::Incoming
        && change.edited_at_ms > admitted_at_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS)
    {
        return Err(MessageArchiveStoreError::EditNotDue {
            due_at_ms: change.edited_at_ms - ALLOWED_CLOCK_SKEW_MS,
        });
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
            revision: change.revision,
            admitted_at_ms,
            sealed,
        },
    })
}

/// Applies `prepared` (see the module documentation).
pub(super) fn copied_edit_is_replay(
    pending: &impl ReadableTable<&'static [u8], &'static [u8]>,
    edits: &impl ReadableTable<&'static [u8], &'static [u8]>,
    device: &DeviceKeyBundle,
    account: AccountId,
    peer: AccountId,
    direction: LocalMessageDirection,
    body: &hub_core::dm_history::DmHistoryEdit,
) -> Result<bool, MessageArchiveStoreError> {
    let existing = pending
        .get(pending_target_key(account, body.target, body.edit_delivery_id).as_slice())?
        .map(|value| decode_pending(account, body.target, value.value()))
        .transpose()?;
    let edit = match existing {
        Some(PendingChange::Edit(prepared)) => Some(prepared.edit),
        Some(_) => return Err(MessageArchiveStoreError::DeliveryConflict),
        None => edits
            .get(delivery_index_key(account, body.target).as_slice())?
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
        || edit.revision != body.ext.revision.unwrap_or(0)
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
    crate::webxdc_state::delete_for_message_in_write(write, change.account_id, change.target)?;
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
    let author = author_of(message);
    // A tombstone removes a message only from the account that wrote it. A tombstone naming
    // another author is no delete of this message, whatever wrote it.
    if tombstone_in_write(write, message.account_id, message.delivery_id)?
        .is_some_and(|tombstone| tombstone.author_account_id == author)
    {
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
            PendingChange::Reaction(_) | PendingChange::Poll(_) => {}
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
    let mut edits = write.open_table(schema::MESSAGE_ARCHIVE_EDITS)?;
    let current = edits
        .get(key.as_slice())?
        .map(|value| decode_edit(edit.account_id, edit.target, value.value()))
        .transpose()?;
    if current.is_some_and(|current| !edit.supersedes(&current)) {
        return Ok(ChangeOutcome::Dropped);
    }
    edits.insert(key.as_slice(), encode_edit(edit)?.as_slice())?;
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
        .open_table(schema::MESSAGE_ARCHIVE_TOMBSTONES)?
        .insert(
            delivery_index_key(account_id, target).as_slice(),
            encode_tombstone(tombstone).as_slice(),
        )?;
    append_log_in_write(
        write,
        LogSubject::Delete {
            account_id,
            peer_account_id: tombstone.peer_account_id,
            target,
        },
    )?;
    super::pins::remove_target_in_write(write, account_id, tombstone.peer_account_id, target)?;
    super::pending_cleanup::enqueue_in_write(write, account_id, target)?;
    Ok(())
}

pub(super) fn tombstone_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    target: DeliveryId,
) -> Result<Option<Tombstone>, MessageArchiveStoreError> {
    write
        .open_table(schema::MESSAGE_ARCHIVE_TOMBSTONES)?
        .get(delivery_index_key(account_id, target).as_slice())?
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
        .open_table(schema::MESSAGE_ARCHIVE_DELIVERIES)?
        .get(delivery_index_key(account_id, delivery_id).as_slice())?
        .map(|value| decode_sequence(value.value()))
        .transpose()?;
    let Some(archive_seq) = sequence else {
        return Ok(None);
    };
    let records = write.open_table(schema::MESSAGE_ARCHIVE_RECORDS)?;
    let value = records
        .get(record_key(account_id, archive_seq).as_slice())?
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

pub(super) fn pending_target_key(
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
/// past [`MAX_PENDING_CHANGES_PER_CONVERSATION`]; a dropped delete leaves its tombstone.
fn insert_pending_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    target: DeliveryId,
    pending: &PendingChange,
) -> Result<(), MessageArchiveStoreError> {
    let peer_account_id = pending.peer_account_id();
    let mut table = write.open_table(schema::MESSAGE_ARCHIVE_PENDING)?;
    // A replay must retain its original arrival/order row, rather than leave an orphan order
    // key while replacing a freshly sealed duplicate under the same source delivery.
    if table
        .get(pending_target_key(account_id, target, pending.source()).as_slice())?
        .is_some()
    {
        return Ok(());
    }
    table.insert(
        pending_target_key(account_id, target, pending.source()).as_slice(),
        encode_pending(pending)?.as_slice(),
    )?;
    table.insert(
        pending_order_key(
            account_id,
            peer_account_id,
            pending.admitted_at_ms(),
            pending.source(),
        )
        .as_slice(),
        target.as_bytes().as_slice(),
    )?;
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
    for row in table.range(start.as_slice()..=end.as_slice())? {
        let (key, value) = row?;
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
        table.remove(key.as_slice())?;
    }
    let excess = rows
        .len()
        .saturating_sub(MAX_PENDING_CHANGES_PER_CONVERSATION);
    let mut deleted = Vec::new();
    for (key, value) in rows.into_iter().take(excess) {
        table.remove(key.as_slice())?;
        let (Ok(evicted), Ok(source)) = (
            <[u8; DELIVERY_BYTES]>::try_from(value.as_slice()),
            <[u8; DELIVERY_BYTES]>::try_from(&key[key.len() - DELIVERY_BYTES..]),
        ) else {
            continue;
        };
        let evicted = DeliveryId::from_bytes(evicted);
        let target_key = pending_target_key(account_id, evicted, DeliveryId::from_bytes(source));
        if let Some(stored) = table.remove(target_key.as_slice())?
            && let Ok(PendingChange::Delete(change)) =
                decode_pending(account_id, evicted, stored.value())
        {
            deleted.push(change);
        }
    }
    drop(table);
    // HUNT-sync: this account's own delete leaving the bound is never lost -- a late original
    // would show again -- so it becomes the tombstone it would leave once applied. A peer's
    // delete is only the peer's: it may not leave this account's native tombstone or own-history
    // `Delete` row, which every sibling would apply as the account's own delete.
    for change in deleted {
        if change.author_account_id != change.account_id {
            continue;
        }
        if tombstone_in_write(write, change.account_id, change.target)?.is_none() {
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
        }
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
    /// Originals for the quarantine, each with whether it is reaction or poll ciphertext
    /// that does not decode.
    malformed: Vec<(Vec<u8>, Vec<u8>, bool, bool)>,
}

impl TargetPendingRows {
    fn reject(&mut self, key: Vec<u8>, value: Vec<u8>, reaction: bool, poll: bool) {
        self.malformed.push((key, value, reaction, poll));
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
    for (count, item) in table.range(start.as_slice()..=end.as_slice())?.enumerate() {
        let (key, value) = item?;
        let pending = (value.value().len() <= pending_recovery_value_bound())
            .then(|| decode_pending(account, target, value.value()).ok())
            .flatten()
            .filter(|pending| key.value().ends_with(pending.source().as_bytes()));
        let (Some(pending), true) = (pending, count < MAX_PENDING_CHANGES_PER_CONVERSATION) else {
            return conversation_rows_by_order(table, account, peer, Some(target));
        };
        if pending.peer_account_id() != peer {
            continue;
        }
        let (key, value) = (key.value().to_vec(), value.value().to_vec());
        if !pending_row_is_paired(table, &key, &value)? {
            found.reject(key, value, false, false);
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
    target: Option<DeliveryId>,
) -> Result<TargetPendingRows, MessageArchiveStoreError> {
    let start = pending_order_key(account, peer, 0, DeliveryId::from_bytes([0; 16]));
    let end = pending_order_key(account, peer, u64::MAX, DeliveryId::from_bytes([255; 16]));
    let mut found = TargetPendingRows::default();
    for item in table.range(start.as_slice()..=end.as_slice())? {
        let (order, marker) = item?;
        let (order, marker) = (order.value().to_vec(), marker.value().to_vec());
        if marker.len() == DELIVERY_BYTES && target.is_some_and(|t| marker != t.as_bytes()) {
            continue;
        }
        if order.len() != PENDING_ORDER_KEY_BYTES || marker.len() != DELIVERY_BYTES {
            found.reject(order, marker, false, false);
            continue;
        }
        let target = DeliveryId::from_bytes(
            marker
                .as_slice()
                .try_into()
                .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
        );
        let source = DeliveryId::from_bytes(
            order[PENDING_ORDER_KEY_BYTES - DELIVERY_BYTES..]
                .try_into()
                .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
        );
        let key = pending_target_key(account, target, source).to_vec();
        let value = table
            .get(key.as_slice())?
            .map(|value| value.value().to_vec());
        let Some(value) = value else {
            found.reject(order, marker, false, false);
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
            Some(_) => found.reject(order, marker, false, false),
            None => {
                let reaction = pending_reaction_encoding(&value)
                    && (value.len() > pending_recovery_value_bound()
                        || decode_pending(account, target, &value).is_err());
                let poll = pending_poll_encoding(&value)
                    && (value.len() > pending_recovery_value_bound()
                        || decode_pending(account, target, &value).is_err());
                found.reject(key, value, reaction, poll);
                found.reject(order, marker, false, false);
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
    let mut table = write.open_table(schema::MESSAGE_ARCHIVE_PENDING)?;
    let found = conversation_rows_for_target(&table, account, peer, target)?;
    for (key, value, reaction, poll) in &found.malformed {
        if retain_reactions && (*reaction || *poll) {
            continue;
        }
        super::repair::quarantine_pending(write, key, value)?;
        table.remove(key.as_slice())?;
    }
    let mut taken = Vec::with_capacity(found.rows.len());
    for row in found.rows {
        if retain_reactions
            && matches!(
                row.pending,
                PendingChange::Reaction(_) | PendingChange::Poll(_)
            )
        {
            continue;
        }
        table.remove(row.target_key.as_slice())?;
        table.remove(row.order_key.as_slice())?;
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
    (MAX_EDIT_BYTES + 3 + ACCOUNT_BYTES + CHECKSUM_BYTES)
        .max(3 + ACCOUNT_BYTES * 2 + CHECKSUM_BYTES + super::polls::MAX_PENDING_POLL_BYTES)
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
    let mut table = write.open_table(schema::MESSAGE_ARCHIVE_PENDING)?;
    if table.get(key)?.is_none_or(|stored| stored.value() != value)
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
    table.remove(key)?;
    table.remove(order.as_slice())?;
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
    // CLK-A17: the revision follows the sealed text, written only when there is one, so a row
    // without it reads as revision 0, as an absent extension field does.
    if edit.revision > 0 {
        encoded.extend_from_slice(&edit.revision.to_be_bytes());
    }
    let checksum = checksum(EDIT_CHECKSUM_CONTEXT, &encoded);
    encoded.extend_from_slice(checksum.as_bytes());
    Ok(encoded)
}

/// An edit overlay of `account_id`'s DM `target`, as stored.
pub(crate) fn decode_edit(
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
    let with_revision = match reader.remaining().checked_sub(sealed_len) {
        Some(0) => false,
        Some(8) => true,
        _ => return Err(MessageArchiveStoreError::InvalidRecord),
    };
    let sealed = SealedLocalMessage::decode(reader.take(sealed_len)?)?;
    let revision = if with_revision { reader.u64()? } else { 0 };
    if with_revision && revision == 0 {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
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
        revision,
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

pub(crate) fn decode_tombstone(encoded: &[u8]) -> Result<Tombstone, MessageArchiveStoreError> {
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
        PendingChange::Poll(poll) => {
            encoded.push(poll.kind());
            encoded.extend_from_slice(poll.author_account_id().as_bytes());
            encoded.extend_from_slice(poll.peer_account_id().as_bytes());
            encoded.extend_from_slice(&poll.encoded()?);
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
    if pending_poll_encoding(encoded)
        && encoded.len()
            > 3 + ACCOUNT_BYTES * 2 + CHECKSUM_BYTES + super::polls::MAX_PENDING_POLL_BYTES
    {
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
        PENDING_POLL_DEFINITION_KIND | PENDING_POLL_VOTE_KIND | PENDING_POLL_END_KIND => {
            let peer = AccountId::from_bytes(reader.array()?);
            let rest = reader.remaining();
            let encoded = reader.take(rest)?;
            let poll = match kind {
                PENDING_POLL_DEFINITION_KIND => {
                    PendingPoll::Definition(PendingPollDefinition::decode(
                        account_id,
                        peer,
                        target,
                        author_account_id,
                        encoded,
                    )?)
                }
                PENDING_POLL_VOTE_KIND => PendingPoll::Vote(PendingPollVote::decode(
                    account_id,
                    peer,
                    target,
                    author_account_id,
                    encoded,
                )?),
                _ => PendingPoll::End(PendingPollEnd::decode(
                    account_id,
                    peer,
                    target,
                    author_account_id,
                    encoded,
                )?),
            };
            PendingChange::Poll(poll)
        }
        _ => return Err(MessageArchiveStoreError::InvalidRecord),
    };
    if pending.peer_account_id() == account_id {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    Ok(pending)
}

/// The DM `account_id` and target of an edit or tombstone key.
pub(crate) fn decode_change_key(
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
        let Some(twin) = table.get(pending_target_key(account, target, source).as_slice())? else {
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
    Ok(table.get(twin.as_slice())?.is_some_and(|twin| {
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
        let read = self.store.database().begin_read()?;
        let edits = read.open_table(schema::MESSAGE_ARCHIVE_EDITS)?;
        edits
            .get(delivery_index_key(account_id, delivery_id).as_slice())?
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
    if found.malformed.iter().any(|(_, _, reaction, _)| *reaction) {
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
    let mut table = write.open_table(schema::MESSAGE_ARCHIVE_PENDING)?;
    for row in rows {
        if table
            .get(row.target_key.as_slice())?
            .is_none_or(|value| value.value() != row.target_value.as_slice())
            || table
                .get(row.order_key.as_slice())?
                .is_none_or(|value| value.value() != row.reaction.target.as_bytes())
        {
            return Err(MessageArchiveStoreError::PreparedStateChanged);
        }
    }
    for row in rows {
        table.remove(row.target_key.as_slice())?;
        table.remove(row.order_key.as_slice())?;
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
        .open_table(schema::MESSAGE_ARCHIVE_PENDING)?
        .get(pending_target_key(account, target, source).as_slice())?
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
