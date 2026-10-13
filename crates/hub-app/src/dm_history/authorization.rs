use hub_core::ids::{DeviceId, IrohEndpointId};
use hub_crypto::DeviceKeyBundle;
use hub_store::LocalIdentity;

use super::DmHistoryError;
use crate::{HubApp, sync::AuthorizedPeerContext};

pub(super) fn authorize(
    app: &HubApp,
    identity: LocalIdentity,
    device: &DeviceKeyBundle,
    endpoint: IrohEndpointId,
    expected: Option<(DeviceId, u32)>,
) -> Result<AuthorizedPeerContext, DmHistoryError> {
    validate_local(app, identity, device)?;
    let authority = app
        .current_manifest_authority(identity.account_id())
        .map_err(|_| DmHistoryError::Identity)?;
    let peer = authority
        .manifest()
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| entry.iroh_endpoint_id == endpoint)
        .ok_or(DmHistoryError::Identity)?;
    if (peer.device_id == identity.device_id()
        && peer.device_generation == identity.device_generation())
        || expected.is_some_and(|expected| expected != (peer.device_id, peer.device_generation))
    {
        return Err(DmHistoryError::Identity);
    }
    Ok(app.authorize_sync_peer(
        identity.account_id(),
        peer.device_id,
        peer.device_generation,
        endpoint,
    )?)
}

pub(super) fn validate_local(
    app: &HubApp,
    identity: LocalIdentity,
    device: &DeviceKeyBundle,
) -> Result<(), DmHistoryError> {
    if app
        .store()
        .local_identity()
        .map_err(|_| DmHistoryError::Identity)?
        != Some(identity)
        || identity.device_id() != device.device_id()
        || identity.device_generation() != device.generation()
    {
        return Err(DmHistoryError::Identity);
    }
    let authority = app
        .current_manifest_authority(identity.account_id())
        .map_err(|_| DmHistoryError::Identity)?;
    if !authority
        .manifest()
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .any(|entry| {
            entry.device_id == device.device_id()
                && entry.device_generation == device.generation()
                && entry.iroh_endpoint_id == identity.iroh_endpoint_id()
                && entry.signing_public_key == device.signing_key().public_key()
                && entry.encryption_public_key == device.encryption_key().public_key()
        })
    {
        return Err(DmHistoryError::Identity);
    }
    Ok(())
}

pub(super) fn revalidate(
    app: &HubApp,
    identity: LocalIdentity,
    device: &DeviceKeyBundle,
    context: &AuthorizedPeerContext,
) -> Result<(), DmHistoryError> {
    validate_local(app, identity, device)?;
    app.revalidate_sync_peer(context)?;
    Ok(())
}

/// A mailbox copy's author is a current sibling (P-SIBLING-MAILBOX-CARRIER): an active device of
/// the local account's current manifest, and not this one.
pub(super) fn validate_mailbox_sibling(
    app: &HubApp,
    identity: LocalIdentity,
    device: &DeviceKeyBundle,
    sibling: DeviceId,
    generation: u32,
) -> Result<(), DmHistoryError> {
    validate_local(app, identity, device)?;
    if sibling == identity.device_id() && generation == identity.device_generation() {
        return Err(DmHistoryError::Identity);
    }
    let authority = app
        .current_manifest_authority(identity.account_id())
        .map_err(|_| DmHistoryError::Identity)?;
    if !authority
        .manifest()
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .any(|entry| entry.device_id == sibling && entry.device_generation == generation)
    {
        return Err(DmHistoryError::Identity);
    }
    Ok(())
}
