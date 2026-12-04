//! Writes the account's root-signed governance checkpoint where the root is open: at a pairing
//! approval, before the new device's authorization is signed, and after a words restore
//! installed the restored device. The checkpoint closes the account's governance so a device
//! stores what is above it, not the account's whole history.
//!
//! It is written only when due ([`hub_viewbase::governance_checkpoint_due`]): at least as many
//! held operations as the checkpoint restates, so the cost over the account's life stays
//! linear. A failed write changes nothing and never fails the pairing or restore around it.
//!
//! The writing device states that it saw the checkpoint (`CHECKPOINT_SEEN`) in the same write;
//! every other live device states it when the checkpoint reaches it
//! ([`sign_checkpoint_seen_if_due`]). The operations below are dropped only once every live
//! device did. No checkpoint is written while an own device is pending activation: its
//! activation would be concurrent with the checkpoint.

use std::sync::Arc;

use hub_core::{governance::GovernanceEnvelope, ids::AccountId};
use hub_crypto::{DeviceKeyBundle, RootSigningKey};
use hub_store::Store;
use hub_viewbase::{
    CompleteGovernance, ManifestCatalog, governance_checkpoint_due, sign_governance_checkpoint,
    validate_complete_governance,
};

use crate::pairing_authorization::{GovernanceSnapshot, load_current_governance};

#[derive(Debug, thiserror::Error)]
pub(crate) enum GovernanceCheckpointWriteError {
    #[error("the governance snapshot's frontier is not its reduction's heads")]
    FrontierMismatch,
    #[error("the signed checkpoint is not the base of the governance it closes")]
    NotBase,
    #[error("this device is not live in the governance it would checkpoint")]
    NotLive,
    #[error(transparent)]
    Checkpoint(#[from] hub_viewbase::GovernanceCheckpointError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    Governance(#[from] hub_viewbase::CompleteGovernanceError),
    #[error(transparent)]
    Manifest(#[from] hub_viewbase::ManifestError),
    #[error(transparent)]
    Catalog(#[from] hub_viewbase::ManifestCatalogError),
    #[error(transparent)]
    Commit(#[from] hub_store::GovernanceManifestCommitError),
}

/// Whether any device generation of `complete` waits for its activation.
fn any_pending(complete: &CompleteGovernance) -> bool {
    complete
        .reduction()
        .devices
        .iter()
        .flat_map(|device| &device.generations)
        .any(|generation| generation.pending)
}

/// `device`'s `CHECKPOINT_SEEN` of `checkpoint` over `heads`, one above `height`.
fn checkpoint_seen(
    device: &DeviceKeyBundle,
    account_id: AccountId,
    checkpoint: hub_core::ids::GovernanceOpId,
    heads: Vec<hub_core::ids::GovernanceOpId>,
    height: u64,
) -> Result<GovernanceEnvelope, GovernanceCheckpointWriteError> {
    let height = height
        .checked_add(1)
        .ok_or(GovernanceCheckpointWriteError::NotBase)?;
    Ok(device.signing_key().sign_checkpoint_seen(
        &hub_core::governance::GovernanceCheckpointSeenPayload {
            version: hub_core::wire::WireVersion::new(),
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
            checkpoint_id: checkpoint,
            ext: Default::default(),
        },
        hub_core::governance::GovernanceRefs::new(heads)
            .map_err(|_| GovernanceCheckpointWriteError::NotBase)?,
        height,
    )?)
}

/// Writes a checkpoint over exactly `snapshot`'s frontier when one is due, with `device`'s
/// statement that it saw it. `Ok(true)` when it was written; the store refuses it when the
/// durable frontier moved since `snapshot`.
pub(crate) fn write_checkpoint_if_due(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    store: &Store,
    snapshot: &GovernanceSnapshot,
) -> Result<bool, GovernanceCheckpointWriteError> {
    let reduction = snapshot.complete().reduction();
    if !governance_checkpoint_due(snapshot.complete(), snapshot.operations().len())
        || any_pending(snapshot.complete())
    {
        return Ok(false);
    }
    if reduction.governance_heads != snapshot.frontier() {
        return Err(GovernanceCheckpointWriteError::FrontierMismatch);
    }
    let account_id = reduction.account_id;
    let parts = sign_governance_checkpoint(root, snapshot.complete())?;
    let (first, last) = match (parts.first(), parts.last()) {
        (Some(first), Some(last)) => (first.unsigned.governance_op_id, last),
        _ => return Err(GovernanceCheckpointWriteError::NotBase),
    };
    let seen = checkpoint_seen(
        device,
        account_id,
        last.unsigned.governance_op_id,
        vec![last.unsigned.governance_op_id],
        last.unsigned.id_body.logical_height,
    )?;
    let mut candidate = snapshot.operations().to_vec();
    candidate.extend(parts.iter().cloned());
    candidate.push(seen.clone());
    candidate.sort_by_key(|operation| operation.unsigned.governance_op_id);
    let complete = validate_complete_governance(account_id, &candidate)?;
    if complete.reduction().base_checkpoint != Some(first) {
        return Err(GovernanceCheckpointWriteError::NotBase);
    }
    if complete.reduction().accepted.len() != candidate.len() {
        return Err(GovernanceCheckpointWriteError::NotLive);
    }
    let manifest = complete.authority_snapshot()?.manifest().clone();
    let mut catalog = ManifestCatalog::new();
    catalog.validate_and_insert(&manifest, &candidate)?;
    let validated = catalog
        .validated_manifest(manifest.manifest_id)
        .ok_or(GovernanceCheckpointWriteError::NotBase)?;
    store.append_governance_checkpoint_with_manifest(
        &parts,
        &seen,
        snapshot.frontier(),
        &validated,
    )?;
    Ok(true)
}

/// Signs and appends `device`'s `CHECKPOINT_SEEN` of the account's newest checkpoint when the
/// account's governance holds one this device generation is live under and has not yet stated
/// (over the newest only, when several arrived together). `Ok(true)` when one was appended.
/// Idempotent: a generation with a checkpoint seen, or an authorization, above the newest
/// checkpoint signs nothing.
pub(crate) fn sign_checkpoint_seen_if_due(
    store: &Store,
    device: &DeviceKeyBundle,
    account_id: AccountId,
) -> Result<bool, GovernanceCheckpointWriteError> {
    let snapshot = load_current_governance(store, account_id)
        .map_err(|_| GovernanceCheckpointWriteError::FrontierMismatch)?;
    let Some(seen) = checkpoint_seen_due(device, &snapshot)? else {
        return Ok(false);
    };
    let mut candidate = snapshot.operations().to_vec();
    candidate.push(seen.clone());
    candidate.sort_by_key(|operation| operation.unsigned.governance_op_id);
    let complete = validate_complete_governance(account_id, &candidate)?;
    if !complete
        .reduction()
        .accepted
        .iter()
        .any(|node| node.governance_op_id == seen.unsigned.governance_op_id)
    {
        return Err(GovernanceCheckpointWriteError::NotLive);
    }
    let manifest = complete.authority_snapshot()?.manifest().clone();
    let mut catalog = ManifestCatalog::new();
    catalog.validate_and_insert(&manifest, &candidate)?;
    let validated = catalog
        .validated_manifest(manifest.manifest_id)
        .ok_or(GovernanceCheckpointWriteError::NotBase)?;
    store.append_governance_with_manifest(&seen, snapshot.frontier(), &validated)?;
    Ok(true)
}

/// `start` and every operation of `operations` that descends from it.
fn descendants_and_self(
    operations: &[GovernanceEnvelope],
    start: hub_core::ids::GovernanceOpId,
) -> std::collections::BTreeSet<hub_core::ids::GovernanceOpId> {
    let mut sorted = operations.iter().collect::<Vec<_>>();
    sorted.sort_by_key(|operation| operation.unsigned.id_body.logical_height);
    let mut above = std::collections::BTreeSet::from([start]);
    for operation in sorted {
        if operation
            .unsigned
            .id_body
            .parents
            .as_slice()
            .iter()
            .any(|parent| above.contains(parent))
        {
            above.insert(operation.unsigned.governance_op_id);
        }
    }
    above
}

/// The checkpoint seen `device` owes `snapshot`'s newest checkpoint, if any.
fn checkpoint_seen_due(
    device: &DeviceKeyBundle,
    snapshot: &GovernanceSnapshot,
) -> Result<Option<GovernanceEnvelope>, GovernanceCheckpointWriteError> {
    use hub_core::{
        codec::decode_canonical_body,
        governance::{GovernanceCheckpointPayload, GovernanceCheckpointSeenPayload},
        wire::GovernanceActionKind,
    };
    let reduction = snapshot.complete().reduction();
    let live = reduction
        .devices
        .iter()
        .filter(|candidate| candidate.device_id == device.device_id())
        .flat_map(|candidate| &candidate.generations)
        .find(|generation| {
            generation.device_generation == device.generation()
                && (generation.active || generation.pending)
        });
    let Some(live) = live else {
        return Ok(None);
    };
    let accepted = reduction
        .accepted
        .iter()
        .map(|node| node.governance_op_id)
        .collect::<std::collections::BTreeSet<_>>();
    // The newest whole checkpoint: the highest last part, the smallest id on a tie.
    let newest = snapshot
        .operations()
        .iter()
        .filter(|operation| {
            accepted.contains(&operation.unsigned.governance_op_id)
                && operation.unsigned.id_body.action_kind == GovernanceActionKind::CHECKPOINT
                && decode_canonical_body::<GovernanceCheckpointPayload>(
                    operation.unsigned.id_body.action_payload.as_slice(),
                )
                .is_ok_and(|payload| !payload.more_parts)
        })
        .min_by_key(|operation| {
            (
                std::cmp::Reverse(operation.unsigned.id_body.logical_height),
                operation.unsigned.governance_op_id,
            )
        });
    let Some(newest) = newest else {
        return Ok(None);
    };
    let checkpoint = newest.unsigned.governance_op_id;
    let above = descendants_and_self(snapshot.operations(), checkpoint);
    let stated = live
        .selected_authorization_id
        .is_some_and(|authorization| above.contains(&authorization))
        || snapshot.operations().iter().any(|operation| {
            above.contains(&operation.unsigned.governance_op_id)
                && operation.unsigned.id_body.action_kind == GovernanceActionKind::CHECKPOINT_SEEN
                && decode_canonical_body::<GovernanceCheckpointSeenPayload>(
                    operation.unsigned.id_body.action_payload.as_slice(),
                )
                .is_ok_and(|payload| {
                    payload.device_id == device.device_id()
                        && payload.device_generation == device.generation()
                })
        });
    if stated {
        return Ok(None);
    }
    let height = reduction
        .accepted
        .iter()
        .filter(|node| snapshot.frontier().contains(&node.governance_op_id))
        .map(|node| node.logical_height)
        .max()
        .ok_or(GovernanceCheckpointWriteError::FrontierMismatch)?;
    checkpoint_seen(
        device,
        reduction.account_id,
        checkpoint,
        snapshot.frontier().to_vec(),
        height,
    )
    .map(Some)
}

/// After a words restore installed this device: closes the account's governance when due,
/// then rebuilds the account's current authority over it. A failure is logged and changes
/// nothing; the restore stands either way.
pub(crate) fn checkpoint_after_restore(
    app: &Arc<crate::HubApp>,
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    account_id: AccountId,
) {
    let written = load_current_governance(app.store(), account_id)
        .map_err(|error| error.to_string())
        .and_then(|snapshot| {
            write_checkpoint_if_due(root, device, app.store(), &snapshot)
                .map_err(|error| error.to_string())
        });
    match written {
        Ok(true) => {
            if let Err(error) = app.rebuild_current_account_authority(account_id) {
                tracing::warn!(%error, "restore: authority rebuild after the checkpoint deferred");
            }
        }
        Ok(false) => {}
        Err(error) => tracing::info!(%error, "restore: no governance checkpoint was written"),
    }
}
