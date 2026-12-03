//! Runtime-only selection of a current device's already-owned removal packet.
//! This grants no generic traffic, friendship, unknown account, or new event.
use crate::{AcceptFriendRequestError, HubApp};
use hub_core::{
    codec::decode_canonical_body,
    friend::{FRIEND_DECISION_CONTENT_TYPE, FriendDecisionPayload},
    ids::AccountId,
    wire::{FriendDecisionKind, PacketKind, PayloadClass},
};
use hub_crypto::DeviceKeyBundle;
use std::collections::BTreeMap;

pub(crate) fn is_owned_pending_removal(
    app: &HubApp,
    device: &DeviceKeyBundle,
    account: AccountId,
    delivery: &hub_store::OutboxDelivery,
) -> Result<bool, AcceptFriendRequestError> {
    is_owned_pending_removal_with_projection(app, device, account, delivery, None)
}

pub(crate) fn is_owned_pending_removal_with_projection(
    app: &HubApp,
    device: &DeviceKeyBundle,
    account: AccountId,
    delivery: &hub_store::OutboxDelivery,
    projection: Option<&hub_core::account_view::AccountViewCheckpoint>,
) -> Result<bool, AcceptFriendRequestError> {
    if !is_owned_removal_candidate(account, device, delivery) {
        return Ok(false);
    }
    let authority = app.current_manifest_authority(account)?;
    let loaded;
    let checkpoint = match projection {
        Some(checkpoint) => checkpoint,
        None => {
            loaded = app.friend_view(account, crate::SettleWait::Wait)?.0;
            loaded.checkpoint()
        }
    };
    owned_removal_with(app, device, account, delivery, &authority, checkpoint)
}

/// Never-brick R6: whether `delivery` is this device's pending friend removal by its own sealed
/// payload. Only a removal may end unsent after its lifetime: an acceptance keeps trying, since
/// the peer may need it to complete the friendship. Anything unreadable counts as no removal.
pub(crate) fn is_removal_payload(
    app: &HubApp,
    device: &DeviceKeyBundle,
    account: AccountId,
    delivery: &hub_store::OutboxDelivery,
) -> bool {
    if !is_owned_removal_candidate(account, device, delivery) {
        return false;
    }
    let envelope = &delivery.envelope;
    let Ok(Some(source)) = app.store().outbox().payload_source(envelope.delivery_id) else {
        return false;
    };
    let Ok(sealed) = hub_crypto::SealedOutboxPayload::decode(&source) else {
        return false;
    };
    let Ok(plaintext) =
        hub_crypto::open_outbox_payload(device, account, envelope.delivery_id, &sealed)
    else {
        return false;
    };
    decode_canonical_body::<FriendDecisionPayload>(&plaintext).is_ok_and(|payload| {
        payload.decision_kind == FriendDecisionKind::REMOVED
            && payload
                .validate_for_accounts(account, envelope.to_account)
                .is_ok()
    })
}

/// Whether `delivery`'s envelope alone can be this device's pending removal.
fn is_owned_removal_candidate(
    account: AccountId,
    device: &DeviceKeyBundle,
    delivery: &hub_store::OutboxDelivery,
) -> bool {
    let envelope = &delivery.envelope;
    !(delivery.state != hub_store::OutboxState::Pending
        || envelope.from_account != account
        || envelope.from_device != device.device_id()
        || envelope.from_device_generation != device.generation()
        || envelope.to_account == account
        || envelope.kind != PacketKind::FRIEND_DECISION
        || envelope.content_type.as_str() != FRIEND_DECISION_CONTENT_TYPE
        || envelope.schema_version != 1
        || envelope.payload_class != PayloadClass::INLINE)
}

fn owned_removal_with(
    app: &HubApp,
    device: &DeviceKeyBundle,
    account: AccountId,
    delivery: &hub_store::OutboxDelivery,
    authority: &crate::CurrentManifestAuthority,
    checkpoint: &hub_core::account_view::AccountViewCheckpoint,
) -> Result<bool, AcceptFriendRequestError> {
    let envelope = &delivery.envelope;
    if !authority
        .manifest()
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .any(|entry| {
            entry.device_id == device.device_id()
                && entry.device_generation == device.generation()
                && entry.signing_public_key == device.signing_key().public_key()
                && entry.encryption_public_key == device.encryption_key().public_key()
        })
    {
        return Ok(false);
    }
    if checkpoint.snapshot.id_body.manifest.manifest_id != authority.manifest().manifest_id {
        return Ok(false);
    }
    let Some(source) = app.store().outbox().payload_source(envelope.delivery_id)? else {
        return Ok(false);
    };
    let sealed = hub_crypto::SealedOutboxPayload::decode(&source)?;
    let plaintext =
        hub_crypto::open_outbox_payload(device, account, envelope.delivery_id, &sealed)?;
    let payload = decode_canonical_body::<FriendDecisionPayload>(&plaintext)?;
    if payload.decision_kind != FriendDecisionKind::REMOVED
        || payload
            .validate_for_accounts(account, envelope.to_account)
            .is_err()
    {
        return Ok(false);
    }
    let Ok(target) = payload.target_event() else {
        return Ok(false);
    };
    let body = &target.unsigned.id_body;
    if body.author_device_id != device.device_id()
        || body.author_device_generation != device.generation()
    {
        return Ok(false);
    }
    let selector = hub_viewbase::RelationshipLaneSelector {
        event_account: account,
        peer_account: envelope.to_account,
        device_id: device.device_id(),
        device_generation: device.generation(),
    };
    let Some(lane) = app
        .store()
        .relationships()
        .load_lane_recent(account, selector)?
    else {
        return Ok(false);
    };
    if !lane.events.iter().any(|stored| stored == target) {
        return Ok(false);
    }
    let reduced = hub_viewbase::reduce_relationship_lane(hub_viewbase::RelationshipLaneInput {
        selector,
        governance: authority.governance(),
        events: &lane.events,
        freeze_openings: &[],
        manifests: authority.catalog(),
    })?;
    Ok(reduced.accepted().iter().any(|stored| stored == target))
}
/// Visits `account`'s Pending deliveries until `visit` finds what it looks for. At most 10000
/// Pending in 100-row pages, including pages concurrently drained: concurrent churn is never
/// chased indefinitely.
pub(crate) fn find_pending<T>(
    app: &HubApp,
    account: AccountId,
    mut visit: impl FnMut(hub_store::OutboxDelivery) -> Result<Option<T>, AcceptFriendRequestError>,
) -> Result<Option<T>, AcceptFriendRequestError> {
    let mut cursor = None;
    for _ in 0..100 {
        let (page, next) = app
            .store()
            .outbox()
            .pending_account_page(account, cursor, 100)?;
        if page.len() > 100 || next.is_some_and(|next| cursor.is_some_and(|old| next <= old)) {
            return Err(AcceptFriendRequestError::PendingRequestUnavailable);
        }
        if page.is_empty() && next.is_none() {
            break;
        }
        cursor = next;
        for delivery in page {
            if let Some(found) = visit(delivery)? {
                return Ok(Some(found));
            }
        }
        if cursor.is_none() {
            break;
        }
    }
    Ok(None)
}

#[cfg(test)]
pub(crate) fn owned_removals(
    app: &HubApp,
    device: &DeviceKeyBundle,
    account: AccountId,
) -> Result<BTreeMap<AccountId, hub_core::ids::DeliveryId>, AcceptFriendRequestError> {
    let (view, _) = app.friend_view(account, crate::SettleWait::Wait)?;
    owned_removals_for_view(app, device, account, view.checkpoint())
}

/// [`owned_removals`] against a view its caller already has, so a route build does not wait on
/// a relationship publication left for the network (AP-4/T8).
pub(crate) fn owned_removals_for_view(
    app: &HubApp,
    device: &DeviceKeyBundle,
    account: AccountId,
    view: &hub_core::account_view::AccountViewCheckpoint,
) -> Result<BTreeMap<AccountId, hub_core::ids::DeliveryId>, AcceptFriendRequestError> {
    let mut peers = BTreeMap::new();
    let authority = app.current_manifest_authority(account)?;
    // One bad delivery is skipped, never the whole route build; it stays Pending.
    find_pending(app, account, |delivery| {
        if !is_owned_removal_candidate(account, device, &delivery) {
            return Ok(None::<()>);
        }
        match owned_removal_with(app, device, account, &delivery, &authority, view) {
            Ok(true) => {
                peers
                    .entry(delivery.envelope.to_account)
                    .or_insert(delivery.envelope.delivery_id);
            }
            Ok(false) => {}
            Err(error) => tracing::warn!(%error, "owned removal: a pending delivery was skipped"),
        }
        Ok(None)
    })?;
    // Cap exhaustion retains only already-validated exact removal routes;
    // unknown deliveries remain Pending for a later route rebuild, never granted.
    Ok(peers)
}
