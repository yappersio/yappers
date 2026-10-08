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
use std::collections::BTreeSet;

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
    let envelope = &delivery.envelope;
    if delivery.state != hub_store::OutboxState::Pending
        || envelope.from_account != account
        || envelope.from_device != device.device_id()
        || envelope.from_device_generation != device.generation()
        || envelope.to_account == account
        || envelope.kind != PacketKind::FRIEND_DECISION
        || envelope.content_type.as_str() != FRIEND_DECISION_CONTENT_TYPE
        || envelope.schema_version != 1
        || envelope.payload_class != PayloadClass::INLINE
    {
        return Ok(false);
    }
    let authority = app.current_manifest_authority(account)?;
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
    let loaded;
    let checkpoint = match projection {
        Some(checkpoint) => checkpoint,
        None => {
            loaded = app
                .store()
                .account_views()
                .load_current_checkpoint(account)?
                .ok_or(AcceptFriendRequestError::AccountViewUnavailable)?;
            &loaded
        }
    };
    if checkpoint.snapshot.id_body.manifest.manifest_id != authority.manifest().manifest_id {
        return Ok(false);
    }
    if app.account_block(account, envelope.to_account)?.is_some() {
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
    if app
        .store()
        .relationships()
        .load_lane_quarantine(account, selector)?
        .is_some()
    {
        return Ok(false);
    }
    let Some(lane) = app.store().relationships().load_lane(account, selector)? else {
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
        quarantine: hub_viewbase::RelationshipLaneQuarantine::default(),
    })?;
    Ok(reduced.accepted().iter().any(|stored| stored == target))
}
pub(crate) fn owned_removal_peers(
    app: &HubApp,
    device: &DeviceKeyBundle,
    account: AccountId,
) -> Result<BTreeSet<AccountId>, AcceptFriendRequestError> {
    let mut peers = BTreeSet::new();
    let mut cursor = None;
    // 10000 Pending max / 100-row pages, including pages concurrently drained.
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
            if is_owned_pending_removal(app, device, account, &delivery)? {
                peers.insert(delivery.envelope.to_account);
            }
        }
        if cursor.is_none() {
            break;
        }
    }
    // Cap exhaustion retains only already-validated exact removal routes;
    // unknown deliveries remain Pending for a later route rebuild, never granted.
    Ok(peers)
}
