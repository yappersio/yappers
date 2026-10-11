use hub_core::{
    codec::decode_canonical_body, governance::DeviceAuthorizedPayload,
    pairing_bootstrap::PairingBootstrapBundle,
};
use hub_crypto::{DeviceVaultSession, verify_device_route_signature};

use crate::PairedIdentity;

use super::{PairingBootstrapStoreError, PreparedBootstrap};

pub(super) fn validate(
    pending: &PairedIdentity,
    vault: &DeviceVaultSession,
    bundle: &PairingBootstrapBundle,
    prepared: &PreparedBootstrap,
) -> Result<(), PairingBootstrapStoreError> {
    let proposal = pending.proposal();
    let device = vault.device();
    let endpoint_id = vault.iroh_endpoint_secret().endpoint_id();
    if pending.account_id() != prepared.account_id
        || proposal.requested_account_id != prepared.account_id
        || device.device_id() != proposal.initiator_device_id
        || device.generation() != proposal.proposed_device_generation
        || device.signing_key().public_key() != proposal.signing_public_key
        || device.encryption_key().public_key() != proposal.encryption_public_key
        || endpoint_id != proposal.stable_device_proof.unsigned.iroh_endpoint_id
    {
        return Err(PairingBootstrapStoreError::PendingIdentityMismatch);
    }

    let authorization = prepared
        .operations_by_id
        .get(&bundle.authorization_operation_id)
        .ok_or(PairingBootstrapStoreError::PendingIdentityMismatch)?;
    let authorized = decode_canonical_body::<DeviceAuthorizedPayload>(
        authorization.unsigned.id_body.action_payload.as_slice(),
    )
    .map_err(|_| PairingBootstrapStoreError::PendingIdentityMismatch)?;
    if authorized.device_id != proposal.initiator_device_id
        || authorized.device_generation != proposal.proposed_device_generation
        || authorized.signing_public_key != proposal.signing_public_key
        || authorized.encryption_public_key != proposal.encryption_public_key
        || authorized.iroh_endpoint_id != proposal.stable_device_proof.unsigned.iroh_endpoint_id
    {
        return Err(PairingBootstrapStoreError::PendingIdentityMismatch);
    }

    if authorization.unsigned.id_body.action_schema_version == 1 {
        let target = bundle
            .manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| {
                entry.device_id == proposal.initiator_device_id
                    && entry.device_generation == proposal.proposed_device_generation
            })
            .ok_or(PairingBootstrapStoreError::PendingIdentityMismatch)?;
        if target.signing_public_key != proposal.signing_public_key
            || target.encryption_public_key != proposal.encryption_public_key
            || target.iroh_endpoint_id != proposal.stable_device_proof.unsigned.iroh_endpoint_id
        {
            return Err(PairingBootstrapStoreError::PendingIdentityMismatch);
        }
    } else if authorization.unsigned.id_body.action_schema_version != 2 {
        return Err(PairingBootstrapStoreError::PendingIdentityMismatch);
    }
    // A schema-2 target is absent from the active manifest before installation.
    // PreparedBootstrap::new has already proved this exact operation is the
    // selected pending-or-active authorization in a complete, unfrozen DAG.
    // The opened durable vault and proposal must still match it above; the
    // serving source must remain active below. This grants no writer admission.

    let source = bundle
        .manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == bundle.source_device_id
                && entry.device_generation == bundle.source_device_generation
        })
        .ok_or(PairingBootstrapStoreError::PendingIdentityMismatch)?;
    if source.iroh_endpoint_id != bundle.source_endpoint_id {
        return Err(PairingBootstrapStoreError::PendingIdentityMismatch);
    }
    if let Some(route) = &bundle.source_route
        && verify_device_route_signature(source.signing_public_key, route).is_err()
    {
        return Err(PairingBootstrapStoreError::PendingIdentityMismatch);
    }
    Ok(())
}
