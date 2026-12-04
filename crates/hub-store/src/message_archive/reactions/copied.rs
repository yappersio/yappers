//! Shared copied-reaction encryption and transactional admission (I03).

#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::*;
use crate::{MessageArchiveRepository, Store};
use hub_core::dm_history::DmHistoryReaction;

/// Prepared copied reaction; plaintext encryption runs before taking the writer.
pub(crate) struct PreparedCopiedReaction {
    row: PreparedReaction,
    account: AccountId,
    peer: AccountId,
    body: DmHistoryReaction,
}

/// Prepares one authenticated sibling reaction using the existing reaction reducer.
pub(crate) fn prepare_copied_reaction(
    store: &Store,
    device: &DeviceKeyBundle,
    account: AccountId,
    peer: AccountId,
    copied: &DmHistoryReaction,
    admitted_at_ms: u64,
    entropy: &mut impl EntropySource,
) -> Result<PreparedCopiedReaction, MessageArchiveStoreError> {
    copied
        .validate_shape()
        .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?;
    let body = DirectMessageReaction {
        version: hub_core::wire::WireVersion::new(),
        target: copied.target,
        emojis: copied.emojis.clone(),
        revision: copied.revision,
        ext: copied.ext.clone(),
    };
    let row = prepare_reaction(
        store,
        device,
        ReactionChange {
            account,
            peer,
            reactor: copied.reactor,
            delivery: copied.reaction_delivery_id,
            reacted_at_ms: copied.reacted_at_ms,
            body: &body,
        },
        admitted_at_ms,
        entropy,
    )?;
    Ok(PreparedCopiedReaction {
        row,
        account,
        peer,
        body: copied.clone(),
    })
}

/// Checks current block history and applies or queues the prepared reaction atomically.
pub(crate) fn apply_copied_reaction_in_write(
    write: &redb::WriteTransaction,
    prepared: &PreparedCopiedReaction,
) -> Result<bool, MessageArchiveStoreError> {
    let body = &prepared.body;
    if body.reactor == prepared.peer
        && crate::account_blocks::sent_while_blocked_in_write(
            write,
            prepared.account,
            prepared.peer,
            body.reacted_at_ms,
        )?
    {
        return Ok(false);
    }
    match apply_reaction_in_write(write, &prepared.row)? {
        ReactionOutcome::Applied => Ok(true),
        ReactionOutcome::MissingTarget => {
            let present = super::super::changes::pending_source_in_write(
                write,
                prepared.account,
                body.target,
                body.reaction_delivery_id,
            )?;
            queue_reaction_in_write(write, &prepared.row)?;
            Ok(!present)
        }
        ReactionOutcome::RetryPrepared => Err(MessageArchiveStoreError::PreparedStateChanged),
        _ => Ok(false),
    }
}

impl MessageArchiveRepository<'_> {
    /// Admits same-account history through the shared prepared reaction effect.
    pub fn admit_copied_reaction(
        &self,
        device: &DeviceKeyBundle,
        account: AccountId,
        peer: AccountId,
        copied: &DmHistoryReaction,
        admitted_at_ms: u64,
        entropy: &mut impl EntropySource,
    ) -> Result<bool, MessageArchiveStoreError> {
        for attempt in 0..super::super::admission::MAX_COPIED_PREPARED_ATTEMPTS {
            let prepared = prepare_copied_reaction(
                self.store,
                device,
                account,
                peer,
                copied,
                admitted_at_ms,
                entropy,
            )?;
            let write = crate::durable_write(&self.store.database())?;
            let changed = match apply_copied_reaction_in_write(&write, &prepared) {
                Err(MessageArchiveStoreError::PreparedStateChanged)
                    if attempt + 1 < super::super::admission::MAX_COPIED_PREPARED_ATTEMPTS =>
                {
                    drop(write);
                    continue;
                }
                result => result?,
            };
            write.commit()?;
            return Ok(changed);
        }
        Err(MessageArchiveStoreError::PreparedStateChanged)
    }
}
