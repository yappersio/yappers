//! Historical account/device provenance for one staged support selector.

use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    codec::encode_canonical_body,
    governance::RootGovernanceEnvelope,
    ids::{GovernanceOpId, ManifestId},
    manifest::DeviceManifest,
    manifest_authority::ManifestAuthorityCommitment,
    room_scoped_control::{DecodedRoomScopedControlAction, decode_room_scoped_control_action},
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_support::RoomScopedSupportOperation,
};
use hub_crypto::verify_room_scoped_operation_signature;

use crate::AcceptedRoomAccountAuthority;

/// Proves the exact operation's signature under an anchored historical manifest.
/// It grants no current device/room permission, causal admission or freeze exemption.
/// Both immutable inputs remain borrowed; a different authority snapshot requires
/// a new verification. This cannot construct an accepted retained-room closure.
#[derive(Debug)]
pub struct VerifiedScopedSupportSignature<'a> {
    operation: &'a SignedRoomScopedOperation,
    authority: &'a AcceptedRoomAccountAuthority,
}

impl VerifiedScopedSupportSignature<'_> {
    pub fn operation(&self) -> &SignedRoomScopedOperation {
        self.operation
    }
    pub fn account_authority_commitment(&self) -> &ManifestAuthorityCommitment {
        self.authority.commitment()
    }

    /// Detaches this proof from the authority snapshot that produced it
    /// (ADR 0055 plan slice S46c, design doc §4.1 "one signature check per
    /// operation"). The borrowed proof above is exact for the one snapshot
    /// that verified it; this owned token instead carries the account
    /// authority commitment that snapshot proved, so a later admission
    /// stage can hold it across a buffered or staged operation's whole
    /// lifetime without re-verifying the signature against a fresh
    /// snapshot every time.
    pub fn into_owned_token(self) -> VerifiedRoomScopedOperation {
        VerifiedRoomScopedOperation {
            operation: self.operation.clone(),
            account_authority_commitment: self.authority.commitment().clone(),
        }
    }
}

/// An owned, self-contained proof that one operation's signature verified
/// under an anchored historical manifest: [`VerifiedScopedSupportSignature`]
/// borrows nothing once built. Grants no current device/room permission,
/// causal admission or freeze exemption, exactly like the borrowed proof it
/// is built from.
#[derive(Clone, Debug)]
pub struct VerifiedRoomScopedOperation {
    operation: SignedRoomScopedOperation,
    account_authority_commitment: ManifestAuthorityCommitment,
}

impl VerifiedRoomScopedOperation {
    pub fn operation(&self) -> &SignedRoomScopedOperation {
        &self.operation
    }
    pub fn account_authority_commitment(&self) -> &ManifestAuthorityCommitment {
        &self.account_authority_commitment
    }
}

pub fn verify_scoped_support_signature<'a>(
    record: &RoomScopedSupportOperation,
    operation: &'a SignedRoomScopedOperation,
    authority: &'a AcceptedRoomAccountAuthority,
) -> Result<VerifiedScopedSupportSignature<'a>, ScopedSupportSignatureError> {
    record
        .validate_shape()
        .map_err(|_| ScopedSupportSignatureError::InvalidRecord)?;
    encode_canonical_body(operation).map_err(|_| ScopedSupportSignatureError::InvalidOperation)?;
    let body = &operation.unsigned.id_body;
    if record.operation_id != operation.unsigned.operation_id || record.scope != body.scope {
        return Err(ScopedSupportSignatureError::RecordMismatch);
    }
    if body.scope.room_id != authority.room_id() || body.author_account_id != authority.account_id()
    {
        return Err(ScopedSupportSignatureError::AccountAuthorityMismatch);
    }
    let manifest = authority
        .manifests()
        .manifest(body.author_manifest_id)
        .ok_or(ScopedSupportSignatureError::MissingManifest {
            manifest_id: body.author_manifest_id,
        })?;
    if manifest.id_body.account_id != body.author_account_id {
        return Err(ScopedSupportSignatureError::AccountAuthorityMismatch);
    }
    // AcceptedRoomAccountAuthority constructed this catalog from a complete
    // root-governance anchor and validated each historical ancestor manifest.
    // active_device here means present in THAT manifest, not active today.
    let device = authority
        .manifests()
        .active_device(
            body.author_account_id,
            body.author_manifest_id,
            body.author_device_id,
            body.author_device_generation,
        )
        .ok_or(ScopedSupportSignatureError::DeviceNotInManifest)?;
    verify_room_scoped_operation_signature(device.signing_public_key, operation)
        .map_err(|_| ScopedSupportSignatureError::InvalidSignature)?;
    Ok(VerifiedScopedSupportSignature {
        operation,
        authority,
    })
}

/// The manifest provenance of a device loss (ADR 0055 plan slice S37g, owner
/// decision 88), which its reducer cannot see: the loss names a manifest of
/// its author's account, held by `authority`, in which the revoked device is
/// no longer active; the account's governance, as `authority` holds it,
/// shows that device revoked; and its author signed the loss under that
/// manifest or one descending from it, whose governance includes every head
/// of that manifest's. So the revoked device itself, active only in
/// manifests that do not include its revocation, never states its own loss
/// -- not even under a concurrent branch of the governance a higher
/// generation -- and no device states the loss of a sibling still active,
/// not even by naming an older manifest the sibling was not yet paired in.
/// Checked after
/// [`verify_scoped_support_signature`], against the same authority; every
/// operation but a device loss passes unchecked. A revoking manifest
/// `authority` does not hold is [`ScopedSupportSignatureError::MissingManifest`],
/// which a newer authority may bring.
pub fn verify_device_loss_provenance(
    operation: &SignedRoomScopedOperation,
    authority: &AcceptedRoomAccountAuthority,
) -> Result<(), ScopedSupportSignatureError> {
    let Ok(DecodedRoomScopedControlAction::DeviceRevoked(loss)) =
        decode_room_scoped_control_action(operation)
    else {
        return Ok(());
    };
    let body = &operation.unsigned.id_body;
    if loss.subject_account_id != authority.account_id()
        || body.author_account_id != authority.account_id()
    {
        return Err(ScopedSupportSignatureError::AccountAuthorityMismatch);
    }
    let manifests = authority.manifests();
    let revoking = manifests.manifest(loss.revoking_manifest_id).ok_or(
        ScopedSupportSignatureError::MissingManifest {
            manifest_id: loss.revoking_manifest_id,
        },
    )?;
    let signed_under = manifests.manifest(body.author_manifest_id).ok_or(
        ScopedSupportSignatureError::MissingManifest {
            manifest_id: body.author_manifest_id,
        },
    )?;
    let active_when_revoked = manifests
        .active_device(
            loss.subject_account_id,
            loss.revoking_manifest_id,
            loss.device_id,
            loss.device_generation,
        )
        .is_some();
    let active_now = authority
        .current_manifest()
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .any(|entry| {
            entry.device_id == loss.device_id && entry.device_generation == loss.device_generation
        });
    let revoked = authority
        .governance()
        .reduction()
        .devices
        .iter()
        .filter(|device| device.device_id == loss.device_id)
        .flat_map(|device| &device.generations)
        .any(|generation| {
            generation.device_generation == loss.device_generation && !generation.active
        });
    if active_when_revoked || active_now || !revoked {
        return Err(ScopedSupportSignatureError::DeviceLossOfUnrevokedDevice);
    }
    if !descends_from(authority.governance_envelopes(), signed_under, revoking) {
        return Err(ScopedSupportSignatureError::DeviceLossBeforeRevocation);
    }
    Ok(())
}

/// Whether `descendant`'s governance includes every head of `ancestor`'s:
/// the account's governance, as `envelopes` hold it, reaches each from
/// `descendant`'s heads through their parents.
fn descends_from(
    envelopes: &[RootGovernanceEnvelope],
    descendant: &DeviceManifest,
    ancestor: &DeviceManifest,
) -> bool {
    let parents: BTreeMap<GovernanceOpId, &[GovernanceOpId]> = envelopes
        .iter()
        .map(|envelope| {
            let unsigned = &envelope.unsigned;
            (
                unsigned.governance_op_id,
                unsigned.id_body.parents.as_slice(),
            )
        })
        .collect();
    let mut past = BTreeSet::new();
    let mut frontier = descendant.id_body.governance_heads.as_slice().to_vec();
    while let Some(governance_op_id) = frontier.pop() {
        if past.insert(governance_op_id) {
            frontier.extend(parents.get(&governance_op_id).copied().unwrap_or_default());
        }
    }
    ancestor
        .id_body
        .governance_heads
        .as_slice()
        .iter()
        .all(|head| past.contains(head))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ScopedSupportSignatureError {
    #[error("invalid scoped support record")]
    InvalidRecord,
    #[error("invalid canonical scoped operation")]
    InvalidOperation,
    #[error("operation does not match the staged selector")]
    RecordMismatch,
    #[error("operation does not match the accepted room/account authority")]
    AccountAuthorityMismatch,
    /// Missing support is not evidence of an invalid signature or permission.
    #[error("scoped support needs an anchored historical manifest")]
    MissingManifest { manifest_id: ManifestId },
    #[error("operation device generation is absent from the exact manifest")]
    DeviceNotInManifest,
    #[error("invalid scoped support operation signature")]
    InvalidSignature,
    #[error("device loss names a device its account's governance has not revoked")]
    DeviceLossOfUnrevokedDevice,
    #[error("device loss is signed under a manifest not including its device's revocation")]
    DeviceLossBeforeRevocation,
}
