//! Root-free activation after the exact credentials and bootstrap are durable.

use hub_core::{
    codec::decode_canonical_body,
    governance::{DeviceActivatedPayload, GovernanceEnvelope, GovernanceRefs},
    ids::AccountId,
    pairing_bootstrap::derive_pairing_bootstrap_hash,
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;
use hub_store::Store;
use hub_viewbase::ManifestCatalog;

use crate::{
    CurrentManifestAuthority,
    pairing_authorization::{PairingRootAuthorizationError, load_current_governance},
};

pub(crate) fn activate_installed_pairing(
    store: &Store,
    account_id: AccountId,
    device: &DeviceKeyBundle,
) -> Result<(GovernanceEnvelope, CurrentManifestAuthority), PairingRootAuthorizationError> {
    let installed = store
        .pairing_bootstraps()
        .get(account_id)
        .map_err(|_| PairingRootAuthorizationError::AuthorizationRejected)?
        .ok_or(PairingRootAuthorizationError::AuthorizationRejected)?;
    if installed
        .bundle
        .authorization_operation
        .unsigned
        .id_body
        .action_schema_version
        != 2
    {
        return Err(PairingRootAuthorizationError::AuthorizationRejected);
    }
    let target = installed
        .bundle
        .authorized_target()
        .map_err(|_| PairingRootAuthorizationError::AuthorizationRejected)?;
    if target.device_id != device.device_id()
        || target.device_generation != device.generation()
        || target.signing_public_key != device.signing_key().public_key()
        || target.encryption_public_key != device.encryption_key().public_key()
    {
        return Err(PairingRootAuthorizationError::AuthorizationRejected);
    }
    let snapshot = load_current_governance(store, account_id)?;
    let generation = snapshot
        .complete()
        .reduction()
        .devices
        .iter()
        .find(|candidate| candidate.device_id == device.device_id())
        .and_then(|candidate| candidate.generations.last())
        .ok_or(PairingRootAuthorizationError::AuthorizationRejected)?;
    if generation.selected_authorization_id != Some(installed.bundle.authorization_operation_id)
        || generation.authorization.as_ref() != Some(&target)
        || !generation.freezes.is_empty()
        || generation.conflicting_authorizations
    {
        return Err(PairingRootAuthorizationError::AuthorizationRejected);
    }
    let installed_hash = derive_pairing_bootstrap_hash(&installed.bundle)
        .map_err(|_| PairingRootAuthorizationError::AuthorizationRejected)?;
    if let Some(id) = generation.activation_id {
        let activation = snapshot
            .operations()
            .iter()
            .find(|node| node.unsigned.governance_op_id == id)
            .cloned()
            .ok_or(PairingRootAuthorizationError::InvalidCurrentGovernance)?;
        let payload: DeviceActivatedPayload =
            decode_canonical_body(activation.unsigned.id_body.action_payload.as_slice())
                .map_err(|_| PairingRootAuthorizationError::AuthorizationRejected)?;
        if payload.bootstrap_hash != installed_hash {
            return Err(PairingRootAuthorizationError::AuthorizationRejected);
        }
        return Ok((activation, authority(&snapshot)?));
    }
    if !generation.pending {
        return Err(PairingRootAuthorizationError::AuthorizationRejected);
    }
    let height = snapshot
        .complete()
        .reduction()
        .accepted
        .iter()
        .map(|node| node.logical_height)
        .max()
        .and_then(|height| height.checked_add(1))
        .ok_or(PairingRootAuthorizationError::LogicalHeightOverflow)?;
    let activation = device.signing_key().activate_device(
        DeviceActivatedPayload {
            version: WireVersion::new(),
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
            authorization_op_id: installed.bundle.authorization_operation_id,
            bootstrap_hash: installed_hash,
        },
        GovernanceRefs::new(snapshot.frontier().to_vec())
            .map_err(|_| PairingRootAuthorizationError::InvalidCurrentGovernance)?,
        height,
    )?;
    let updated = accept_pairing_activation(store, &activation)?;
    Ok((activation, updated))
}

pub(crate) fn accept_pairing_activation(
    store: &Store,
    activation: &GovernanceEnvelope,
) -> Result<CurrentManifestAuthority, PairingRootAuthorizationError> {
    if !matches!(
        activation.signer,
        hub_core::governance::GovernanceSigner::Device { .. }
    ) {
        return Err(PairingRootAuthorizationError::AuthorizationRejected);
    }
    let payload: DeviceActivatedPayload =
        decode_canonical_body(activation.unsigned.id_body.action_payload.as_slice())
            .map_err(|_| PairingRootAuthorizationError::AuthorizationRejected)?;
    let snapshot = load_current_governance(store, payload.account_id)?;
    if let Some(existing) = snapshot
        .operations()
        .iter()
        .find(|node| node.unsigned.governance_op_id == activation.unsigned.governance_op_id)
    {
        if existing != activation {
            return Err(PairingRootAuthorizationError::AuthorizationRejected);
        }
        let authority = authority(&snapshot)?;
        ensure_active_pairing_authorization(&authority, &payload)?;
        return Ok(authority);
    }
    let mut candidate = snapshot.operations().to_vec();
    candidate.push(activation.clone());
    candidate.sort_by_key(|operation| operation.unsigned.governance_op_id);
    let complete = hub_viewbase::validate_complete_governance(payload.account_id, &candidate)?;
    if !complete.reduction().rejected.is_empty()
        || !complete
            .reduction()
            .accepted
            .iter()
            .any(|node| node.governance_op_id == activation.unsigned.governance_op_id)
    {
        return Err(PairingRootAuthorizationError::AuthorizationRejected);
    }
    let manifest = complete.authority_snapshot()?.manifest().clone();
    let mut catalog = ManifestCatalog::new();
    catalog.validate_and_insert(&manifest, &candidate)?;
    let validated = catalog
        .validated_manifest(manifest.manifest_id)
        .ok_or(PairingRootAuthorizationError::AuthorizationRejected)?;
    let authority = CurrentManifestAuthority::from_validated(manifest, candidate, complete)
        .map_err(|_| PairingRootAuthorizationError::InvalidCurrentGovernance)?;
    ensure_active_pairing_authorization(&authority, &payload)?;
    store.append_governance_with_manifest(activation, snapshot.frontier(), &validated)?;
    Ok(authority)
}

fn authority(
    snapshot: &crate::pairing_authorization::GovernanceSnapshot,
) -> Result<CurrentManifestAuthority, PairingRootAuthorizationError> {
    CurrentManifestAuthority::from_validated(
        snapshot.complete().authority_snapshot()?.manifest().clone(),
        snapshot.operations().to_vec(),
        snapshot.complete().clone(),
    )
    .map_err(|_| PairingRootAuthorizationError::InvalidCurrentGovernance)
}

fn ensure_active_pairing_authorization(
    authority: &CurrentManifestAuthority,
    activation: &DeviceActivatedPayload,
) -> Result<(), PairingRootAuthorizationError> {
    let generation = authority
        .governance()
        .reduction()
        .devices
        .iter()
        .find(|device| device.device_id == activation.device_id)
        .and_then(|device| device.generations.last())
        .ok_or(PairingRootAuthorizationError::AuthorizationRejected)?;
    if generation.device_generation != activation.device_generation
        || generation.selected_authorization_id != Some(activation.authorization_op_id)
        || !generation.active
        || !generation.freezes.is_empty()
        || generation.conflicting_authorizations
    {
        return Err(PairingRootAuthorizationError::AuthorizationRejected);
    }
    Ok(())
}
