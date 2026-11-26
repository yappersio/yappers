//! Shared prepared history effects for authenticated sibling transports (I03).
//! This composes the existing archive reducers inside the caller's transaction.

#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::{admission, reactions, sibling_changes};
use crate::{CopiedArchiveMessage, MessageArchiveInsertOutcome, MessageArchiveStoreError, Store};
use hub_core::{
    dm_history::{DecodedDmHistoryEntry, DmHistoryDelete},
    ids::{AccountId, DeliveryId, DeviceId},
    limits::ALLOWED_CLOCK_SKEW_MS,
    wire::ActivityDirection,
};
use hub_crypto::{DeviceKeyBundle, EntropySource, LocalMessageDirection};

/// #182: a sibling's copy keeps the friend-copy mark its own record carried.
fn message_origin(
    message: &hub_core::dm_history::DmHistoryMessage,
) -> super::model::ArchivedMessageOrigin {
    if message.is_friend_copy() {
        super::model::ArchivedMessageOrigin::FriendCopy
    } else {
        super::model::ArchivedMessageOrigin::Delivered
    }
}

/// Already-authenticated source scope, never a new signed or wire format.
pub(crate) struct CopiedHistorySource {
    pub(crate) account: AccountId,
    pub(crate) peer: AccountId,
    pub(crate) sibling: DeviceId,
    pub(crate) generation: u32,
    pub(crate) admitted_at_ms: u64,
}

/// Local encrypted preparation with no authority or network side effects.
pub(crate) struct PreparedCopiedHistory {
    source: CopiedHistorySource,
    effect: Effect,
}

enum Effect {
    Message(Box<admission::PreparedCopiedMessage>),
    Edit(Box<sibling_changes::PreparedCopiedEdit>),
    Reaction(Box<reactions::PreparedCopiedReaction>),
    PollDefinition(Box<super::polls::PreparedPollDefinition>),
    PollVote(Box<super::polls::PreparedPollVote>),
    PollEnd(Box<super::polls::PreparedPollEnd>),
    Pin {
        target: DeliveryId,
        pin_delivery_id: DeliveryId,
        actor: AccountId,
        pinned: bool,
        changed_at_ms: u64,
    },
    Delete(DmHistoryDelete),
    Read(u64),
    /// #182: a friend device's local share decision.
    ShareDecision(hub_core::dm_history_share::DmHistoryShareDecision),
    /// Note 33, S3: one mini app state update, by this account or its peer, with its original
    /// author (Yapps lane 2) and the receiving device's sealing key (review H4).
    AppUpdate {
        entry: hub_core::dm_history::DmHistoryAppUpdate,
        instance: hub_core::webxdc::WebxdcInstanceId,
        key: hub_crypto::WebxdcStorageKey,
    },
}

/// Durable semantic outcome; caller publishes notifications only after its commit.
pub(crate) struct CopiedHistoryCommit {
    pub(crate) changed: bool,
    pub(crate) cancelled: Option<DeliveryId>,
}

/// Prepares an understood canonical history entry through the shared effect owner.
pub(crate) fn prepare_copied_history(
    store: &Store,
    device: &DeviceKeyBundle,
    source: CopiedHistorySource,
    entry: &DecodedDmHistoryEntry,
    entropy: &mut impl EntropySource,
) -> Result<PreparedCopiedHistory, MessageArchiveStoreError> {
    prepare_copied_history_with(store, None, device, source, entry, entropy)
}

/// [`prepare_copied_history`] for a batch already writing into `write`: a message prepares
/// against that transaction's sequence and usage rather than the last commit.
pub(crate) fn prepare_copied_history_in_write(
    store: &Store,
    write: &redb::WriteTransaction,
    device: &DeviceKeyBundle,
    source: CopiedHistorySource,
    entry: &DecodedDmHistoryEntry,
    entropy: &mut impl EntropySource,
) -> Result<PreparedCopiedHistory, MessageArchiveStoreError> {
    prepare_copied_history_with(store, Some(write), device, source, entry, entropy)
}

fn prepare_copied_history_with(
    store: &Store,
    write: Option<&redb::WriteTransaction>,
    device: &DeviceKeyBundle,
    source: CopiedHistorySource,
    entry: &DecodedDmHistoryEntry,
    entropy: &mut impl EntropySource,
) -> Result<PreparedCopiedHistory, MessageArchiveStoreError> {
    super::keys::validate_conversation(source.account, source.peer)?;
    if source.admitted_at_ms == 0 || source.generation == 0 {
        return Err(MessageArchiveStoreError::InvalidHistoryRequest);
    }
    let effect = match entry {
        DecodedDmHistoryEntry::Message(message) => {
            let direction = match message.direction {
                ActivityDirection::SENT => LocalMessageDirection::Outgoing,
                ActivityDirection::RECEIVED => LocalMessageDirection::Incoming,
                _ => return Err(MessageArchiveStoreError::InvalidPlaintext),
            };
            let copied = CopiedArchiveMessage {
                sibling_device_id: source.sibling,
                sibling_device_generation: source.generation,
                peer_account_id: source.peer,
                direction,
                delivery_id: message.delivery_id,
                packet_id: message.packet_id,
                created_at_ms: message.created_at_ms,
                content_type: message.content_type.as_str(),
                body: message.body.as_slice(),
            };
            let prepared = match write {
                Some(write) => admission::prepare_copied_message_in_write(
                    store,
                    write,
                    device,
                    source.account,
                    copied,
                    source.admitted_at_ms,
                    message_origin(message),
                    entropy,
                )?,
                None => admission::prepare_copied_message(
                    store,
                    device,
                    source.account,
                    copied,
                    source.admitted_at_ms,
                    message_origin(message),
                    entropy,
                )?,
            };
            Effect::Message(Box::new(prepared))
        }
        DecodedDmHistoryEntry::Edit(edit) => {
            Effect::Edit(Box::new(sibling_changes::prepare_copied_edit(
                store,
                device,
                source.account,
                source.peer,
                edit,
                source.admitted_at_ms,
                entropy,
            )?))
        }
        DecodedDmHistoryEntry::Reaction(reaction) => {
            if reaction.reactor != source.account && reaction.reactor != source.peer {
                return Err(MessageArchiveStoreError::InvalidPlaintext);
            }
            Effect::Reaction(Box::new(reactions::prepare_copied_reaction(
                store,
                device,
                source.account,
                source.peer,
                reaction,
                source.admitted_at_ms,
                entropy,
            )?))
        }
        DecodedDmHistoryEntry::Poll(poll) => {
            if poll.author != source.account && poll.author != source.peer {
                return Err(MessageArchiveStoreError::InvalidPlaintext);
            }
            let body = hub_core::direct_message::DirectMessagePoll {
                version: hub_core::wire::WireVersion::new(),
                target: poll.target,
                question: poll.question.clone(),
                options: poll.options.clone(),
                multiple: poll.multiple,
                show_voters: poll.show_voters,
                ends_at_ms: poll.ends_at_ms,
                ext: Default::default(),
            };
            Effect::PollDefinition(Box::new(super::polls::prepare_poll_definition(
                store,
                device,
                super::polls::PollDefinitionChange {
                    account: source.account,
                    peer: source.peer,
                    actor: poll.author,
                    delivery: poll.definition_delivery_id,
                    created_at_ms: poll.created_at_ms,
                    body: &body,
                },
                source.admitted_at_ms,
                entropy,
            )?))
        }
        DecodedDmHistoryEntry::PollVote(vote) => {
            if vote.voter != source.account && vote.voter != source.peer {
                return Err(MessageArchiveStoreError::InvalidPlaintext);
            }
            let body = hub_core::direct_message::DirectMessagePollVote {
                version: hub_core::wire::WireVersion::new(),
                target: vote.target,
                choices: vote.choices,
                ext: vote.ext.clone(),
            };
            Effect::PollVote(Box::new(super::polls::prepare_poll_vote(
                store,
                device,
                super::polls::PollVoteChange {
                    account: source.account,
                    peer: source.peer,
                    voter: vote.voter,
                    delivery: vote.vote_delivery_id,
                    voted_at_ms: vote.voted_at_ms,
                    body: &body,
                },
                source.admitted_at_ms,
                entropy,
            )?))
        }
        DecodedDmHistoryEntry::PollEnd(end) => {
            if end.author != source.account && end.author != source.peer {
                return Err(MessageArchiveStoreError::InvalidPlaintext);
            }
            let body = hub_core::direct_message::DirectMessagePollEnd {
                version: hub_core::wire::WireVersion::new(),
                target: end.target,
                ext: end.ext.clone(),
            };
            Effect::PollEnd(Box::new(super::polls::prepare_poll_end(
                store,
                device,
                super::polls::PollEndChange {
                    account: source.account,
                    peer: source.peer,
                    actor: end.author,
                    delivery: end.end_delivery_id,
                    ended_at_ms: end.ended_at_ms,
                    body: &body,
                },
                source.admitted_at_ms,
                entropy,
            )?))
        }
        DecodedDmHistoryEntry::Delete(delete) => Effect::Delete(delete.clone()),
        DecodedDmHistoryEntry::Read(read) => Effect::Read(read.through_created_at_ms),
        DecodedDmHistoryEntry::Pin(pin) => {
            if (pin.actor != source.account && pin.actor != source.peer)
                || pin.target == pin.pin_delivery_id
            {
                return Err(MessageArchiveStoreError::InvalidPlaintext);
            }
            Effect::Pin {
                target: pin.target,
                pin_delivery_id: pin.pin_delivery_id,
                actor: pin.actor,
                pinned: pin.pinned,
                changed_at_ms: pin
                    .changed_at_ms
                    .min(source.admitted_at_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS)),
            }
        }
        DecodedDmHistoryEntry::ShareDecision(decision) => Effect::ShareDecision(decision.clone()),
        DecodedDmHistoryEntry::AppUpdate(entry) => {
            entry
                .validate_shape()
                .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?;
            // Only the two sides of this conversation author its app's updates.
            if entry.author_account != source.account && entry.author_account != source.peer {
                return Err(MessageArchiveStoreError::InvalidPlaintext);
            }
            let instance = entry
                .update()
                .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?
                .instance;
            if let Ok(Some(record)) = store.webxdc_state().instance(source.account, &instance)
                && record.dm_peer() != Some(source.peer)
            {
                return Err(MessageArchiveStoreError::InvalidPlaintext);
            }
            Effect::AppUpdate {
                entry: entry.clone(),
                instance,
                key: hub_crypto::WebxdcStorageKey::for_device(device),
            }
        }
        // The account's own Space read positions are adopted by the application, never here.
        DecodedDmHistoryEntry::SpaceReads(_) => {
            return Err(MessageArchiveStoreError::InvalidHistoryRequest);
        }
    };
    Ok(PreparedCopiedHistory { source, effect })
}

impl PreparedCopiedHistory {
    /// Delete target whose delivery lock must cover preparation/commit at the app boundary.
    pub(crate) fn delete_target(&self) -> Option<DeliveryId> {
        match &self.effect {
            Effect::Delete(body) => Some(body.target),
            _ => None,
        }
    }

    /// Note 33, S3: the mini app instance this effect moves.
    pub(crate) fn app_update(&self) -> Option<hub_core::webxdc::WebxdcInstanceId> {
        match &self.effect {
            Effect::AppUpdate { instance, .. } => Some(*instance),
            _ => None,
        }
    }

    /// Whether this is a read marker: once it moved the marker, the conversation's notices on
    /// this device are dismissed, as a read here dismisses them.
    pub(crate) const fn is_read(&self) -> bool {
        matches!(self.effect, Effect::Read(_))
    }
}

/// Applies exactly the live-history reducer and deletion/cancellation rules in `write`.
pub(crate) fn apply_copied_history_in_write(
    store: &Store,
    write: &redb::WriteTransaction,
    prepared: &PreparedCopiedHistory,
) -> Result<CopiedHistoryCommit, MessageArchiveStoreError> {
    let source = &prepared.source;
    let mut cancelled = None;
    let changed = match &prepared.effect {
        Effect::Message(effect) => matches!(
            admission::apply_copied_message_in_write(write, effect)?,
            MessageArchiveInsertOutcome::Inserted { .. }
        ),
        Effect::Edit(effect) => sibling_changes::apply_copied_edit_in_write(write, effect)?,
        Effect::Reaction(effect) => reactions::apply_copied_reaction_in_write(write, effect)?,
        Effect::PollDefinition(effect) => {
            let definition = effect.definition();
            if definition.actor == source.peer
                && crate::account_blocks::sent_while_blocked_in_write(
                    write,
                    source.account,
                    source.peer,
                    definition.created_at_ms,
                )?
            {
                false
            } else {
                matches!(
                    super::polls::apply_packet_poll_definition_in_write(write, effect)?,
                    super::changes::ChangeOutcome::Applied | super::changes::ChangeOutcome::Pending
                )
            }
        }
        Effect::PollVote(effect) => {
            let vote = effect.vote();
            if vote.voter == source.peer
                && crate::account_blocks::sent_while_blocked_in_write(
                    write,
                    source.account,
                    source.peer,
                    vote.voted_at_ms,
                )?
            {
                false
            } else {
                matches!(
                    super::polls::apply_packet_poll_vote_in_write(write, effect)?,
                    super::changes::ChangeOutcome::Applied | super::changes::ChangeOutcome::Pending
                )
            }
        }
        Effect::PollEnd(effect) => {
            let end = effect.end();
            if end.actor == source.peer
                && crate::account_blocks::sent_while_blocked_in_write(
                    write,
                    source.account,
                    source.peer,
                    end.ended_at_ms,
                )?
            {
                false
            } else {
                matches!(
                    super::polls::apply_packet_poll_end_in_write(write, effect)?,
                    super::changes::ChangeOutcome::Applied | super::changes::ChangeOutcome::Pending
                )
            }
        }
        Effect::Pin {
            target,
            pin_delivery_id,
            actor,
            pinned,
            changed_at_ms,
        } => {
            super::pins::apply_pin_in_write(
                write,
                source.account,
                source.peer,
                super::pins::ArchivedPin {
                    target: *target,
                    pinned: *pinned,
                    changed_at_ms: *changed_at_ms,
                    pin_delivery_id: *pin_delivery_id,
                    actor: *actor,
                },
            )? == super::pins::PinOutcome::Applied
        }
        Effect::Delete(body) => {
            let (changed, was_cancelled) = store
                .message_archive()
                .admit_copied_delete_and_cancel_pending_in_write(
                    write,
                    source.account,
                    source.peer,
                    body,
                    source.admitted_at_ms,
                )?;
            if was_cancelled {
                cancelled = Some(body.target);
            }
            changed || was_cancelled
        }
        Effect::Read(through) => {
            let max = source.admitted_at_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS);
            sibling_changes::read_through_in_write(
                write,
                source.account,
                source.peer,
                (*through).min(max),
                max,
            )?
        }
        Effect::ShareDecision(decision) => crate::dm_history_share::admit_share_decision_in_write(
            write,
            source.account,
            source.peer,
            decision,
        )
        .map_err(MessageArchiveStoreError::from)?,
        Effect::AppUpdate { entry, key, .. } => matches!(
            crate::webxdc_state::apply_copied_update_in_write(
                write,
                key,
                source.account,
                entry,
                source.admitted_at_ms,
            )?,
            crate::WebxdcUpdateOutcome::Inserted { .. }
        ),
    };
    Ok(CopiedHistoryCommit { changed, cancelled })
}
