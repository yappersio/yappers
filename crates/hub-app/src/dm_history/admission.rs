use hub_core::{
    codec::CanonicalWireError,
    dm_history::{DecodedDmHistoryEntry, DmHistoryEntry},
    ids::DeviceId,
    wire::ActivityDirection,
};
use hub_crypto::{DeviceKeyBundle, LocalMessageDirection, OsEntropy};
use hub_store::{CopiedArchiveMessage, LocalIdentity};

use super::DmHistoryError;
use crate::{HubApp, sync::AuthorizedPeerContext};

/// Where a copied history entry comes from: a live session with an authenticated sibling, or
/// an own-account mailbox packet a current sibling signed (P-SIBLING-MAILBOX-CARRIER).
#[derive(Clone, Copy)]
pub(super) enum CopySource<'a> {
    Session(&'a AuthorizedPeerContext),
    Mailbox { device: DeviceId, generation: u32 },
}

impl CopySource<'_> {
    /// The sibling device the archive names as the copy's author.
    fn sibling(self) -> (DeviceId, u32) {
        match self {
            Self::Session(context) => (context.peer_device_id(), context.peer_device_generation()),
            Self::Mailbox { device, generation } => (device, generation),
        }
    }

    /// The session's authority still holds; for a mailbox copy, its author is still a current
    /// sibling.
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
            Self::Mailbox {
                device: sibling,
                generation,
            } => super::authorization::validate_mailbox_sibling(
                app, identity, device, sibling, generation,
            ),
        }
    }
}

pub(super) async fn apply(
    app: &HubApp,
    identity: LocalIdentity,
    device: &std::sync::Arc<DeviceKeyBundle>,
    source: CopySource<'_>,
    entry: &DmHistoryEntry,
    endpoint: Option<&hub_net::IrohEndpoint>,
) -> Result<bool, DmHistoryError> {
    let decoded = match entry.decode() {
        Ok(decoded) => decoded,
        // Open wire kinds and unknown critical fields follow the core codec's skip semantics.
        Err(CanonicalWireError::Unknown(_)) => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    let archive = app.store().message_archive();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| DmHistoryError::Identity)?
        .as_millis();
    let now = u64::try_from(now).map_err(|_| DmHistoryError::Identity)?;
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
            let outcome = archive.admit_copied(
                device,
                identity.account_id(),
                CopiedArchiveMessage {
                    sibling_device_id: source.sibling().0,
                    sibling_device_generation: source.sibling().1,
                    peer_account_id: entry.peer,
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
            let mailbox_copy = if cancelled {
                pending.and_then(|delivery| {
                    delivery.mailbox_copy.map(|copy| (delivery.envelope, copy))
                })
            } else {
                None
            };
            drop(guard);
            if changed {
                app.dm_pin_cleanup_requested
                    .store(true, std::sync::atomic::Ordering::Release);
            }
            if cancelled {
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
            if let Some((envelope, copy)) = mailbox_copy {
                source.revalidate(app, identity, device)?;
                let cleaned = match endpoint {
                    Some(endpoint) => {
                        cleanup_mailbox_copy(app, identity, device, endpoint, &envelope, copy, now)
                            .await
                    }
                    None => false,
                };
                tracing::info!(
                    delivery = %crate::latency_trace::Short(delete.target.as_bytes()),
                    cleaned,
                    "dm sibling delete: mailbox cleanup completed"
                );
                source.revalidate(app, identity, device)?;
            }
            changed || cancelled
        }
        DecodedDmHistoryEntry::Read(read) => archive.apply_copied_read_at(
            identity.account_id(),
            entry.peer,
            read.through_created_at_ms,
            now,
        )?,
        DecodedDmHistoryEntry::Clear(clear) => {
            let changed = archive.apply_copied_clear_at(
                identity.account_id(),
                entry.peer,
                clear.through_created_at_ms,
                now,
            )?;
            if changed {
                app.dm_pin_cleanup_requested
                    .store(true, std::sync::atomic::Ordering::Release);
            }
            changed
        }
    };
    Ok(changed)
}

async fn cleanup_mailbox_copy(
    app: &HubApp,
    identity: LocalIdentity,
    device: &std::sync::Arc<DeviceKeyBundle>,
    endpoint: &hub_net::IrohEndpoint,
    envelope: &hub_core::packet::PacketEnvelope,
    copy: hub_store::OutboxMailboxCopyState,
    now: u64,
) -> bool {
    let destination = app
        .store()
        .hub_cards()
        .current(envelope.to_account)
        .ok()
        .flatten()
        .and_then(|cards| cards.cards().first().cloned())
        .filter(|card| card.unsigned.mailbox_service_endpoint_id == copy.mailbox_endpoint_id)
        .and_then(|card| {
            hub_net::endpoint_addr_from_hints(
                card.unsigned.mailbox_service_endpoint_id,
                &card.unsigned.mailbox_service_direct_addresses,
                &card.unsigned.mailbox_service_relay_urls,
            )
            .ok()
        })
        .or_else(|| {
            hub_net::IrohEndpointId::from_bytes(copy.mailbox_endpoint_id.as_bytes())
                .ok()
                .map(hub_net::IrohEndpointAddr::new)
        });
    let Some(destination) = destination else {
        return false;
    };
    let Ok(target) = crate::DeliveryMailboxDeleteTarget::new(
        app,
        identity.account_id(),
        envelope.to_account,
        destination,
        std::sync::Arc::clone(device),
    ) else {
        return false;
    };
    tokio::time::timeout(
        std::time::Duration::from_secs(3),
        app.delivery_retry()
            .delete_cancelled_mailbox_copy(endpoint, &target, envelope, copy, now),
    )
    .await
    .unwrap_or(false)
}
