//! Historical account/device provenance for one staged support selector.

use hub_core::{
    codec::encode_canonical_body, ids::ManifestId, manifest_authority::ManifestAuthorityCommitment,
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
    let reduction = authority.governance().reduction();
    let stored = authority.manifests().manifest(body.author_manifest_id);
    let known = stored
        .filter(|manifest| !reduction.below_base(manifest.id_body.governance_heads.as_slice()));
    let signing_public_key = if let Some(manifest) = known {
        if manifest.id_body.account_id != body.author_account_id {
            return Err(ScopedSupportSignatureError::AccountAuthorityMismatch);
        }
        // AcceptedRoomAccountAuthority constructed this catalog from a complete
        // root-governance anchor and validated each historical ancestor manifest.
        // active_device here means present in THAT manifest, not active today.
        authority
            .manifests()
            .active_device(
                body.author_account_id,
                body.author_manifest_id,
                body.author_device_id,
                body.author_device_generation,
            )
            .ok_or(ScopedSupportSignatureError::DeviceNotInManifest)?
            .signing_public_key
    } else if reduction.base_checkpoint.is_some() {
        // A manifest below the base checkpoint (Blocker 2, option C): every holder checks the
        // author against the checkpoint's generation table, whatever older history it holds;
        // whether it was still active then is `verify_signed_before_device_removal`'s.
        // A manifest this reader does not hold may also be newer than its last refresh (a device
        // paired since): with no generation in the table, it waits for that manifest like any
        // missing one. Only a manifest it holds below the base refuses the device for good.
        reduction
            .checkpoint_author(body.author_device_id, body.author_device_generation)
            .ok_or_else(|| {
                if stored.is_some() {
                    ScopedSupportSignatureError::DeviceNotInManifest
                } else {
                    ScopedSupportSignatureError::MissingManifest {
                        manifest_id: body.author_manifest_id,
                    }
                }
            })?
            .entry
            .signing_public_key
    } else {
        return Err(ScopedSupportSignatureError::MissingManifest {
            manifest_id: body.author_manifest_id,
        });
    };
    verify_room_scoped_operation_signature(signing_public_key, operation)
        .map_err(|_| ScopedSupportSignatureError::InvalidSignature)?;
    Ok(VerifiedScopedSupportSignature {
        operation,
        authority,
    })
}

/// ADR 0062: a removal closes a device's future in every Space and never re-judges its past.
/// An operation signed by a device generation that `authority`'s accepted governance removed is
/// refused when it is dated at or after the removal's instant
/// ([`AcceptedRoomAccountAuthority::device_removed_at`]); one dated before it is the device's
/// past and passes. Checked after [`verify_scoped_support_signature`], against the same
/// authority, on every operation a device has not admitted yet; nothing admitted is judged again.
pub fn verify_signed_before_device_removal(
    operation: &SignedRoomScopedOperation,
    authority: &AcceptedRoomAccountAuthority,
) -> Result<(), ScopedSupportSignatureError> {
    let body = &operation.unsigned.id_body;
    if body.author_account_id != authority.account_id() {
        return Err(ScopedSupportSignatureError::AccountAuthorityMismatch);
    }
    // ADR 0063 F7: a title record is its account's, vouched for by its root
    // signature ([`verify_space_title_record_provenance`]); no device
    // removal takes it.
    if hub_core::room_scoped_control::is_title_record(operation) {
        return Ok(());
    }
    match authority.device_removed_at(body.author_device_id, body.author_device_generation) {
        Some(removed_at_ms) if body.created_at_ms >= removed_at_ms => {
            Err(ScopedSupportSignatureError::SignedAfterDeviceRemoval)
        }
        _ => Ok(()),
    }
}

/// ADR 0062 R3: a sibling's fix of a removed device's past names a device its author's account
/// removed, as `authority` holds the account's governance, and its own author device is not
/// removed there (H1): a removed device never fixes another's past. Every other operation
/// passes.
pub fn verify_device_past_fix_provenance(
    operation: &SignedRoomScopedOperation,
    authority: &AcceptedRoomAccountAuthority,
) -> Result<(), ScopedSupportSignatureError> {
    let Ok(hub_core::room_scoped_control::DecodedRoomScopedControlAction::DevicePastFixed(fix)) =
        hub_core::room_scoped_control::decode_room_scoped_control_action(operation)
    else {
        return Ok(());
    };
    if fix.subject_account_id != authority.account_id() {
        return Err(ScopedSupportSignatureError::AccountAuthorityMismatch);
    }
    if authority
        .device_removed_at(fix.device_id, fix.device_generation)
        .is_none()
    {
        return Err(ScopedSupportSignatureError::DevicePastFixOfActiveDevice);
    }
    let body = &operation.unsigned.id_body;
    if authority
        .device_removed_at(body.author_device_id, body.author_device_generation)
        .is_some()
    {
        return Err(ScopedSupportSignatureError::DevicePastFixByRemovedDevice);
    }
    Ok(())
}

/// ADR 0063 F7: an ownership offer, acceptance or close carries its author
/// account's root signature over its title record. A title record without a
/// valid one is refused and never stored; every other operation passes. A
/// title kind whose signed digest cannot be built is refused too, so the
/// check fails closed.
pub fn verify_space_title_record_provenance(
    operation: &SignedRoomScopedOperation,
) -> Result<(), ScopedSupportSignatureError> {
    if !hub_core::room_scoped_control::is_title_record(operation) {
        return Ok(());
    }
    if hub_core::room_scoped_control::SpaceTitleRecordSigned::of_operation(operation).is_none() {
        return Err(ScopedSupportSignatureError::InvalidTitleRecordSignature);
    }
    hub_crypto::governance::verify_space_title_record(operation)
        .map_err(|_| ScopedSupportSignatureError::InvalidTitleRecordSignature)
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
    /// ADR 0062: signed by a removed device at or after its removal.
    #[error("operation is signed by a removed device after its removal")]
    SignedAfterDeviceRemoval,
    /// ADR 0062 R3: a past fix names a device its account did not remove.
    #[error("a past fix names a device its account did not remove")]
    DevicePastFixOfActiveDevice,
    /// ADR 0062 H1: a past fix signed by a device its account removed.
    #[error("a past fix is signed by a removed device")]
    DevicePastFixByRemovedDevice,
    /// ADR 0063 F7: an ownership offer or acceptance without its author
    /// account's valid root signature.
    #[error("an ownership record lacks its account's root signature")]
    InvalidTitleRecordSignature,
}
