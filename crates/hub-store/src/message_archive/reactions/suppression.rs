//! Shared read-only deletion/clear policy for archive preparation and future-message projection.
//! The original archive reducer still owns every mutation and suppression proof.

#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::*;

struct SuppressionSubject {
    account_id: AccountId,
    peer_account_id: AccountId,
    delivery_id: DeliveryId,
    author: AccountId,
    direction: LocalMessageDirection,
    created_at_ms: u64,
    admitted_at_ms: u64,
}

pub(super) fn read_reaction_suppression(
    read: &redb::ReadTransaction,
    message: &super::super::model::ArchivedMessage,
    apply_clear: bool,
) -> Result<Option<PreparedReactionSuppression>, MessageArchiveStoreError> {
    read_suppression(
        read,
        &SuppressionSubject {
            account_id: message.account_id,
            peer_account_id: message.peer_account_id,
            delivery_id: message.delivery_id,
            author: super::super::changes::author_of(message),
            direction: message.direction(),
            created_at_ms: message.created_at_ms,
            admitted_at_ms: message.admitted_at_ms,
        },
        apply_clear,
    )
}

/// Checks an authenticated incoming placeholder against the same tombstone,
/// paired pending author-delete and clear-floor rules as archive preparation.
/// Times are signed creation and original local observation, in milliseconds.
pub(crate) fn incoming_history_suppressed(
    read: &redb::ReadTransaction,
    account: AccountId,
    peer: AccountId,
    delivery: DeliveryId,
    signed_created_at_ms: u64,
    original_observed_at_ms: u64,
) -> Result<bool, MessageArchiveStoreError> {
    read_suppression(
        read,
        &SuppressionSubject {
            account_id: account,
            peer_account_id: peer,
            delivery_id: delivery,
            author: peer,
            direction: LocalMessageDirection::Incoming,
            created_at_ms: signed_created_at_ms,
            admitted_at_ms: original_observed_at_ms,
        },
        // Its notice shows in the conversation, so a clear hides it. The message itself is judged
        // when it is admitted, where the floor holds back copies only.
        true,
    )
    .map(|proof| proof.is_some())
}

fn read_suppression(
    read: &redb::ReadTransaction,
    message: &SuppressionSubject,
    apply_clear: bool,
) -> Result<Option<PreparedReactionSuppression>, MessageArchiveStoreError> {
    let key = super::super::keys::delivery_index_key(message.account_id, message.delivery_id);
    if let Some(cleared) = read
        .open_table(schema::MESSAGE_ARCHIVE_LOCAL_CLEARED_DELIVERIES)?
        .get(key.as_slice())?
    {
        if cleared.value() != message.peer_account_id.as_bytes() {
            return Err(MessageArchiveStoreError::DeliveryConflict);
        }
        return Ok(Some(PreparedReactionSuppression::LocalClear));
    }
    let native = read.open_table(schema::MESSAGE_ARCHIVE_TOMBSTONES)?;
    if let Some(value) = native.get(key.as_slice())? {
        let proof = super::super::changes::decode_tombstone(value.value())?;
        if proof.peer_account_id != message.peer_account_id
            || proof.author_account_id != message.author
        {
            return Err(MessageArchiveStoreError::DeliveryConflict);
        }
        return Ok(Some(PreparedReactionSuppression::Native(
            value.value().to_vec(),
        )));
    }
    let copied = read.open_table(schema::MESSAGE_ARCHIVE_COPIED_TOMBSTONES)?;
    if let Some(value) = copied.get(key.as_slice())? {
        let proof = super::super::sibling_changes::decode_copied_tombstone(value.value())?;
        if proof.peer_account_id != message.peer_account_id {
            return Err(MessageArchiveStoreError::DeliveryConflict);
        }
        // F1: a sibling's delete suppresses only a message of the side that wrote the deleted
        // one. PM-16: a sibling's delete of a DM arriving incoming was the peer's; written while
        // this account blocked the peer, it keeps nothing out, and the write drops it
        // (`drop_blocked_copied_delete_in_write`).
        let blocked = message.direction == LocalMessageDirection::Incoming
            && crate::account_blocks::sent_while_blocked_in(
                &read.open_table(schema::ACCOUNT_BLOCK_INTERVALS)?,
                message.account_id,
                message.peer_account_id,
                proof.deleted_at_ms,
            )?;
        if !blocked && proof.author_account_id == message.author {
            return Ok(Some(PreparedReactionSuppression::Copied(
                value.value().to_vec(),
            )));
        }
    }
    if apply_clear {
        let table = read.open_table(schema::MESSAGE_ARCHIVE_CLEAR_THROUGH_MS)?;
        if let Some(value) = table.get(
            super::super::keys::conversation_key(message.account_id, message.peer_account_id)
                .as_slice(),
        )? {
            let floor = value.value();
            if floor <= message.admitted_at_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS)
                && message.created_at_ms <= floor
            {
                return Ok(Some(PreparedReactionSuppression::Clear(floor)));
            }
        }
    }
    let pending = read.open_table(schema::MESSAGE_ARCHIVE_PENDING)?;
    Ok(super::super::changes::pending_author_delete_snapshot(
        &pending,
        message.account_id,
        message.peer_account_id,
        message.delivery_id,
        message.author,
    )?
    .map(PreparedReactionSuppression::PendingDelete))
}
