//! Live sibling history admission revalidates its authenticated context before effects.
//! Mailbox own-history uses its separate atomic repository receiver. A backup file's history
//! (owner decision 2026-12-05) is the account's own log too and lands here the same way.
use hub_core::{
    codec::CanonicalWireError,
    dm_history::{DecodedDmHistoryEntry, DmHistoryEntry},
    ids::DeviceId,
    limits::ALLOWED_CLOCK_SKEW_MS,
    wire::ActivityDirection,
};
use hub_crypto::{DeviceKeyBundle, LocalMessageDirection, OsEntropy};
use hub_store::{CopiedArchiveMessage, LocalIdentity};

use super::DmHistoryError;
use crate::{HubApp, sync::AuthorizedPeerContext};

/// Live copied history retains the authenticated sibling session's current authority; a
/// backup's history names the device that sealed it, whose root-signed part this account's
/// root opened.
#[derive(Clone, Copy)]
pub(crate) enum CopySource<'a> {
    Session(&'a AuthorizedPeerContext),
    Backup {
        device_id: DeviceId,
        generation: u32,
    },
}

impl CopySource<'_> {
    /// The sibling device the archive names as the copy's author.
    fn sibling(self) -> (DeviceId, u32) {
        match self {
            Self::Session(context) => (context.peer_device_id(), context.peer_device_generation()),
            Self::Backup {
                device_id,
                generation,
            } => (device_id, generation),
        }
    }

    /// The authenticated session and its local/peer device authority still hold.
    fn revalidate(
        self,
        app: &HubApp,
        identity: LocalIdentity,
        device: &DeviceKeyBundle,
    ) -> Result<(), DmHistoryError> {
        match self {
            Self::Session(context) => {
                super::authorization::revalidate(app, identity, device, context)
            }
            // The account's root signed the part and opened it; no session can lapse.
            Self::Backup { .. } => Ok(()),
        }
    }
}

/// #182: admits one entry of a friend's shared page. Unlike a sibling's copy, the server's view
/// is inverted, only messages inside the grant's range are taken, and a friend's edit applies
/// only to a message this device holds as the friend's own or as a friend copy.
pub(crate) async fn apply_friend_entry(
    app: &HubApp,
    identity: LocalIdentity,
    device: &std::sync::Arc<DeviceKeyBundle>,
    grant: &hub_core::dm_history_share::SignedDmHistoryShareGrant,
    entry: &DmHistoryEntry,
) -> Result<bool, DmHistoryError> {
    let decoded = match entry.decode() {
        Ok(decoded) => decoded,
        Err(CanonicalWireError::Unknown(_)) => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    if entry.peer != identity.account_id() {
        // A page is about this account's conversation; another account's entry is skipped.
        return Ok(false);
    }
    let unsigned = &grant.unsigned;
    let archive = app.store().message_archive();
    let now = hub_core::time::unix_now_ms().map_err(|_| DmHistoryError::Identity)?;
    let mut entropy = OsEntropy;
    let changed: Result<bool, DmHistoryError> = match decoded {
        DecodedDmHistoryEntry::Message(message) => {
            if message.created_at_ms < unsigned.since_ms
                || message.created_at_ms > unsigned.until_ms
            {
                // Outside the approved range is a bad entry, not a bad page: skip and go on.
                return Ok(false);
            }
            let direction = match message.direction {
                ActivityDirection::SENT => LocalMessageDirection::Incoming,
                ActivityDirection::RECEIVED => LocalMessageDirection::Outgoing,
                _ => return Ok(false),
            };
            let outcome = archive.admit_friend_copy(
                device,
                identity.account_id(),
                CopiedArchiveMessage {
                    sibling_device_id: device.device_id(),
                    sibling_device_generation: device.generation(),
                    peer_account_id: unsigned.owner_account_id,
                    direction,
                    delivery_id: message.delivery_id,
                    packet_id: message.packet_id,
                    created_at_ms: message.created_at_ms,
                    content_type: message.content_type.as_str(),
                    body: message.body.as_slice(),
                },
                now,
                &mut entropy,
            )?;
            Ok(matches!(
                outcome,
                hub_store::MessageArchiveInsertOutcome::Inserted { .. }
            ))
        }
        DecodedDmHistoryEntry::Edit(mut edit) => {
            // The friend's device names the edit's direction as it sees it: its own edit is SENT
            // there and RECEIVED here, as a message's is.
            let author = match edit.ext.direction {
                Some(ActivityDirection::SENT) => Some(LocalMessageDirection::Incoming),
                Some(ActivityDirection::RECEIVED) => Some(LocalMessageDirection::Outgoing),
                None => None,
                Some(_) => return Ok(false),
            };
            edit.ext.direction = author.map(|author| match author {
                LocalMessageDirection::Incoming => ActivityDirection::RECEIVED,
                LocalMessageDirection::Outgoing => ActivityDirection::SENT,
            });
            // A friend's page may edit only the friend's own message: on this device that is an
            // incoming DM. An edit that maps to an outgoing DM would be attributed to this
            // account and could replace the account's own text, so it is refused whether the
            // target is held or only a friend copy.
            let target = archive.message(identity.account_id(), edit.target)?;
            let applies = target.is_some_and(|target| {
                target.direction() == LocalMessageDirection::Incoming
                    && author == Some(LocalMessageDirection::Incoming)
            });
            if !applies {
                return Ok(false);
            }
            archive
                .admit_copied_edit(
                    device,
                    identity.account_id(),
                    unsigned.owner_account_id,
                    &edit,
                    now,
                    &mut entropy,
                )
                .map_err(Into::into)
        }
        DecodedDmHistoryEntry::Reaction(reaction) => {
            if reaction.emojis.as_slice().is_empty()
                || !friend_target_admits(
                    &archive,
                    identity,
                    unsigned,
                    reaction.target,
                    reaction.reactor,
                )?
            {
                return Ok(false);
            }
            archive
                .admit_copied_reaction(
                    device,
                    identity.account_id(),
                    unsigned.owner_account_id,
                    &reaction,
                    now,
                    &mut entropy,
                )
                .map_err(Into::into)
        }
        DecodedDmHistoryEntry::Poll(poll) => {
            if !friend_target_admits(&archive, identity, unsigned, poll.target, poll.author)? {
                return Ok(false);
            }
            archive
                .admit_copied_poll_definition(
                    device,
                    identity.account_id(),
                    unsigned.owner_account_id,
                    &poll,
                    now,
                    &mut entropy,
                )
                .map_err(Into::into)
        }
        DecodedDmHistoryEntry::PollVote(vote) => {
            if !friend_target_admits(&archive, identity, unsigned, vote.target, vote.voter)? {
                return Ok(false);
            }
            archive
                .admit_copied_poll_vote(
                    device,
                    identity.account_id(),
                    unsigned.owner_account_id,
                    &vote,
                    now,
                    &mut entropy,
                )
                .map_err(Into::into)
        }
        DecodedDmHistoryEntry::PollEnd(end) => {
            if !friend_target_admits(&archive, identity, unsigned, end.target, end.author)? {
                return Ok(false);
            }
            archive
                .admit_copied_poll_end(
                    device,
                    identity.account_id(),
                    unsigned.owner_account_id,
                    &end,
                    now,
                    &mut entropy,
                )
                .map_err(Into::into)
        }
        // Yapps lane 2: a shared app update counts only when the sharer or this account wrote
        // it (the grant's signature binds the sharer), for an app this device holds in this
        // conversation; a removed app's tombstone refuses it in the store.
        DecodedDmHistoryEntry::AppUpdate(app_entry) => {
            let Ok(update) = app_entry.update() else {
                return Ok(false);
            };
            let Some(message) = app
                .webxdc()
                .instance(identity.account_id(), &update.instance)
                .ok()
                .flatten()
                .filter(|record| record.dm_peer() == Some(unsigned.owner_account_id))
                .and_then(|record| record.dm_delivery())
            else {
                return Ok(false);
            };
            // The app's message bounds the update as a reaction's target bounds it: inside the
            // grant, and one written as this account only into an app held as a friend copy.
            if !friend_target_admits(
                &archive,
                identity,
                unsigned,
                message,
                app_entry.author_account,
            )? {
                return Ok(false);
            }
            let outcome = app
                .store()
                .webxdc_state()
                .apply_copied_update(
                    &hub_crypto::WebxdcStorageKey::for_device(device),
                    identity.account_id(),
                    &app_entry,
                    now,
                )
                .map_err(|error| {
                    DmHistoryError::Store(hub_store::MessageArchiveStoreError::Webxdc(error))
                })?;
            let changed = matches!(outcome, hub_store::WebxdcUpdateOutcome::Inserted { .. });
            if changed {
                app.publish_webxdc_update(identity.account_id(), &update.instance);
            }
            Ok(changed)
        }
        // A share page never carries deletes, reads, pins or share decisions.
        _ => Ok(false),
    };
    // One entry this build's archive refuses is no reason to fail the whole page: skip it and
    // let the cursor move on, as the sibling DM-history session parks it.
    changed.or_else(|error| {
        if error.refuses_entry() {
            Ok(false)
        } else {
            Err(error)
        }
    })
}

/// #182: whether a friend's page may change `target` on behalf of `author`. The target must be a
/// message this device holds inside the grant's range, as the page's own messages must be. An
/// entry written as this account is taken only onto a message held as this friend's copy -- the
/// history the share restores -- never onto a delivered message: there it would stand as the
/// account's own reaction, vote or poll end and sync to every sibling as such.
fn friend_target_admits(
    archive: &hub_store::MessageArchiveRepository<'_>,
    identity: LocalIdentity,
    grant: &hub_core::dm_history_share::DmHistoryShareGrantUnsigned,
    target: hub_core::ids::DeliveryId,
    author: hub_core::ids::AccountId,
) -> Result<bool, DmHistoryError> {
    if author != identity.account_id() && author != grant.owner_account_id {
        return Ok(false);
    }
    let Some(message) = archive.message(identity.account_id(), target)? else {
        return Ok(false);
    };
    if message.peer_account_id() != grant.owner_account_id
        || message.created_at_ms() < grant.since_ms
        || message.created_at_ms() > grant.until_ms
    {
        return Ok(false);
    }
    Ok(author != identity.account_id() || message.is_friend_copy())
}

pub(crate) async fn apply_entry(
    app: &HubApp,
    identity: LocalIdentity,
    device: &std::sync::Arc<DeviceKeyBundle>,
    source: CopySource<'_>,
    entry: &DmHistoryEntry,
) -> Result<bool, DmHistoryError> {
    let decoded = match entry.decode() {
        Ok(decoded) => decoded,
        // Open wire kinds and unknown critical fields follow the core codec's skip semantics.
        Err(CanonicalWireError::Unknown(_)) => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    let archive = app.store().message_archive();
    let now = hub_core::time::unix_now_ms().map_err(|_| DmHistoryError::Identity)?;
    let mut entropy = OsEntropy;
    let changed = match decoded {
        DecodedDmHistoryEntry::Reaction(reaction) => {
            if reaction.reactor != identity.account_id() && reaction.reactor != entry.peer {
                return Err(DmHistoryError::InvalidPage("reaction by an outsider"));
            }
            archive.admit_copied_reaction(
                device,
                identity.account_id(),
                entry.peer,
                &reaction,
                now,
                &mut entropy,
            )?
        }
        DecodedDmHistoryEntry::Message(message) => {
            let direction = match message.direction {
                ActivityDirection::SENT => LocalMessageDirection::Outgoing,
                ActivityDirection::RECEIVED => LocalMessageDirection::Incoming,
                _ => return Err(DmHistoryError::InvalidPage("message of no direction")),
            };
            let copied = CopiedArchiveMessage {
                sibling_device_id: source.sibling().0,
                sibling_device_generation: source.sibling().1,
                peer_account_id: entry.peer,
                direction,
                delivery_id: message.delivery_id,
                packet_id: message.packet_id,
                created_at_ms: message.created_at_ms,
                content_type: message.content_type.as_str(),
                body: message.body.as_slice(),
            };
            // #182: any origin mark is a copy, including a value this build does not know;
            // only an absent origin is a delivered message.
            let outcome = if message.ext.origin.is_some() {
                archive.admit_friend_copy(
                    device,
                    identity.account_id(),
                    copied,
                    now,
                    &mut entropy,
                )?
            } else {
                archive.admit_copied(device, identity.account_id(), copied, now, &mut entropy)?
            };
            matches!(
                outcome,
                hub_store::MessageArchiveInsertOutcome::Inserted { .. }
            )
        }
        DecodedDmHistoryEntry::Edit(edit) => archive.admit_copied_edit(
            device,
            identity.account_id(),
            entry.peer,
            &edit,
            now,
            &mut entropy,
        )?,
        DecodedDmHistoryEntry::Poll(poll) => {
            if poll.author != identity.account_id() && poll.author != entry.peer {
                return Err(DmHistoryError::InvalidPage("poll by an outsider"));
            }
            archive.admit_copied_poll_definition(
                device,
                identity.account_id(),
                entry.peer,
                &poll,
                now,
                &mut entropy,
            )?
        }
        DecodedDmHistoryEntry::PollVote(vote) => {
            if vote.voter != identity.account_id() && vote.voter != entry.peer {
                return Err(DmHistoryError::InvalidPage("poll vote by an outsider"));
            }
            archive.admit_copied_poll_vote(
                device,
                identity.account_id(),
                entry.peer,
                &vote,
                now,
                &mut entropy,
            )?
        }
        DecodedDmHistoryEntry::PollEnd(end) => {
            if end.author != identity.account_id() && end.author != entry.peer {
                return Err(DmHistoryError::InvalidPage("poll end by an outsider"));
            }
            archive.admit_copied_poll_end(
                device,
                identity.account_id(),
                entry.peer,
                &end,
                now,
                &mut entropy,
            )?
        }
        DecodedDmHistoryEntry::Delete(delete) => {
            let lock = app
                .delivery_lock(delete.target)
                .ok_or(DmHistoryError::Identity)?;
            let guard = lock.lock().await;
            source.revalidate(app, identity, device)?;
            let pending = app.store().outbox().get(delete.target)?;
            if pending.as_ref().is_some_and(|delivery| {
                delivery.envelope.from_account != identity.account_id()
                    || delivery.envelope.to_account != entry.peer
            }) {
                return Err(hub_store::OutboxStoreError::EnvelopeMismatch.into());
            }
            let (changed, cancelled) = archive
                .admit_copied_delete_and_cancel_pending(
                    identity.account_id(),
                    entry.peer,
                    &delete,
                    now,
                )
                .map_err(|error| match error {
                    hub_store::MessageArchiveStoreError::Outbox(error) => {
                        DmHistoryError::Outbox(*error)
                    }
                    error => DmHistoryError::Store(error),
                })?;
            drop(guard);
            if changed {
                app.request_dm_pin_cleanup();
            }
            if cancelled {
                app.dm_delivery_settled(delete.target);
                let _ = app.publish_state_invalidation(
                    identity.account_id(),
                    [crate::StateInvalidationScope::Delivery {
                        peer_account_id: entry.peer,
                        delivery_id: delete.target,
                    }],
                );
            }
            if changed || cancelled {
                // Cleanup may be cancelled or fail; the already committed deletion remains visible.
                app.notify_dm_history_changed(identity.account_id());
                let _ = app.publish_state_invalidation(
                    identity.account_id(),
                    [
                        crate::StateInvalidationScope::Conversation {
                            peer_account_id: entry.peer,
                        },
                        crate::StateInvalidationScope::Activity,
                    ],
                );
            }
            changed || cancelled
        }
        DecodedDmHistoryEntry::Read(read) => {
            let moved = archive.apply_copied_read_at(
                identity.account_id(),
                entry.peer,
                read.through_created_at_ms,
                now,
            )?;
            if moved {
                app.read_elsewhere(
                    identity.account_id(),
                    crate::ReadElsewhere::Direct {
                        peer_account_id: entry.peer,
                    },
                );
            }
            moved
        }
        // The account's own Space read positions: adopted as account sync's are; they publish
        // their own invalidations, so the DM history needs no nudge.
        DecodedDmHistoryEntry::SpaceReads(reads) => {
            if entry.peer != identity.account_id() {
                return Err(DmHistoryError::InvalidPage("space reads about a contact"));
            }
            // A fault leaves the positions to account sync, which carries them too.
            if let Err(error) = crate::scoped_room::adopt_sibling_reads(
                app,
                &crate::sibling_wake::read_positions(&reads),
            ) {
                tracing::debug!(?error, "dm history: Space reads adoption deferred");
            }
            false
        }
        DecodedDmHistoryEntry::Pin(pin) => {
            if pin.actor != identity.account_id() && pin.actor != entry.peer {
                return Err(DmHistoryError::InvalidPage("pin by an outsider"));
            }
            archive.apply_pin(
                identity.account_id(),
                entry.peer,
                pin.target,
                pin.pinned,
                pin.changed_at_ms
                    .min(now.saturating_add(ALLOWED_CLOCK_SKEW_MS)),
                pin.pin_delivery_id,
                pin.actor,
            )? == hub_store::PinOutcome::Applied
        }
        DecodedDmHistoryEntry::ShareDecision(decision) => {
            let changed = app
                .store()
                .admit_dm_history_share_decision(identity.account_id(), entry.peer, &decision)
                .map_err(|error| {
                    DmHistoryError::Store(hub_store::MessageArchiveStoreError::from(error))
                })?;
            if changed {
                let _ = app.publish_state_invalidation(
                    identity.account_id(),
                    [crate::StateInvalidationScope::DmHistoryShare {
                        peer_account_id: entry.peer,
                    }],
                );
            }
            changed
        }
        DecodedDmHistoryEntry::AppUpdate(app_entry) => {
            // Yapps lane 2: either side of the conversation, never a third account.
            if app_entry.author_account != identity.account_id()
                && app_entry.author_account != entry.peer
            {
                return Err(DmHistoryError::InvalidPage(
                    "mini app update by neither side of its conversation",
                ));
            }
            let instance = app_entry
                .update()
                .map_err(|_| DmHistoryError::InvalidPage("mini app update body"))?
                .instance;
            if app
                .webxdc()
                .instance(identity.account_id(), &instance)
                .ok()
                .flatten()
                .is_some_and(|record| record.dm_peer() != Some(entry.peer))
            {
                return Err(DmHistoryError::InvalidPage(
                    "mini app update outside its conversation",
                ));
            }
            let outcome = app
                .store()
                .webxdc_state()
                .apply_copied_update(
                    &hub_crypto::WebxdcStorageKey::for_device(device),
                    identity.account_id(),
                    &app_entry,
                    now,
                )
                .map_err(|error| {
                    DmHistoryError::Store(hub_store::MessageArchiveStoreError::Webxdc(error))
                })?;
            let changed = matches!(outcome, hub_store::WebxdcUpdateOutcome::Inserted { .. });
            if changed {
                app.publish_webxdc_update(identity.account_id(), &instance);
            }
            changed
        }
    };
    Ok(changed)
}
