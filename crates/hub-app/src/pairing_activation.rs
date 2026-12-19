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

#[cfg(test)]
pub(crate) fn activate_installed_pairing(
    store: &Store,
    account_id: AccountId,
    device: &DeviceKeyBundle,
) -> Result<(GovernanceEnvelope, CurrentManifestAuthority), PairingRootAuthorizationError> {
    activate_installed_pairing_with_pins(store, account_id, device, |_| None)
}

/// Installs known pinned credentials before activation; unavailable mailbox semantics
/// remain durably retained in the bootstrap while ordinary pairing can finish.
pub(crate) fn activate_installed_pairing_with_pins(
    store: &Store,
    account_id: AccountId,
    device: &DeviceKeyBundle,
    pins: impl Fn(hub_core::mailbox::ids::StoreId) -> Option<hub_core::wire::Ed25519PublicKey>,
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
    let image = installed
        .bundle
        .account_route
        .as_ref()
        .map(|route| {
            crate::mailbox::pairing::install::prepare(
                store,
                account_id,
                device,
                installed.bundle.authorization_operation_id,
                route,
                &pins,
            )
        })
        .transpose();
    let image = match image {
        Ok(image) => image,
        Err(
            hub_store::mailbox::MailboxError::PendingAuthority
            | hub_store::mailbox::MailboxError::Unsupported(_)
            | hub_store::mailbox::MailboxError::Canonical(
                hub_core::codec::CanonicalWireError::Unknown(_),
            ),
        ) => {
            tracing::warn!("pairing seed retained; mailbox enrollment remains pending");
            None
        }
        Err(error) => return Err(PairingRootAuthorizationError::Mailbox(Box::new(error))),
    };
    let prepared = prepare_authority(store, account_id, snapshot.operations())?;
    store
        .install_pairing_mailbox(prepared, image)
        .map_err(mailbox_error)?;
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
            ext: Default::default(),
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

/// An installed joiner's recovery from an active source: merges the source's verified
/// governance into its own, so its catch-up asks under the manifest the source holds now. A
/// source that moved on after this device installed -- another pairing, an activation, a
/// removal -- otherwise refuses every catalog request it makes. Fails closed: the union must
/// validate completely with every operation accepted, and must still hold this device active
/// under its installed authorization. Returns the merged authority, or `None` when the source
/// held nothing this device lacks.
pub(crate) fn adopt_recovered_governance(
    store: &Store,
    account_id: AccountId,
    device: &DeviceKeyBundle,
    incoming: &[GovernanceEnvelope],
) -> Result<Option<CurrentManifestAuthority>, PairingRootAuthorizationError> {
    let installed = store
        .pairing_bootstraps()
        .get(account_id)
        .map_err(|_| PairingRootAuthorizationError::AuthorizationRejected)?
        .ok_or(PairingRootAuthorizationError::AuthorizationRejected)?;
    let current = load_current_governance(store, account_id)?;
    let operations = merge_recovery_operations(account_id, current.operations(), incoming)?;
    if operations.len() == current.operations().len() {
        return Ok(None);
    }
    let complete = hub_viewbase::validate_complete_governance(account_id, &operations)?;
    if !complete.reduction().rejected.is_empty()
        || complete.reduction().accepted.len() != operations.len()
    {
        return Err(PairingRootAuthorizationError::AuthorizationRejected);
    }
    let manifest = complete.authority_snapshot()?.manifest().clone();
    let mut catalog = ManifestCatalog::new();
    catalog.validate_and_insert(&manifest, &operations)?;
    let validated = catalog
        .validated_manifest(manifest.manifest_id)
        .ok_or(PairingRootAuthorizationError::AuthorizationRejected)?;
    let authority = CurrentManifestAuthority::from_validated(manifest, operations, complete)
        .map_err(|_| PairingRootAuthorizationError::InvalidCurrentGovernance)?;
    let generation = authority
        .governance()
        .reduction()
        .devices
        .iter()
        .find(|candidate| candidate.device_id == device.device_id())
        .and_then(|candidate| candidate.generations.last())
        .ok_or(PairingRootAuthorizationError::AuthorizationRejected)?;
    if generation.device_generation != device.generation()
        || generation.selected_authorization_id != Some(installed.bundle.authorization_operation_id)
        || !generation.active
        || !generation.freezes.is_empty()
        || generation.conflicting_authorizations
    {
        return Err(PairingRootAuthorizationError::AuthorizationRejected);
    }
    let prepared = prepare_authority(store, account_id, authority.operations())?;
    store
        .merge_pairing_governance(&validated, prepared)
        .map_err(commit_error)?;
    Ok(Some(authority))
}

/// Store pages and both verified page protocols are ordered by operation ID.
/// Merge in one pass, retaining the held signature for a repeated operation.
fn merge_recovery_operations(
    account_id: AccountId,
    held: &[GovernanceEnvelope],
    incoming: &[GovernanceEnvelope],
) -> Result<Vec<GovernanceEnvelope>, PairingRootAuthorizationError> {
    let mut merged = Vec::with_capacity(held.len().max(incoming.len()));
    let mut local = held.iter().peekable();
    let mut previous = None;
    for operation in incoming {
        let id = operation.unsigned.governance_op_id;
        if operation.unsigned.id_body.account_id != account_id
            || previous.is_some_and(|last| last >= id)
        {
            return Err(PairingRootAuthorizationError::AuthorizationRejected);
        }
        previous = Some(id);
        while let Some(earlier) = local.next_if(|entry| entry.unsigned.governance_op_id < id) {
            merged.push(earlier.clone());
        }
        if let Some(existing) = local.next_if(|entry| entry.unsigned.governance_op_id == id) {
            if !hub_viewbase::same_governance_operation(existing, operation) {
                return Err(PairingRootAuthorizationError::AuthorizationRejected);
            }
            merged.push(existing.clone());
        } else {
            merged.push(operation.clone());
        }
    }
    merged.extend(local.cloned());
    Ok(merged)
}

#[cfg(test)]
#[test]
fn recovery_merge_preserves_canonical_order_and_rejects_duplicate_input() {
    let fixture = crate::pairing_authorization::tests::Fixture::new();
    let (_directory, store) = fixture.store();
    let account = fixture.root().account_id();
    let current = load_current_governance(&store, account).unwrap();
    let all = current.operations();
    assert!(all.len() >= 2);
    let (first, rest) = all.split_at(1);
    assert_eq!(
        merge_recovery_operations(account, rest, first).unwrap(),
        all
    );
    assert_eq!(
        merge_recovery_operations(account, first, rest).unwrap(),
        all
    );
    assert_eq!(merge_recovery_operations(account, all, all).unwrap(), all);
    assert!(
        merge_recovery_operations(account, all, &[first[0].clone(), first[0].clone()]).is_err()
    );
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
        // Finding #5: a re-signed copy of the held activation is the same operation.
        if !hub_viewbase::same_governance_operation(existing, activation) {
            return Err(PairingRootAuthorizationError::AuthorizationRejected);
        }
        let authority = authority(&snapshot)?;
        ensure_active_pairing_authorization(&authority, &payload)?;
        return Ok(authority);
    }
    let candidate = merge_recovery_operations(
        payload.account_id,
        snapshot.operations(),
        std::slice::from_ref(activation),
    )?;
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
    let prepared = prepare_authority(store, payload.account_id, authority.operations())?;
    store
        .commit_pairing_activation(activation, snapshot.frontier(), &validated, prepared)
        .map_err(commit_error)?;
    Ok(authority)
}

fn prepare_authority(
    store: &Store,
    account: AccountId,
    operations: &[GovernanceEnvelope],
) -> Result<hub_store::mailbox::control::PreparedAuthority, PairingRootAuthorizationError> {
    let incoming = hub_viewbase::ValidatedMailboxAuthority::validate(account, operations.to_vec())
        .map_err(hub_store::mailbox::MailboxError::from)
        .map_err(mailbox_error)?;
    store
        .mailbox()
        .prepare_control_authority(account, incoming)
        .map_err(mailbox_error)
}

fn mailbox_error(error: hub_store::mailbox::MailboxError) -> PairingRootAuthorizationError {
    PairingRootAuthorizationError::Mailbox(Box::new(error))
}

fn commit_error(
    error: hub_store::mailbox::control::PairingAuthorityCommitError,
) -> PairingRootAuthorizationError {
    match error {
        hub_store::mailbox::control::PairingAuthorityCommitError::Governance(error) => {
            PairingRootAuthorizationError::Commit(error)
        }
        hub_store::mailbox::control::PairingAuthorityCommitError::Mailbox(error) => {
            mailbox_error(error)
        }
        hub_store::mailbox::control::PairingAuthorityCommitError::Binding => {
            PairingRootAuthorizationError::AuthorizationRejected
        }
    }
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
