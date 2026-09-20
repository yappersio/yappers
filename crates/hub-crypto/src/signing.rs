//! Typed canonical signing and strict verification.

mod channel_epoch_key_grant;
mod channel_object_grant;
mod media_admission;
mod media_key_grant;
pub(crate) use channel_epoch_key_grant::sign_channel_epoch_key_grant;
pub use channel_epoch_key_grant::verify_channel_epoch_key_grant_signature;
pub(crate) use channel_object_grant::sign_channel_object_key_grant;
pub use channel_object_grant::verify_channel_object_key_grant_signature;
mod room_target_join;
pub use media_admission::{MediaAdmissionSigningKey, verify_media_admission_lease_signature};
pub(crate) use media_key_grant::sign_media_key_grant;
pub use media_key_grant::verify_media_key_grant_signature;
pub(crate) use room_target_join::sign_room_target_join_request;
pub use room_target_join::verify_room_target_join_request_signature;

use hub_core::{
    account_governance::{
        AccountGovernancePage, AccountGovernancePageUnsigned, AccountGovernanceRequest,
        AccountGovernanceRequestUnsigned, derive_account_governance_page_id,
        derive_account_governance_request_id,
    },
    audio_session::{AudioSessionProof, AudioSessionProofUnsigned},
    codec::{CanonicalBody, encode_canonical_body},
    content_provider::{ContentProviderClaim, ContentProviderClaimUnsigned},
    device_catalog::{
        CatalogPage, CatalogPageUnsigned, CatalogRequest, CatalogRequestUnsigned,
        derive_catalog_page_id, derive_catalog_request_id,
    },
    domains::{SignatureDomain, signature_preimage},
    friend_request_control::{
        FriendCancellationUnsigned, FriendRejectionUnsigned, FriendRequestUnsigned,
        SignedFriendCancellation, SignedFriendRejection, SignedFriendRequest,
    },
    governance::{RootGovernanceEnvelope, RootGovernanceUnsigned, SignedOp, SignedOpUnsigned},
    hub_card::{HubCard, HubCardUnsigned},
    hub_card_governance_bootstrap::{
        HubCardGovernanceBootstrapAnchor, HubCardGovernanceBootstrapAnchorUnsigned,
        HubCardGovernanceBootstrapPage, HubCardGovernanceBootstrapPageUnsigned,
        derive_hub_card_governance_bootstrap_anchor_id,
        derive_hub_card_governance_bootstrap_page_id,
    },
    ids::{
        AccountId, RoomApprovalJoinRequestDigest, RoomJoinLinkId, RoomJoinLinkSecretCommitment,
        RoomJoinSessionTranscriptDigest, RoomOperationId,
    },
    mailbox::{MailboxDeviceCommand, MailboxDeviceCommandUnsigned},
    manifest::{
        DeviceManifest, DeviceManifestCheckpoint, DeviceManifestCheckpointUnsigned,
        DeviceRouteEnvelope, DeviceRouteUnsigned,
    },
    manifest_authority::{
        ManifestAuthorityBinding, ManifestAuthorityBindingUnsigned,
        derive_manifest_authority_binding_id,
    },
    manifest_refresh::{
        ManifestRefreshPage, ManifestRefreshPageUnsigned, ManifestRefreshRequest,
        ManifestRefreshRequestUnsigned, derive_manifest_refresh_page_id,
        derive_manifest_refresh_request_id,
    },
    packet::{PacketEnvelope, PacketSignable},
    pairing::{PairingStableDeviceProof, PairingStableDeviceProofUnsigned},
    pairing_recovery::{
        PairingRecoveryBootstrap, PairingRecoveryBootstrapUnsigned, PairingRecoveryInstalled,
        PairingRecoveryInstalledUnsigned, PairingRecoveryRequest, PairingRecoveryRequestUnsigned,
    },
    peer_governance_exchange::{
        PeerGovernancePage, PeerGovernancePageUnsigned, PeerGovernanceRequest,
        PeerGovernanceRequestUnsigned, derive_peer_governance_page_id,
        derive_peer_governance_request_id,
    },
    profile_card::{ProfileCard, ProfileCardUnsigned},
    receipt::{Receipt, ReceiptUnsigned},
    relationship::{RelationshipEventUnsigned, SignedRelationshipEvent},
    room_approval_join::{
        RoomApprovalJoinAdmissionSignatureBody, RoomApprovalJoinAdmissionUnsigned,
        RoomApprovalJoinDenialSignatureBody, RoomApprovalJoinDenialUnsigned,
        RoomApprovalJoinRequestUnsigned, RoomApprovalJoinSecretProofUnsigned,
        RoomApprovalJoinStatusResponse, RoomApprovalJoinStatusResponseUnsigned,
        SignedRoomApprovalJoinAdmission, SignedRoomApprovalJoinDenial,
        SignedRoomApprovalJoinRequest, SignedRoomApprovalJoinSecretProof,
        derive_room_approval_join_admission_id, derive_room_approval_join_denial_resolution_id,
        derive_room_approval_join_secret_commitment,
    },
    room_branding_provider::{RoomBrandingProviderClaim, RoomBrandingProviderClaimUnsigned},
    room_durability::{RoomDurabilityClaimUnsigned, SignedRoomDurabilityClaim},
    room_join_session::{
        RoomJoinSessionProofUnsigned, RoomJoinSessionRequestProofUnsigned, RoomJoinSessionRole,
        SignedRoomJoinSessionProof, SignedRoomJoinSessionRequestProof,
    },
    room_live::{RoomProviderHintUnsigned, SignedRoomProviderHint},
    room_member_profile_card::{RoomMemberProfileCard, RoomMemberProfileCardUnsigned},
    room_metadata_acceptance::{
        RoomMetadataAcceptanceReceipt, RoomMetadataAcceptanceReceiptUnsigned,
    },
    room_open_join::{RoomOpenJoinRequestUnsigned, SignedRoomOpenJoinRequest},
    room_operation::{RoomOperationUnsigned, SignedRoomOperation},
    room_scoped_operation::{RoomScopedOperationUnsigned, SignedRoomScopedOperation},
    room_scoped_session::{RoomScopedProofUnsigned, RoomScopedSessionRole, SignedRoomScopedProof},
    room_session::{RoomSessionProofUnsigned, SignedRoomSessionProof},
    room_sibling_session::{RoomSiblingProofUnsigned, SignedRoomSiblingProof},
    room_terminal_governance::{
        RoomTerminalGovernanceAcceptanceReceipt, RoomTerminalGovernanceAcceptanceReceiptUnsigned,
    },
    sender_authority::{CurrentCarriageProof, CurrentCarriageProofUnsigned},
    space_attachment_grant::{SpaceAttachmentKeyGrant, SpaceAttachmentKeyGrantUnsigned},
    space_blob_preflight::{
        SPACE_BLOB_PREFLIGHT_PROTOCOL_DISCRIMINATOR, SignedSpaceBlobPreflightProof,
        SpaceBlobPreflightProofUnsigned, SpaceBlobPreflightRole,
    },
    stream_resume::{StreamResumeCapability, StreamResumeCapabilityUnsigned},
    stream_session::{StreamSessionProof, StreamSessionProofUnsigned},
    wire::{Ed25519PublicKey, Ed25519Signature, WireVersion},
};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use crate::{
    CryptoError,
    provider::{SigningSecret, verify_strict},
};

pub(crate) fn sign_pairing_recovery_request(
    signing_key: &SigningSecret,
    unsigned: PairingRecoveryRequestUnsigned,
) -> Result<PairingRecoveryRequest, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::PairingRecoveryFailed)?;
    let requester_signature = sign_canonical(
        signing_key,
        SignatureDomain::PairingRecoveryRequest,
        &unsigned,
    )?;
    Ok(PairingRecoveryRequest {
        version: WireVersion::new(),
        unsigned,
        requester_signature,
    })
}

pub(crate) fn sign_pairing_recovery_bootstrap(
    signing_key: &SigningSecret,
    unsigned: PairingRecoveryBootstrapUnsigned,
) -> Result<PairingRecoveryBootstrap, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::PairingRecoveryFailed)?;
    let source_signature = sign_canonical(
        signing_key,
        SignatureDomain::PairingRecoveryBootstrap,
        &unsigned,
    )?;
    Ok(PairingRecoveryBootstrap {
        version: WireVersion::new(),
        unsigned,
        source_signature,
    })
}

pub(crate) fn sign_pairing_recovery_installed(
    signing_key: &SigningSecret,
    unsigned: PairingRecoveryInstalledUnsigned,
) -> Result<PairingRecoveryInstalled, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::PairingRecoveryFailed)?;
    let requester_signature = sign_canonical(
        signing_key,
        SignatureDomain::PairingRecoveryInstalled,
        &unsigned,
    )?;
    Ok(PairingRecoveryInstalled {
        version: WireVersion::new(),
        unsigned,
        requester_signature,
    })
}

pub(crate) fn verify_pairing_recovery_request_signature(
    signing_public_key: Ed25519PublicKey,
    request: &PairingRecoveryRequest,
) -> Result<(), CryptoError> {
    request
        .validate_shape()
        .map_err(|_| CryptoError::PairingRecoveryFailed)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::PairingRecoveryRequest,
        &request.unsigned,
        request.requester_signature,
    )
}

pub fn verify_pairing_recovery_bootstrap_signature(
    signing_public_key: Ed25519PublicKey,
    bootstrap: &PairingRecoveryBootstrap,
) -> Result<(), CryptoError> {
    bootstrap
        .validate_shape()
        .map_err(|_| CryptoError::PairingRecoveryFailed)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::PairingRecoveryBootstrap,
        &bootstrap.unsigned,
        bootstrap.source_signature,
    )
}

pub(crate) fn verify_pairing_recovery_installed_signature(
    signing_public_key: Ed25519PublicKey,
    installed: &PairingRecoveryInstalled,
) -> Result<(), CryptoError> {
    installed
        .validate_shape()
        .map_err(|_| CryptoError::PairingRecoveryFailed)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::PairingRecoveryInstalled,
        &installed.unsigned,
        installed.requester_signature,
    )
}

pub(crate) fn sign_root_governance(
    signing_key: &SigningSecret,
    unsigned: RootGovernanceUnsigned,
) -> Result<RootGovernanceEnvelope, CryptoError> {
    unsigned
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let root_signature = sign_canonical(signing_key, SignatureDomain::RootGovernance, &unsigned)?;
    Ok(RootGovernanceEnvelope {
        version: WireVersion::new(),
        unsigned,
        root_signature,
    })
}

pub fn verify_root_governance(
    account_id: AccountId,
    envelope: &RootGovernanceEnvelope,
) -> Result<(), CryptoError> {
    if envelope.unsigned.id_body.account_id != account_id {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    envelope
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        Ed25519PublicKey::from_bytes(account_id.into_bytes()),
        SignatureDomain::RootGovernance,
        &envelope.unsigned,
        envelope.root_signature,
    )
}

pub(crate) fn sign_manifest_checkpoint(
    signing_key: &SigningSecret,
    unsigned: DeviceManifestCheckpointUnsigned,
) -> Result<DeviceManifestCheckpoint, CryptoError> {
    unsigned
        .validate_head_order()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let root_signature = sign_canonical(signing_key, SignatureDomain::DeviceManifest, &unsigned)?;
    Ok(DeviceManifestCheckpoint {
        version: WireVersion::new(),
        unsigned,
        root_signature,
    })
}

pub fn verify_manifest_checkpoint(
    account_id: AccountId,
    checkpoint: &DeviceManifestCheckpoint,
) -> Result<(), CryptoError> {
    if checkpoint.unsigned.account_id != account_id {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    checkpoint
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        Ed25519PublicKey::from_bytes(account_id.into_bytes()),
        SignatureDomain::DeviceManifest,
        &checkpoint.unsigned,
        checkpoint.root_signature,
    )
}

pub(crate) fn sign_device_operation(
    signing_key: &SigningSecret,
    unsigned: SignedOpUnsigned,
) -> Result<SignedOp, CryptoError> {
    unsigned
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature =
        sign_canonical(signing_key, SignatureDomain::DeviceOperation, &unsigned)?;
    Ok(SignedOp {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

pub fn verify_device_operation(
    signing_public_key: Ed25519PublicKey,
    operation: &SignedOp,
) -> Result<(), CryptoError> {
    operation
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::DeviceOperation,
        &operation.unsigned,
        operation.device_signature,
    )
}

pub(crate) fn sign_mailbox_device_command(
    signing_key: &SigningSecret,
    unsigned: MailboxDeviceCommandUnsigned,
) -> Result<MailboxDeviceCommand, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature = sign_canonical(signing_key, SignatureDomain::MailboxCommand, &unsigned)?;
    Ok(MailboxDeviceCommand {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

pub fn verify_mailbox_device_command_signature(
    signing_public_key: Ed25519PublicKey,
    command: &MailboxDeviceCommand,
) -> Result<(), CryptoError> {
    command
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::MailboxCommand,
        &command.unsigned,
        command.device_signature,
    )
}

pub(crate) fn sign_friend_request(
    signing_key: &SigningSecret,
    unsigned: FriendRequestUnsigned,
) -> Result<SignedFriendRequest, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature = sign_canonical(signing_key, SignatureDomain::FriendRequest, &unsigned)?;
    Ok(SignedFriendRequest {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

/// Verifies canonical shape and signature against the supplied public key only.
/// Manifest, device and relationship epoch authority require separate admission.
pub fn verify_friend_request_signature(
    public_key: Ed25519PublicKey,
    value: &SignedFriendRequest,
) -> Result<(), CryptoError> {
    value
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        public_key,
        SignatureDomain::FriendRequest,
        &value.unsigned,
        value.device_signature,
    )
}

pub(crate) fn sign_friend_rejection(
    signing_key: &SigningSecret,
    unsigned: FriendRejectionUnsigned,
) -> Result<SignedFriendRejection, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature =
        sign_canonical(signing_key, SignatureDomain::FriendRejection, &unsigned)?;
    Ok(SignedFriendRejection {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

/// Verifies canonical shape and signature against the supplied public key only.
/// Manifest, device and relationship epoch authority require separate admission.
pub fn verify_friend_rejection_signature(
    public_key: Ed25519PublicKey,
    value: &SignedFriendRejection,
) -> Result<(), CryptoError> {
    value
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        public_key,
        SignatureDomain::FriendRejection,
        &value.unsigned,
        value.device_signature,
    )
}

pub(crate) fn sign_friend_cancellation(
    signing_key: &SigningSecret,
    unsigned: FriendCancellationUnsigned,
) -> Result<SignedFriendCancellation, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature =
        sign_canonical(signing_key, SignatureDomain::FriendCancellation, &unsigned)?;
    Ok(SignedFriendCancellation {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

/// Verifies canonical shape and signature against the supplied public key only.
/// Manifest, device and relationship epoch authority require separate admission.
pub fn verify_friend_cancellation_signature(
    public_key: Ed25519PublicKey,
    value: &SignedFriendCancellation,
) -> Result<(), CryptoError> {
    value
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        public_key,
        SignatureDomain::FriendCancellation,
        &value.unsigned,
        value.device_signature,
    )
}

pub(crate) fn sign_relationship_event(
    signing_key: &SigningSecret,
    unsigned: RelationshipEventUnsigned,
) -> Result<SignedRelationshipEvent, CryptoError> {
    unsigned
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature =
        sign_canonical(signing_key, SignatureDomain::RelationshipEvent, &unsigned)?;
    Ok(SignedRelationshipEvent {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

/// Verifies event integrity and signature against the supplied key only.
///
/// Account, manifest, generation, governance, and lane authority must be
/// checked by the relationship reducer before this result grants authority.
pub fn verify_relationship_event_signature(
    signing_public_key: Ed25519PublicKey,
    event: &SignedRelationshipEvent,
) -> Result<(), CryptoError> {
    event
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::RelationshipEvent,
        &event.unsigned,
        event.device_signature,
    )
}

pub(crate) fn sign_room_operation(
    signing_key: &SigningSecret,
    unsigned: RoomOperationUnsigned,
) -> Result<SignedRoomOperation, CryptoError> {
    unsigned
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature = sign_canonical(signing_key, SignatureDomain::RoomOperation, &unsigned)?;
    Ok(SignedRoomOperation {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

/// Verifies integrity and signature against one supplied device key only.
///
/// Account manifest, current account governance, room membership, room
/// governance, and author-lane authority remain separate checks.
pub fn verify_room_operation_signature(
    signing_public_key: Ed25519PublicKey,
    operation: &SignedRoomOperation,
) -> Result<(), CryptoError> {
    operation
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::RoomOperation,
        &operation.unsigned,
        operation.device_signature,
    )
}

pub(crate) fn sign_room_scoped_operation(
    signing_key: &SigningSecret,
    unsigned: RoomScopedOperationUnsigned,
) -> Result<SignedRoomScopedOperation, CryptoError> {
    unsigned
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature =
        sign_canonical(signing_key, SignatureDomain::RoomScopedOperation, &unsigned)?;
    Ok(SignedRoomScopedOperation {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

/// Verifies the supplied device key and scoped transcript, not account, grant,
/// partition membership, generation proof or predecessor closure authority.
pub fn verify_room_scoped_operation_signature(
    signing_public_key: Ed25519PublicKey,
    operation: &SignedRoomScopedOperation,
) -> Result<(), CryptoError> {
    operation
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::RoomScopedOperation,
        &operation.unsigned,
        operation.device_signature,
    )
}

pub(crate) fn sign_room_open_join_request(
    signing_key: &SigningSecret,
    unsigned: RoomOpenJoinRequestUnsigned,
) -> Result<SignedRoomOpenJoinRequest, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature =
        sign_canonical(signing_key, SignatureDomain::RoomOpenJoinRequest, &unsigned)?;
    Ok(SignedRoomOpenJoinRequest {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

/// Verifies the stable OPEN join request signature against one supplied device key.
/// Account governance, device generation, route, challenge, and room authority remain separate.
pub fn verify_room_open_join_request_signature(
    signing_public_key: Ed25519PublicKey,
    request: &SignedRoomOpenJoinRequest,
) -> Result<(), CryptoError> {
    request
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::RoomOpenJoinRequest,
        &request.unsigned,
        request.device_signature,
    )
}

pub(crate) fn sign_room_approval_join_request(
    signing_key: &SigningSecret,
    unsigned: RoomApprovalJoinRequestUnsigned,
) -> Result<SignedRoomApprovalJoinRequest, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature = sign_canonical(
        signing_key,
        SignatureDomain::RoomApprovalJoinRequest,
        &unsigned,
    )?;
    Ok(SignedRoomApprovalJoinRequest {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

/// Verifies one stable approval-required join request against one supplied device key.
/// Account, manifest, link, room, and current authority remain separate checks.
pub fn verify_room_approval_join_request_signature(
    signing_public_key: Ed25519PublicKey,
    request: &SignedRoomApprovalJoinRequest,
) -> Result<(), CryptoError> {
    request
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::RoomApprovalJoinRequest,
        &request.unsigned,
        request.device_signature,
    )
}

pub(crate) fn sign_room_approval_join_admission(
    signing_key: &SigningSecret,
    unsigned: RoomApprovalJoinAdmissionUnsigned,
) -> Result<SignedRoomApprovalJoinAdmission, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let admission_id = derive_room_approval_join_admission_id(&unsigned)
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let signature_body = RoomApprovalJoinAdmissionSignatureBody {
        version: WireVersion::new(),
        admission_id,
        unsigned: unsigned.clone(),
    };
    let device_signature = sign_canonical(
        signing_key,
        SignatureDomain::RoomApprovalJoinAdmission,
        &signature_body,
    )?;
    Ok(SignedRoomApprovalJoinAdmission {
        version: WireVersion::new(),
        admission_id,
        unsigned,
        device_signature,
    })
}

/// Verifies admission provenance only. Current admin authority remains a separate check.
pub fn verify_room_approval_join_admission_signature(
    signing_public_key: Ed25519PublicKey,
    admission: &SignedRoomApprovalJoinAdmission,
) -> Result<(), CryptoError> {
    admission
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::RoomApprovalJoinAdmission,
        &admission.signature_body(),
        admission.device_signature,
    )
}

pub(crate) fn sign_room_approval_join_denial(
    signing_key: &SigningSecret,
    unsigned: RoomApprovalJoinDenialUnsigned,
) -> Result<SignedRoomApprovalJoinDenial, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let resolution_id = derive_room_approval_join_denial_resolution_id(&unsigned)
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let signature_body = RoomApprovalJoinDenialSignatureBody {
        version: WireVersion::new(),
        resolution_id,
        unsigned: unsigned.clone(),
    };
    let device_signature = sign_canonical(
        signing_key,
        SignatureDomain::RoomApprovalJoinDenial,
        &signature_body,
    )?;
    Ok(SignedRoomApprovalJoinDenial {
        version: WireVersion::new(),
        resolution_id,
        unsigned,
        device_signature,
    })
}

/// Verifies denial provenance only. Current admin authority remains a separate check.
pub fn verify_room_approval_join_denial_signature(
    signing_public_key: Ed25519PublicKey,
    denial: &SignedRoomApprovalJoinDenial,
) -> Result<(), CryptoError> {
    denial
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::RoomApprovalJoinDenial,
        &denial.signature_body(),
        denial.device_signature,
    )
}

pub(crate) fn sign_room_approval_join_status(
    signing_key: &SigningSecret,
    unsigned: RoomApprovalJoinStatusResponseUnsigned,
) -> Result<RoomApprovalJoinStatusResponse, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let provider_signature = sign_canonical(
        signing_key,
        SignatureDomain::RoomApprovalJoinStatus,
        &unsigned,
    )?;
    Ok(RoomApprovalJoinStatusResponse {
        version: WireVersion::new(),
        unsigned,
        provider_signature,
    })
}

/// Verifies the current session provider's exact approval-status receipt.
/// Current room membership and admin authority remain separate app-layer checks.
pub fn verify_room_approval_join_status_signature(
    signing_public_key: Ed25519PublicKey,
    response: &RoomApprovalJoinStatusResponse,
) -> Result<(), CryptoError> {
    response
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::RoomApprovalJoinStatus,
        response.signature_body(),
        response.provider_signature,
    )
}

pub(crate) fn sign_room_approval_join_secret_proof(
    signing_key: &SigningSecret,
    unsigned: RoomApprovalJoinSecretProofUnsigned,
) -> Result<SignedRoomApprovalJoinSecretProof, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature = sign_canonical(
        signing_key,
        SignatureDomain::RoomApprovalJoinSecretProof,
        &unsigned,
    )?;
    Ok(SignedRoomApprovalJoinSecretProof {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

/// Verifies the ephemeral bearer-secret proof signature only.
/// Session identity, transcript, exporter, link commitment, and authority remain separate checks.
pub fn verify_room_approval_join_secret_proof_signature(
    signing_public_key: Ed25519PublicKey,
    proof: &SignedRoomApprovalJoinSecretProof,
) -> Result<(), CryptoError> {
    proof
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::RoomApprovalJoinSecretProof,
        &proof.unsigned,
        proof.device_signature,
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomApprovalJoinSecretProofExpectation {
    pub transcript_digest: RoomJoinSessionTranscriptDigest,
    pub request_digest: RoomApprovalJoinRequestDigest,
    pub link_id: RoomJoinLinkId,
    pub link_generation: u64,
    pub link_create_operation_id: RoomOperationId,
    pub exporter_binding: [u8; 32],
    pub secret_commitment: RoomJoinLinkSecretCommitment,
}

/// Verifies signature, exact session/link selectors, and active bearer-secret commitment.
pub fn verify_room_approval_join_secret_proof(
    signing_public_key: Ed25519PublicKey,
    proof: &SignedRoomApprovalJoinSecretProof,
    expected: RoomApprovalJoinSecretProofExpectation,
) -> Result<(), CryptoError> {
    verify_room_approval_join_secret_proof_signature(signing_public_key, proof)?;

    let unsigned = &proof.unsigned;
    let derived_commitment = derive_room_approval_join_secret_commitment(&unsigned.bearer_secret);
    let commitment_matches = bool::from(
        derived_commitment
            .as_bytes()
            .ct_eq(expected.secret_commitment.as_bytes()),
    );
    let selectors_match = unsigned.transcript_digest == expected.transcript_digest
        && unsigned.request_digest == expected.request_digest
        && unsigned.link_id == expected.link_id
        && unsigned.link_generation == expected.link_generation
        && unsigned.link_create_operation_id == expected.link_create_operation_id
        && unsigned.exporter_binding == expected.exporter_binding;
    if selectors_match && commitment_matches {
        Ok(())
    } else {
        Err(CryptoError::SelectorMismatch)
    }
}

pub(crate) fn sign_room_provider_hint(
    signing_key: &SigningSecret,
    unsigned: RoomProviderHintUnsigned,
) -> Result<SignedRoomProviderHint, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature =
        sign_canonical(signing_key, SignatureDomain::RoomProviderHint, &unsigned)?;
    Ok(SignedRoomProviderHint {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

pub(crate) fn sign_content_provider_claim(
    signing_key: &SigningSecret,
    unsigned: ContentProviderClaimUnsigned,
) -> Result<ContentProviderClaim, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature = sign_canonical(
        signing_key,
        SignatureDomain::ContentProviderClaim,
        &unsigned,
    )?;
    Ok(ContentProviderClaim {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

pub(crate) fn sign_room_branding_provider_claim(
    signing_key: &SigningSecret,
    unsigned: RoomBrandingProviderClaimUnsigned,
) -> Result<RoomBrandingProviderClaim, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature = sign_canonical(
        signing_key,
        SignatureDomain::RoomBrandingProviderClaim,
        &unsigned,
    )?;
    Ok(RoomBrandingProviderClaim {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

pub(crate) fn sign_space_attachment_key_grant(
    signing_key: &SigningSecret,
    unsigned: SpaceAttachmentKeyGrantUnsigned,
) -> Result<SpaceAttachmentKeyGrant, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature = sign_canonical(
        signing_key,
        SignatureDomain::SpaceAttachmentKeyGrant,
        &unsigned,
    )?;
    Ok(SpaceAttachmentKeyGrant {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

/// Verifies grant shape and signature against one supplied grantor device key.
///
/// Current manifest, membership, delegation, replay, descriptor, and retention
/// authority remain separate admission checks.
pub fn verify_space_attachment_key_grant_signature(
    signing_public_key: Ed25519PublicKey,
    grant: &SpaceAttachmentKeyGrant,
) -> Result<(), CryptoError> {
    grant
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::SpaceAttachmentKeyGrant,
        &grant.unsigned,
        grant.device_signature,
    )
}

/// Verifies claim and nested route signatures against one supplied device key.
///
/// Audience authority, current manifest, replay high-water, and possession are
/// separate admission checks.
pub fn verify_content_provider_claim_signature(
    signing_public_key: Ed25519PublicKey,
    claim: &ContentProviderClaim,
) -> Result<(), CryptoError> {
    claim
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::ContentProviderClaim,
        &claim.unsigned,
        claim.device_signature,
    )?;
    if let Some(route) = &claim.unsigned.route {
        verify_device_route_signature(signing_public_key, route)?;
    }
    Ok(())
}

/// Verifies branding claim and nested route signatures against one supplied
/// provider device key.
///
/// Current room avatar equality, membership, ban state, current manifest,
/// replay high-water, and local blob custody remain separate admission checks.
pub fn verify_room_branding_provider_claim_signature(
    signing_public_key: Ed25519PublicKey,
    claim: &RoomBrandingProviderClaim,
) -> Result<(), CryptoError> {
    claim
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::RoomBrandingProviderClaim,
        &claim.unsigned,
        claim.device_signature,
    )?;
    if let Some(route) = &claim.unsigned.route {
        verify_device_route_signature(signing_public_key, route)?;
    }
    Ok(())
}

/// Verifies provider and nested route signatures against one supplied device key.
///
/// Current manifest, room membership, ban state, replay high-water, and actual
/// retained content remain separate checks.
pub fn verify_room_provider_hint_signature(
    signing_public_key: Ed25519PublicKey,
    hint: &SignedRoomProviderHint,
) -> Result<(), CryptoError> {
    hint.validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::RoomProviderHint,
        &hint.unsigned,
        hint.device_signature,
    )?;
    if let Some(route) = &hint.unsigned.route {
        verify_device_route_signature(signing_public_key, route)?;
    }
    Ok(())
}

pub(crate) fn sign_room_durability_claim(
    signing_key: &SigningSecret,
    unsigned: RoomDurabilityClaimUnsigned,
) -> Result<SignedRoomDurabilityClaim, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature =
        sign_canonical(signing_key, SignatureDomain::RoomDurabilityClaim, &unsigned)?;
    Ok(SignedRoomDurabilityClaim {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

pub(crate) fn sign_stream_resume_capability(
    signing_key: &SigningSecret,
    unsigned: StreamResumeCapabilityUnsigned,
) -> Result<StreamResumeCapability, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature = sign_canonical(
        signing_key,
        SignatureDomain::StreamResumeCapability,
        &unsigned,
    )?;
    Ok(StreamResumeCapability {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

pub(crate) fn verify_stream_resume_capability_signature(
    signing_public_key: Ed25519PublicKey,
    capability: &StreamResumeCapability,
) -> Result<(), CryptoError> {
    capability
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::StreamResumeCapability,
        &capability.unsigned,
        capability.device_signature,
    )
}

pub(crate) fn sign_stream_session_proof(
    signing_key: &SigningSecret,
    unsigned: StreamSessionProofUnsigned,
) -> Result<StreamSessionProof, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature =
        sign_canonical(signing_key, SignatureDomain::StreamSessionProof, &unsigned)?;
    Ok(StreamSessionProof {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

pub(crate) fn sign_audio_session_proof(
    signing_key: &SigningSecret,
    unsigned: AudioSessionProofUnsigned,
) -> Result<AudioSessionProof, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let signing_public_key = signing_key.public_key();
    let device_signature =
        sign_canonical(signing_key, SignatureDomain::AudioSessionProof, &unsigned)?;
    Ok(AudioSessionProof {
        version: WireVersion::new(),
        unsigned,
        signing_public_key,
        device_signature,
    })
}

pub fn verify_audio_session_proof_signature(
    signing_public_key: Ed25519PublicKey,
    proof: &AudioSessionProof,
) -> Result<(), CryptoError> {
    proof
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    if proof.signing_public_key != signing_public_key {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    verify_canonical(
        signing_public_key,
        SignatureDomain::AudioSessionProof,
        &proof.unsigned,
        proof.device_signature,
    )
}

pub fn verify_stream_session_proof_signature(
    signing_public_key: Ed25519PublicKey,
    proof: &StreamSessionProof,
) -> Result<(), CryptoError> {
    proof
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::StreamSessionProof,
        &proof.unsigned,
        proof.device_signature,
    )
}

/// Verifies one durability-claim signature against a supplied device key.
///
/// Current manifest, room membership, accepted checkpoint, and replay state
/// remain separate checks.
pub fn verify_room_durability_claim_signature(
    signing_public_key: Ed25519PublicKey,
    claim: &SignedRoomDurabilityClaim,
) -> Result<(), CryptoError> {
    claim
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::RoomDurabilityClaim,
        &claim.unsigned,
        claim.device_signature,
    )
}

pub(crate) fn sign_room_session_proof(
    signing_key: &SigningSecret,
    unsigned: RoomSessionProofUnsigned,
) -> Result<SignedRoomSessionProof, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let domain = if unsigned.role == hub_core::room_session::RoomSessionRole::INITIATOR {
        SignatureDomain::RoomSessionInitiatorProof
    } else {
        SignatureDomain::RoomSessionResponderProof
    };
    let device_signature = sign_canonical(signing_key, domain, &unsigned)?;
    Ok(SignedRoomSessionProof {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

pub(crate) fn sign_room_join_session_proof(
    signing_key: &SigningSecret,
    unsigned: RoomJoinSessionProofUnsigned,
) -> Result<SignedRoomJoinSessionProof, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let domain = if unsigned.role == RoomJoinSessionRole::REQUESTER {
        SignatureDomain::RoomJoinRequesterSessionProof
    } else {
        SignatureDomain::RoomJoinProviderSessionProof
    };
    let device_signature = sign_canonical(signing_key, domain, &unsigned)?;
    Ok(SignedRoomJoinSessionProof {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

pub(crate) fn sign_room_join_session_request_proof(
    signing_key: &SigningSecret,
    unsigned: RoomJoinSessionRequestProofUnsigned,
) -> Result<SignedRoomJoinSessionRequestProof, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature = sign_canonical(
        signing_key,
        SignatureDomain::RoomJoinRequesterSubmitProof,
        &unsigned,
    )?;
    Ok(SignedRoomJoinSessionRequestProof {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

/// Verifies one room-session proof against a supplied device key only.
///
/// Current manifest and room membership authority remain separate checks.
pub fn verify_room_session_proof_signature(
    signing_public_key: Ed25519PublicKey,
    proof: &SignedRoomSessionProof,
) -> Result<(), CryptoError> {
    proof
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let domain = if proof.unsigned.role == hub_core::room_session::RoomSessionRole::INITIATOR {
        SignatureDomain::RoomSessionInitiatorProof
    } else {
        SignatureDomain::RoomSessionResponderProof
    };
    verify_canonical(
        signing_public_key,
        domain,
        &proof.unsigned,
        proof.device_signature,
    )
}

pub(crate) fn sign_room_scoped_session_proof(
    signing_key: &SigningSecret,
    unsigned: RoomScopedProofUnsigned,
) -> Result<SignedRoomScopedProof, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let domain = if unsigned.role == RoomScopedSessionRole::INITIATOR {
        SignatureDomain::RoomScopedSessionInitiatorProof
    } else {
        SignatureDomain::RoomScopedSessionResponderProof
    };
    let device_signature = sign_canonical(signing_key, domain, &unsigned)?;
    Ok(SignedRoomScopedProof {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

/// Verifies one scoped room-session proof against a supplied device key only.
///
/// Current manifest and room membership/visibility authority remain separate
/// checks.
pub fn verify_room_scoped_session_proof_signature(
    signing_public_key: Ed25519PublicKey,
    proof: &SignedRoomScopedProof,
) -> Result<(), CryptoError> {
    proof
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let domain = if proof.unsigned.role == RoomScopedSessionRole::INITIATOR {
        SignatureDomain::RoomScopedSessionInitiatorProof
    } else {
        SignatureDomain::RoomScopedSessionResponderProof
    };
    verify_canonical(
        signing_public_key,
        domain,
        &proof.unsigned,
        proof.device_signature,
    )
}

pub fn verify_room_join_session_proof_signature(
    signing_public_key: Ed25519PublicKey,
    proof: &SignedRoomJoinSessionProof,
) -> Result<(), CryptoError> {
    proof
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let domain = if proof.unsigned.role == RoomJoinSessionRole::REQUESTER {
        SignatureDomain::RoomJoinRequesterSessionProof
    } else {
        SignatureDomain::RoomJoinProviderSessionProof
    };
    verify_canonical(
        signing_public_key,
        domain,
        &proof.unsigned,
        proof.device_signature,
    )
}

pub fn verify_room_join_session_request_proof_signature(
    signing_public_key: Ed25519PublicKey,
    proof: &SignedRoomJoinSessionRequestProof,
) -> Result<(), CryptoError> {
    proof
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::RoomJoinRequesterSubmitProof,
        &proof.unsigned,
        proof.device_signature,
    )
}

pub(crate) fn sign_room_sibling_proof(
    signing_key: &SigningSecret,
    unsigned: RoomSiblingProofUnsigned,
) -> Result<SignedRoomSiblingProof, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let domain = if unsigned.role == hub_core::room_sibling_session::RoomSiblingRole::RECEIVER {
        SignatureDomain::RoomSiblingBootstrapInitiatorProof
    } else {
        SignatureDomain::RoomSiblingBootstrapResponderProof
    };
    let device_signature = sign_canonical(signing_key, domain, &unsigned)?;
    Ok(SignedRoomSiblingProof {
        version: WireVersion::new(),
        protocol_discriminator: hub_core::room_sibling_session::ROOM_SIBLING_PROTOCOL_DISCRIMINATOR,
        unsigned,
        device_signature,
    })
}

/// Verifies one sibling Space bootstrap proof against a supplied device key only.
///
/// Current manifest, synchronized discovery intent, and room authority remain
/// separate checks.
pub fn verify_room_sibling_proof_signature(
    signing_public_key: Ed25519PublicKey,
    proof: &SignedRoomSiblingProof,
) -> Result<(), CryptoError> {
    proof
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let domain = if proof.unsigned.role == hub_core::room_sibling_session::RoomSiblingRole::RECEIVER
    {
        SignatureDomain::RoomSiblingBootstrapInitiatorProof
    } else {
        SignatureDomain::RoomSiblingBootstrapResponderProof
    };
    verify_canonical(
        signing_public_key,
        domain,
        &proof.unsigned,
        proof.device_signature,
    )
}

pub(crate) fn sign_space_blob_preflight_proof(
    signing_key: &SigningSecret,
    unsigned: SpaceBlobPreflightProofUnsigned,
) -> Result<SignedSpaceBlobPreflightProof, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let domain = if unsigned.role == SpaceBlobPreflightRole::REQUESTER {
        SignatureDomain::SpaceBlobPreflightRequesterProof
    } else {
        SignatureDomain::SpaceBlobPreflightProviderProof
    };
    let device_signature = sign_canonical(signing_key, domain, &unsigned)?;
    Ok(SignedSpaceBlobPreflightProof {
        version: WireVersion::new(),
        protocol_discriminator: SPACE_BLOB_PREFLIGHT_PROTOCOL_DISCRIMINATOR,
        unsigned,
        device_signature,
    })
}

/// Verifies one Space Blob preflight proof against a supplied device key only.
pub fn verify_space_blob_preflight_proof_signature(
    signing_public_key: Ed25519PublicKey,
    proof: &SignedSpaceBlobPreflightProof,
) -> Result<(), CryptoError> {
    proof
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let domain = if proof.unsigned.role == SpaceBlobPreflightRole::REQUESTER {
        SignatureDomain::SpaceBlobPreflightRequesterProof
    } else {
        SignatureDomain::SpaceBlobPreflightProviderProof
    };
    verify_canonical(
        signing_public_key,
        domain,
        &proof.unsigned,
        proof.device_signature,
    )
}

pub(crate) fn sign_catalog_request(
    signing_key: &SigningSecret,
    unsigned: CatalogRequestUnsigned,
) -> Result<CatalogRequest, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let request_id =
        derive_catalog_request_id(&unsigned).map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature = sign_canonical(
        signing_key,
        SignatureDomain::DeviceCatalogRequest,
        &unsigned,
    )?;
    Ok(CatalogRequest {
        version: WireVersion::new(),
        request_id,
        unsigned,
        device_signature,
    })
}

pub fn verify_catalog_request_signature(
    signing_public_key: Ed25519PublicKey,
    request: &CatalogRequest,
) -> Result<(), CryptoError> {
    request
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::DeviceCatalogRequest,
        &request.unsigned,
        request.device_signature,
    )
}

pub(crate) fn sign_catalog_page(
    signing_key: &SigningSecret,
    unsigned: CatalogPageUnsigned,
) -> Result<CatalogPage, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let page_id =
        derive_catalog_page_id(&unsigned).map_err(|_| CryptoError::InvalidProtocolBody)?;
    let responder_signature =
        sign_canonical(signing_key, SignatureDomain::DeviceCatalogPage, &unsigned)?;
    Ok(CatalogPage {
        version: WireVersion::new(),
        page_id,
        unsigned,
        responder_signature,
    })
}

pub fn verify_catalog_page_signature(
    signing_public_key: Ed25519PublicKey,
    page: &CatalogPage,
) -> Result<(), CryptoError> {
    page.validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::DeviceCatalogPage,
        &page.unsigned,
        page.responder_signature,
    )
}

pub(crate) fn sign_peer_governance_request(
    signing_key: &SigningSecret,
    unsigned: PeerGovernanceRequestUnsigned,
) -> Result<PeerGovernanceRequest, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let request_id = derive_peer_governance_request_id(&unsigned)
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let requester_signature = sign_canonical(
        signing_key,
        SignatureDomain::PeerGovernanceRequest,
        &unsigned,
    )?;
    Ok(PeerGovernanceRequest {
        version: WireVersion::new(),
        request_id,
        unsigned,
        requester_signature,
    })
}

pub fn verify_peer_governance_request_signature(
    signing_public_key: Ed25519PublicKey,
    request: &PeerGovernanceRequest,
) -> Result<(), CryptoError> {
    request
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::PeerGovernanceRequest,
        &request.unsigned,
        request.requester_signature,
    )
}

pub(crate) fn sign_peer_governance_page(
    signing_key: &SigningSecret,
    unsigned: PeerGovernancePageUnsigned,
) -> Result<PeerGovernancePage, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let page_id =
        derive_peer_governance_page_id(&unsigned).map_err(|_| CryptoError::InvalidProtocolBody)?;
    let responder_signature =
        sign_canonical(signing_key, SignatureDomain::PeerGovernancePage, &unsigned)?;
    Ok(PeerGovernancePage {
        version: WireVersion::new(),
        page_id,
        unsigned,
        responder_signature,
    })
}

pub fn verify_peer_governance_page_signature(
    signing_public_key: Ed25519PublicKey,
    page: &PeerGovernancePage,
) -> Result<(), CryptoError> {
    page.validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::PeerGovernancePage,
        &page.unsigned,
        page.responder_signature,
    )
}

pub(crate) fn sign_manifest_refresh_request(
    signing_key: &SigningSecret,
    unsigned: ManifestRefreshRequestUnsigned,
) -> Result<ManifestRefreshRequest, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let request_id = derive_manifest_refresh_request_id(&unsigned)
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let requester_signature = sign_canonical(
        signing_key,
        SignatureDomain::ManifestRefreshRequest,
        &unsigned,
    )?;
    Ok(ManifestRefreshRequest {
        version: WireVersion::new(),
        request_id,
        unsigned,
        requester_signature,
    })
}

pub fn verify_manifest_refresh_request_signature(
    signing_public_key: Ed25519PublicKey,
    request: &ManifestRefreshRequest,
) -> Result<(), CryptoError> {
    request
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::ManifestRefreshRequest,
        &request.unsigned,
        request.requester_signature,
    )
}

pub(crate) fn sign_manifest_refresh_page(
    signing_key: &SigningSecret,
    unsigned: ManifestRefreshPageUnsigned,
) -> Result<ManifestRefreshPage, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let page_id =
        derive_manifest_refresh_page_id(&unsigned).map_err(|_| CryptoError::InvalidProtocolBody)?;
    let responder_signature =
        sign_canonical(signing_key, SignatureDomain::ManifestRefreshPage, &unsigned)?;
    Ok(ManifestRefreshPage {
        version: WireVersion::new(),
        page_id,
        unsigned,
        responder_signature,
    })
}

pub(crate) fn sign_manifest_authority_binding(
    signing_key: &SigningSecret,
    unsigned: ManifestAuthorityBindingUnsigned,
) -> Result<ManifestAuthorityBinding, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let binding_id = derive_manifest_authority_binding_id(&unsigned)
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature = sign_canonical(
        signing_key,
        SignatureDomain::ManifestAuthorityBinding,
        &unsigned,
    )?;
    Ok(ManifestAuthorityBinding {
        version: WireVersion::new(),
        binding_id,
        unsigned,
        device_signature,
    })
}

pub fn verify_manifest_authority_binding_signature(
    signing_public_key: Ed25519PublicKey,
    binding: &ManifestAuthorityBinding,
) -> Result<(), CryptoError> {
    binding
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::ManifestAuthorityBinding,
        &binding.unsigned,
        binding.device_signature,
    )
}

pub fn verify_manifest_refresh_page_signature(
    signing_public_key: Ed25519PublicKey,
    page: &ManifestRefreshPage,
) -> Result<(), CryptoError> {
    page.validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::ManifestRefreshPage,
        &page.unsigned,
        page.responder_signature,
    )
}

pub(crate) fn sign_account_governance_request(
    signing_key: &SigningSecret,
    unsigned: AccountGovernanceRequestUnsigned,
) -> Result<AccountGovernanceRequest, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let request_id = derive_account_governance_request_id(&unsigned)
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let requester_signature = sign_canonical(
        signing_key,
        SignatureDomain::AccountGovernanceRequest,
        &unsigned,
    )?;
    Ok(AccountGovernanceRequest {
        version: WireVersion::new(),
        request_id,
        unsigned,
        requester_signature,
    })
}

pub fn verify_account_governance_request_signature(
    signing_public_key: Ed25519PublicKey,
    request: &AccountGovernanceRequest,
) -> Result<(), CryptoError> {
    request
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::AccountGovernanceRequest,
        &request.unsigned,
        request.requester_signature,
    )
}

pub(crate) fn sign_account_governance_page(
    signing_key: &SigningSecret,
    unsigned: AccountGovernancePageUnsigned,
) -> Result<AccountGovernancePage, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let page_id = derive_account_governance_page_id(&unsigned)
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let responder_signature = sign_canonical(
        signing_key,
        SignatureDomain::AccountGovernancePage,
        &unsigned,
    )?;
    Ok(AccountGovernancePage {
        version: WireVersion::new(),
        page_id,
        unsigned,
        responder_signature,
    })
}

pub fn verify_account_governance_page_signature(
    signing_public_key: Ed25519PublicKey,
    page: &AccountGovernancePage,
) -> Result<(), CryptoError> {
    page.validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::AccountGovernancePage,
        &page.unsigned,
        page.responder_signature,
    )
}

pub(crate) fn sign_hub_card_governance_bootstrap_anchor(
    signing_key: &SigningSecret,
    unsigned: HubCardGovernanceBootstrapAnchorUnsigned,
) -> Result<HubCardGovernanceBootstrapAnchor, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let anchor_id = derive_hub_card_governance_bootstrap_anchor_id(&unsigned)
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let responder_signature = sign_canonical(
        signing_key,
        SignatureDomain::HubCardGovernanceBootstrapAnchor,
        &unsigned,
    )?;
    Ok(HubCardGovernanceBootstrapAnchor {
        version: WireVersion::new(),
        anchor_id,
        unsigned,
        responder_signature,
    })
}

pub fn verify_hub_card_governance_bootstrap_anchor_signature(
    signing_public_key: Ed25519PublicKey,
    anchor: &HubCardGovernanceBootstrapAnchor,
) -> Result<(), CryptoError> {
    anchor
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::HubCardGovernanceBootstrapAnchor,
        &anchor.unsigned,
        anchor.responder_signature,
    )
}

pub(crate) fn sign_hub_card_governance_bootstrap_page(
    signing_key: &SigningSecret,
    unsigned: HubCardGovernanceBootstrapPageUnsigned,
) -> Result<HubCardGovernanceBootstrapPage, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let page_id = derive_hub_card_governance_bootstrap_page_id(&unsigned)
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let responder_signature = sign_canonical(
        signing_key,
        SignatureDomain::HubCardGovernanceBootstrapPage,
        &unsigned,
    )?;
    Ok(HubCardGovernanceBootstrapPage {
        version: WireVersion::new(),
        page_id,
        unsigned,
        responder_signature,
    })
}

pub fn verify_hub_card_governance_bootstrap_page_signature(
    signing_public_key: Ed25519PublicKey,
    page: &HubCardGovernanceBootstrapPage,
) -> Result<(), CryptoError> {
    page.validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::HubCardGovernanceBootstrapPage,
        &page.unsigned,
        page.responder_signature,
    )
}

pub(crate) fn sign_device_route(
    signing_key: &SigningSecret,
    unsigned: DeviceRouteUnsigned,
) -> Result<DeviceRouteEnvelope, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature = sign_canonical(signing_key, SignatureDomain::DeviceRoute, &unsigned)?;
    Ok(DeviceRouteEnvelope {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

pub(crate) fn sign_pairing_stable_device_proof(
    signing_key: &SigningSecret,
    unsigned: PairingStableDeviceProofUnsigned,
) -> Result<PairingStableDeviceProof, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature = sign_canonical(signing_key, SignatureDomain::PairingControl, &unsigned)?;
    Ok(PairingStableDeviceProof {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

pub fn verify_pairing_stable_device_proof(
    signing_public_key: Ed25519PublicKey,
    proof: &PairingStableDeviceProof,
) -> Result<(), CryptoError> {
    proof
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::PairingControl,
        &proof.unsigned,
        proof.device_signature,
    )
}

pub fn verify_device_route_signature(
    signing_public_key: Ed25519PublicKey,
    route: &DeviceRouteEnvelope,
) -> Result<(), CryptoError> {
    route
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::DeviceRoute,
        &route.unsigned,
        route.device_signature,
    )
}

pub(crate) fn sign_hub_card(
    signing_key: &SigningSecret,
    unsigned: HubCardUnsigned,
) -> Result<HubCard, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature = sign_canonical(signing_key, SignatureDomain::HubCard, &unsigned)?;
    Ok(HubCard {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

pub(crate) fn verify_hub_card_signature(card: &HubCard) -> Result<(), CryptoError> {
    card.validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        card.unsigned.signer_public_key,
        SignatureDomain::HubCard,
        &card.unsigned,
        card.device_signature,
    )
}

pub(crate) fn sign_profile_card(
    signing_key: &SigningSecret,
    unsigned: ProfileCardUnsigned,
) -> Result<ProfileCard, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature = sign_canonical(signing_key, SignatureDomain::ProfileCard, &unsigned)?;
    Ok(ProfileCard {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

pub(crate) fn verify_profile_card_signature(card: &ProfileCard) -> Result<(), CryptoError> {
    card.validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        card.unsigned.signer_public_key,
        SignatureDomain::ProfileCard,
        &card.unsigned,
        card.device_signature,
    )
}

pub(crate) fn sign_room_member_profile_card(
    signing_key: &SigningSecret,
    unsigned: RoomMemberProfileCardUnsigned,
) -> Result<RoomMemberProfileCard, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature = sign_canonical(
        signing_key,
        SignatureDomain::RoomMemberProfileCard,
        &unsigned,
    )?;
    Ok(RoomMemberProfileCard {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

pub(crate) fn verify_room_member_profile_card_signature(
    card: &RoomMemberProfileCard,
) -> Result<(), CryptoError> {
    card.validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        card.unsigned.signer_public_key,
        SignatureDomain::RoomMemberProfileCard,
        &card.unsigned,
        card.device_signature,
    )
}

pub(crate) fn sign_packet(
    signing_key: &SigningSecret,
    signable: &PacketSignable,
) -> Result<Ed25519Signature, CryptoError> {
    signable
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    sign_canonical(signing_key, SignatureDomain::Packet, signable)
}

pub fn verify_packet_signature(
    signing_public_key: Ed25519PublicKey,
    envelope: &PacketEnvelope,
) -> Result<(), CryptoError> {
    envelope
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::Packet,
        &envelope.packet_signable(),
        envelope.device_signature,
    )
}

pub(crate) fn sign_current_carriage_proof(
    signing_key: &SigningSecret,
    unsigned: CurrentCarriageProofUnsigned,
) -> Result<CurrentCarriageProof, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature = sign_canonical(
        signing_key,
        SignatureDomain::CurrentCarriageProof,
        &unsigned,
    )?;
    Ok(CurrentCarriageProof {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

pub fn verify_current_carriage_proof_signature(
    signing_public_key: Ed25519PublicKey,
    proof: &CurrentCarriageProof,
) -> Result<(), CryptoError> {
    proof
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::CurrentCarriageProof,
        &proof.unsigned,
        proof.device_signature,
    )
}

pub(crate) fn sign_receipt(
    signing_key: &SigningSecret,
    unsigned: ReceiptUnsigned,
) -> Result<Receipt, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature = sign_canonical(signing_key, SignatureDomain::Receipt, &unsigned)?;
    Ok(Receipt {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

pub(crate) fn sign_room_metadata_acceptance_receipt(
    signing_key: &SigningSecret,
    unsigned: RoomMetadataAcceptanceReceiptUnsigned,
) -> Result<RoomMetadataAcceptanceReceipt, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature = sign_canonical(
        signing_key,
        SignatureDomain::RoomMetadataAcceptanceReceipt,
        &unsigned,
    )?;
    Ok(RoomMetadataAcceptanceReceipt {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

pub fn verify_room_metadata_acceptance_receipt_signature(
    signing_public_key: Ed25519PublicKey,
    receipt: &RoomMetadataAcceptanceReceipt,
) -> Result<(), CryptoError> {
    receipt
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::RoomMetadataAcceptanceReceipt,
        &receipt.unsigned,
        receipt.device_signature,
    )
}

pub fn verify_room_metadata_acceptance_receipt_for_manifest(
    receipt: &RoomMetadataAcceptanceReceipt,
    accepter_manifest: &DeviceManifest,
) -> Result<(), CryptoError> {
    receipt
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    accepter_manifest
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    if receipt.unsigned.accepter_account_id != accepter_manifest.id_body.account_id
        || receipt.unsigned.accepter_manifest_id != accepter_manifest.manifest_id
    {
        return Err(CryptoError::SelectorMismatch);
    }
    let accepter_device = accepter_manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|device| {
            device.device_id == receipt.unsigned.accepter_device_id
                && device.device_generation == receipt.unsigned.accepter_device_generation
        })
        .ok_or(CryptoError::SelectorMismatch)?;
    verify_room_metadata_acceptance_receipt_signature(accepter_device.signing_public_key, receipt)
}

pub(crate) fn sign_room_terminal_governance_acceptance_receipt(
    signing_key: &SigningSecret,
    unsigned: RoomTerminalGovernanceAcceptanceReceiptUnsigned,
) -> Result<RoomTerminalGovernanceAcceptanceReceipt, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature = sign_canonical(
        signing_key,
        SignatureDomain::RoomTerminalGovernanceAcceptanceReceipt,
        &unsigned,
    )?;
    Ok(RoomTerminalGovernanceAcceptanceReceipt {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

pub fn verify_room_terminal_governance_acceptance_receipt_signature(
    signing_public_key: Ed25519PublicKey,
    receipt: &RoomTerminalGovernanceAcceptanceReceipt,
) -> Result<(), CryptoError> {
    receipt
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::RoomTerminalGovernanceAcceptanceReceipt,
        &receipt.unsigned,
        receipt.device_signature,
    )
}

#[derive(Clone)]
/// Proof of a receipt signature against one supplied integral device manifest only.
///
/// This does not prove current account or room authority, terminal semantics, or
/// settlement. The next caller must require a peer-governance guard plus an exact
/// notice and validated terminal causal-closure witness.
pub struct CryptographicallyVerifiedRoomTerminalGovernanceAcceptanceReceipt(
    RoomTerminalGovernanceAcceptanceReceipt,
);

impl CryptographicallyVerifiedRoomTerminalGovernanceAcceptanceReceipt {
    #[must_use]
    pub fn receipt(&self) -> &RoomTerminalGovernanceAcceptanceReceipt {
        &self.0
    }

    #[must_use]
    pub fn into_inner(self) -> RoomTerminalGovernanceAcceptanceReceipt {
        self.0
    }
}

impl std::fmt::Debug for CryptographicallyVerifiedRoomTerminalGovernanceAcceptanceReceipt {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CryptographicallyVerifiedRoomTerminalGovernanceAcceptanceReceipt")
            .field("room_id", &self.0.unsigned.notice.room_id)
            .field(
                "terminal_operation_id",
                &self.0.unsigned.notice.terminal_operation_id,
            )
            .field("accepter_account_id", &self.0.unsigned.accepter_account_id)
            .finish_non_exhaustive()
    }
}

pub fn verify_room_terminal_governance_acceptance_receipt_for_manifest(
    receipt: &RoomTerminalGovernanceAcceptanceReceipt,
    accepter_manifest: &DeviceManifest,
) -> Result<CryptographicallyVerifiedRoomTerminalGovernanceAcceptanceReceipt, CryptoError> {
    receipt
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    accepter_manifest
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    if receipt.unsigned.accepter_account_id != accepter_manifest.id_body.account_id
        || receipt.unsigned.accepter_manifest_id != accepter_manifest.manifest_id
    {
        return Err(CryptoError::SelectorMismatch);
    }
    let accepter_device = accepter_manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|device| {
            device.device_id == receipt.unsigned.accepter_device_id
                && device.device_generation == receipt.unsigned.accepter_device_generation
        })
        .ok_or(CryptoError::SelectorMismatch)?;
    verify_room_terminal_governance_acceptance_receipt_signature(
        accepter_device.signing_public_key,
        receipt,
    )?;
    Ok(CryptographicallyVerifiedRoomTerminalGovernanceAcceptanceReceipt(receipt.clone()))
}

#[derive(Clone)]
pub struct VerifiedReceipt(Receipt);

impl VerifiedReceipt {
    #[must_use]
    pub fn receipt(&self) -> &Receipt {
        &self.0
    }

    #[must_use]
    pub fn into_inner(self) -> Receipt {
        self.0
    }
}

impl std::fmt::Debug for VerifiedReceipt {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("VerifiedReceipt")
            .field("delivery_id", &self.0.unsigned.delivery_id)
            .field("packet_id", &self.0.unsigned.packet_id)
            .field("receiving_device", &self.0.unsigned.receiving_device)
            .finish_non_exhaustive()
    }
}

pub fn verify_receipt_for_manifest(
    receipt: &Receipt,
    recipient_manifest: &DeviceManifest,
) -> Result<VerifiedReceipt, CryptoError> {
    receipt
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    recipient_manifest
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    if receipt.unsigned.recipient_manifest_id != recipient_manifest.manifest_id
        || receipt.unsigned.receiver_account != recipient_manifest.id_body.account_id
    {
        return Err(CryptoError::SelectorMismatch);
    }
    let device = recipient_manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|device| {
            device.device_id == receipt.unsigned.receiving_device
                && device.device_generation == receipt.unsigned.receiving_device_generation
        })
        .ok_or(CryptoError::SelectorMismatch)?;
    verify_canonical(
        device.signing_public_key,
        SignatureDomain::Receipt,
        &receipt.unsigned,
        receipt.device_signature,
    )?;
    Ok(VerifiedReceipt(receipt.clone()))
}

fn sign_canonical<T: CanonicalBody>(
    signing_key: &SigningSecret,
    domain: SignatureDomain,
    body: &T,
) -> Result<Ed25519Signature, CryptoError> {
    let preimage = canonical_preimage(domain, body)?;
    Ok(signing_key.sign(&preimage))
}

fn verify_canonical<T: CanonicalBody>(
    public_key: Ed25519PublicKey,
    domain: SignatureDomain,
    body: &T,
    signature: Ed25519Signature,
) -> Result<(), CryptoError> {
    let preimage = canonical_preimage(domain, body)?;
    verify_strict(public_key, &preimage, signature)
}

fn canonical_preimage<T: CanonicalBody>(
    domain: SignatureDomain,
    body: &T,
) -> Result<Zeroizing<Vec<u8>>, CryptoError> {
    let canonical = Zeroizing::new(
        encode_canonical_body(body).map_err(|_| CryptoError::CanonicalTranscriptFailed)?,
    );
    let preimage = signature_preimage(domain, &canonical)
        .map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
    Ok(Zeroizing::new(preimage))
}

#[cfg(test)]
mod room_branding_provider_tests {
    use hub_core::{
        ids::{AccountId, DeviceId, ManifestId, RoomBrandingBlobHash, RoomBrandingId, RoomId},
        manifest::{
            DeviceRouteDirectAddresses, DeviceRouteEnvelope, DeviceRouteHintMode,
            DeviceRouteUnsigned, RelayUrls,
        },
        room_branding_provider::{RoomBrandingProviderClaim, RoomBrandingProviderClaimUnsigned},
        wire::{Ed25519Signature, WireVersion},
    };
    use zeroize::Zeroizing;

    use super::{SignatureDomain, sign_canonical, verify_room_branding_provider_claim_signature};
    use crate::provider::SigningSecret;

    #[test]
    fn outer_valid_claim_still_rejects_invalid_nested_route_signature() {
        let signing_key = SigningSecret::from_seed(Zeroizing::new([11; 32]));
        let account_id = AccountId::from_bytes([1; 32]);
        let unsigned = RoomBrandingProviderClaimUnsigned {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([2; 32]),
            branding_id: RoomBrandingId::from_bytes([3; 32]),
            blob_hash: RoomBrandingBlobHash::from_bytes([4; 32]),
            encoded_bytes: 1_024,
            provider_account_id: account_id,
            provider_device_id: DeviceId::from_bytes([5; 32]),
            provider_device_generation: 1,
            provider_manifest_id: ManifestId::from_bytes([6; 32]),
            route: Some(DeviceRouteEnvelope {
                version: WireVersion::new(),
                unsigned: DeviceRouteUnsigned {
                    version: WireVersion::new(),
                    account_id,
                    device_id: DeviceId::from_bytes([5; 32]),
                    device_generation: 1,
                    route_generation: 1,
                    issued_at_ms: 100,
                    expires_at_ms: 200,
                    hint_mode: DeviceRouteHintMode::ENDPOINT_ONLY,
                    direct_addresses: DeviceRouteDirectAddresses::new(Vec::new()).unwrap(),
                    relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                },
                device_signature: Ed25519Signature::from_bytes([8; 64]),
            }),
            provider_sequence: 1,
            available: true,
            issued_at_ms: 100,
            expires_at_ms: 200,
        };
        let claim = RoomBrandingProviderClaim {
            version: WireVersion::new(),
            device_signature: sign_canonical(
                &signing_key,
                SignatureDomain::RoomBrandingProviderClaim,
                &unsigned,
            )
            .unwrap(),
            unsigned,
        };

        assert!(
            verify_room_branding_provider_claim_signature(signing_key.public_key(), &claim)
                .is_err()
        );
    }
}
