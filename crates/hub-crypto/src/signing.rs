//! Typed canonical signing and strict verification.

mod channel_epoch_key_grant;
mod channel_object_grant;
mod checkpoint_attestation;
pub(crate) use checkpoint_attestation::sign_checkpoint_attestation;
pub use checkpoint_attestation::verify_checkpoint_attestation_signature;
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
mod presence_state;
pub(crate) use presence_state::sign_presence_state;
pub use presence_state::verify_presence_state_signature;
mod room_member_profile_card;
pub(crate) use room_member_profile_card::sign_room_member_profile_card;
pub use room_member_profile_card::verify_room_member_profile_card;
pub(crate) use room_target_join::sign_room_target_join_request;
pub use room_target_join::verify_room_target_join_request_signature;
mod typing_signal;
pub(crate) use typing_signal::sign_typing_signal;
pub use typing_signal::verify_typing_signal_signature;
mod video_frame;
pub(crate) use video_frame::sign_video_frame;
pub use video_frame::verify_video_frame_signature;
mod voice_frame;
pub(crate) use voice_frame::sign_voice_frame;
pub use voice_frame::verify_voice_frame_signature;
mod voice_link;
pub(crate) use voice_link::sign_voice_link_device_proof;
pub use voice_link::verify_voice_link_device_proof_signature;
mod voice_state;
pub(crate) use voice_state::sign_voice_state;
pub use voice_state::verify_voice_state_signature;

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
    ids::AccountId,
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
    room_scoped_operation::{RoomScopedOperationUnsigned, SignedRoomScopedOperation},
    room_scoped_session::{RoomScopedProofUnsigned, RoomScopedSessionRole, SignedRoomScopedProof},
    sender_authority::{CurrentCarriageProof, CurrentCarriageProofUnsigned},
    stream_resume::{StreamResumeCapability, StreamResumeCapabilityUnsigned},
    stream_session::{StreamSessionProof, StreamSessionProofUnsigned},
    wire::{Ed25519PublicKey, Ed25519Signature, WireVersion},
};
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
    if unsigned.id_body.action_kind == hub_core::wire::GovernanceActionKind::DEVICE_ACTIVATED {
        return Err(CryptoError::InvalidProtocolBody);
    }
    unsigned
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let root_signature = sign_canonical(signing_key, SignatureDomain::RootGovernance, &unsigned)?;
    Ok(RootGovernanceEnvelope::Root(
        hub_core::governance::GovernanceEnvelopeFields {
            version: WireVersion::new(),
            unsigned,
            root_signature,
        },
    ))
}

pub fn verify_root_governance(
    account_id: AccountId,
    envelope: &RootGovernanceEnvelope,
) -> Result<(), CryptoError> {
    if !matches!(envelope, RootGovernanceEnvelope::Root(_)) {
        return Err(CryptoError::InvalidProtocolBody);
    }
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

pub(crate) fn sign_device_activation(
    signing_key: &SigningSecret,
    unsigned: RootGovernanceUnsigned,
) -> Result<RootGovernanceEnvelope, CryptoError> {
    if unsigned.id_body.action_kind != hub_core::wire::GovernanceActionKind::DEVICE_ACTIVATED {
        return Err(CryptoError::InvalidProtocolBody);
    }
    unsigned
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let signature = sign_canonical(signing_key, SignatureDomain::DeviceActivation, &unsigned)?;
    Ok(RootGovernanceEnvelope::Device {
        device: hub_core::governance::DeviceGovernanceEnvelope {
            signing_public_key: signing_key.public_key(),
            envelope: hub_core::governance::GovernanceEnvelopeFields {
                version: WireVersion::new(),
                unsigned,
                root_signature: signature,
            },
        },
    })
}

pub(crate) fn verify_device_activation_signature(
    account_id: AccountId,
    envelope: &RootGovernanceEnvelope,
) -> Result<(), CryptoError> {
    let RootGovernanceEnvelope::Device { device } = envelope else {
        return Err(CryptoError::InvalidProtocolBody);
    };
    envelope
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    if envelope.unsigned.id_body.account_id != account_id {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    verify_canonical(
        device.signing_public_key,
        SignatureDomain::DeviceActivation,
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

pub(crate) fn sign_canonical<T: CanonicalBody>(
    signing_key: &SigningSecret,
    domain: SignatureDomain,
    body: &T,
) -> Result<Ed25519Signature, CryptoError> {
    let preimage = canonical_preimage(domain, body)?;
    Ok(signing_key.sign(&preimage))
}

pub(crate) fn verify_canonical<T: CanonicalBody>(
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
