//! Independent device identity, signing key, and HPKE recipient key.

use std::fmt;

use hub_core::{
    audio_session::{AudioSessionProof, AudioSessionProofUnsigned},
    codec::decode_canonical_body,
    content_provider::{ContentProviderClaim, ContentProviderClaimUnsigned},
    friend_request_control::{
        FriendCancellationUnsigned, FriendRejectionUnsigned, FriendRequestUnsigned,
        SignedFriendCancellation, SignedFriendRejection, SignedFriendRequest,
    },
    governance::{SignedOp, SignedOpUnsigned},
    hub_card::{HubCard, HubCardUnsigned},
    hub_card_governance_bootstrap::{
        HubCardGovernanceBootstrapAnchor, HubCardGovernanceBootstrapAnchorUnsigned,
        HubCardGovernanceBootstrapPage, HubCardGovernanceBootstrapPageUnsigned,
    },
    ids::{DeviceId, EncryptionKeyId},
    manifest::{DeviceRouteEnvelope, DeviceRouteUnsigned, ManifestGovernanceProof},
    manifest_authority::{ManifestAuthorityBinding, ManifestAuthorityBindingUnsigned},
    packet::PacketSignable,
    pairing::{PairingStableDeviceProof, PairingStableDeviceProofUnsigned},
    pairing_recovery::{
        PairingRecoveryBootstrap, PairingRecoveryBootstrapUnsigned, PairingRecoveryInstalled,
        PairingRecoveryInstalledUnsigned, PairingRecoveryRequest, PairingRecoveryRequestUnsigned,
    },
    profile_card::{ProfileCard, ProfileCardUnsigned},
    relationship::{RelationshipEventUnsigned, SignedRelationshipEvent},
    room_approval_join::{
        RoomApprovalJoinAdmissionUnsigned, RoomApprovalJoinDenialUnsigned,
        RoomApprovalJoinRequestUnsigned, RoomApprovalJoinSecretProofUnsigned,
        RoomApprovalJoinStatusResponse, RoomApprovalJoinStatusResponseUnsigned,
        SignedRoomApprovalJoinAdmission, SignedRoomApprovalJoinDenial,
        SignedRoomApprovalJoinRequest, SignedRoomApprovalJoinSecretProof,
    },
    room_branding_provider::{RoomBrandingProviderClaim, RoomBrandingProviderClaimUnsigned},
    room_durability::{RoomDurabilityClaimUnsigned, SignedRoomDurabilityClaim},
    room_join_session::{
        RoomJoinSessionProofUnsigned, RoomJoinSessionRequestProofUnsigned,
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
    room_scoped_session::{RoomScopedProofUnsigned, SignedRoomScopedProof},
    room_session::{RoomSessionProofUnsigned, SignedRoomSessionProof},
    room_sibling_session::{RoomSiblingProofUnsigned, SignedRoomSiblingProof},
    room_terminal_governance::{
        RoomTerminalGovernanceAcceptanceReceipt, RoomTerminalGovernanceAcceptanceReceiptUnsigned,
    },
    sender_authority::{CurrentCarriageProof, CurrentCarriageProofUnsigned},
    space_attachment_grant::{SpaceAttachmentKeyGrant, SpaceAttachmentKeyGrantUnsigned},
    space_blob_preflight::{SignedSpaceBlobPreflightProof, SpaceBlobPreflightProofUnsigned},
    stream_resume::{StreamResumeCapability, StreamResumeCapabilityUnsigned},
    stream_session::{StreamSessionProof, StreamSessionProofUnsigned},
    wire::{Ed25519PublicKey, X25519PublicKey, derive_encryption_key_id},
};
use zeroize::Zeroizing;

use crate::{
    CryptoError, EntropySource,
    provider::{HpkeRecipientSecret, SigningSecret},
    signing::{
        sign_account_governance_page, sign_account_governance_request, sign_audio_session_proof,
        sign_catalog_page, sign_catalog_request, sign_content_provider_claim,
        sign_current_carriage_proof, sign_device_operation, sign_device_route, sign_hub_card,
        sign_hub_card_governance_bootstrap_anchor, sign_hub_card_governance_bootstrap_page,
        sign_mailbox_device_command, sign_manifest_authority_binding, sign_manifest_refresh_page,
        sign_manifest_refresh_request, sign_packet, sign_pairing_recovery_bootstrap,
        sign_pairing_recovery_installed, sign_pairing_recovery_request,
        sign_pairing_stable_device_proof, sign_peer_governance_page, sign_peer_governance_request,
        sign_profile_card, sign_receipt, sign_relationship_event,
        sign_room_approval_join_admission, sign_room_approval_join_denial,
        sign_room_approval_join_request, sign_room_approval_join_secret_proof,
        sign_room_approval_join_status, sign_room_branding_provider_claim,
        sign_room_durability_claim, sign_room_join_session_proof,
        sign_room_join_session_request_proof, sign_room_member_profile_card,
        sign_room_metadata_acceptance_receipt, sign_room_open_join_request, sign_room_operation,
        sign_room_provider_hint, sign_room_scoped_operation, sign_room_scoped_session_proof,
        sign_room_session_proof, sign_room_sibling_proof,
        sign_room_terminal_governance_acceptance_receipt, sign_space_attachment_key_grant,
        sign_space_blob_preflight_proof, sign_stream_resume_capability, sign_stream_session_proof,
        verify_device_operation, verify_device_route_signature,
    },
};

/// Proof that a signed source operation was authored by a specific local device bundle.
///
/// Construction is intentionally restricted to [`DeviceKeyBundle::prove_locally_authored`].
/// Possession proves local key ownership at the crypto boundary; it does not prove current
/// account governance authorization.
pub struct LocallyAuthoredSourceOperation(SignedOp);

impl LocallyAuthoredSourceOperation {
    #[must_use]
    pub fn operation(&self) -> &SignedOp {
        &self.0
    }

    #[must_use]
    pub fn into_operation(self) -> SignedOp {
        self.0
    }
}

impl fmt::Debug for LocallyAuthoredSourceOperation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LocallyAuthoredSourceOperation")
            .field("operation", &self.0)
            .finish()
    }
}

pub struct DeviceSigningKey(SigningSecret);

impl DeviceSigningKey {
    #[must_use]
    pub fn public_key(&self) -> Ed25519PublicKey {
        self.0.public_key()
    }
}

impl fmt::Debug for DeviceSigningKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DeviceSigningKey")
            .field("public_key", &self.public_key())
            .field("secret", &"[REDACTED]")
            .finish()
    }
}

pub struct DeviceEncryptionKey(HpkeRecipientSecret);

impl DeviceEncryptionKey {
    #[must_use]
    pub fn public_key(&self) -> X25519PublicKey {
        self.0.public_key()
    }

    #[must_use]
    pub fn key_id(&self) -> EncryptionKeyId {
        derive_encryption_key_id(&self.public_key())
    }

    pub fn validate(&self) -> Result<(), CryptoError> {
        self.0.validate_keypair()
    }

    pub(crate) fn recipient_secret(&self) -> &HpkeRecipientSecret {
        &self.0
    }
}

impl fmt::Debug for DeviceEncryptionKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DeviceEncryptionKey")
            .field("public_key", &self.public_key())
            .field("key_id", &self.key_id())
            .field("secret", &"[REDACTED]")
            .finish()
    }
}

pub struct DeviceKeyBundle {
    device_id: DeviceId,
    generation: u32,
    signing_key: DeviceSigningKey,
    encryption_key: DeviceEncryptionKey,
}

impl DeviceKeyBundle {
    pub fn generate(
        generation: u32,
        entropy: &mut impl EntropySource,
    ) -> Result<Self, CryptoError> {
        if generation == 0 {
            return Err(CryptoError::InvalidDeviceGeneration);
        }

        let mut device_id = [0_u8; 32];
        entropy.fill(&mut device_id)?;

        let mut signing_seed = Zeroizing::new([0_u8; 32]);
        entropy.fill(&mut signing_seed[..])?;

        let mut encryption_ikm = Zeroizing::new([0_u8; 32]);
        entropy.fill(&mut encryption_ikm[..])?;

        Ok(Self {
            device_id: DeviceId::from_bytes(device_id),
            generation,
            signing_key: DeviceSigningKey(SigningSecret::from_seed(signing_seed)),
            encryption_key: DeviceEncryptionKey(HpkeRecipientSecret::from_ikm(encryption_ikm)),
        })
    }

    pub(crate) fn from_secret_parts(
        device_id: DeviceId,
        generation: u32,
        signing_seed: Zeroizing<[u8; 32]>,
        encryption_secret: Zeroizing<[u8; 32]>,
    ) -> Result<Self, CryptoError> {
        if generation == 0 {
            return Err(CryptoError::InvalidDeviceGeneration);
        }
        Ok(Self {
            device_id,
            generation,
            signing_key: DeviceSigningKey(SigningSecret::from_seed(signing_seed)),
            encryption_key: DeviceEncryptionKey(HpkeRecipientSecret::from_secret_bytes(
                encryption_secret,
            )?),
        })
    }

    pub(crate) fn secret_parts(&self) -> (Zeroizing<[u8; 32]>, Zeroizing<[u8; 32]>) {
        (
            self.signing_key.0.seed_bytes(),
            self.encryption_key.0.secret_bytes(),
        )
    }

    #[must_use]
    pub fn device_id(&self) -> DeviceId {
        self.device_id
    }

    #[must_use]
    pub fn generation(&self) -> u32 {
        self.generation
    }

    #[must_use]
    pub fn signing_key(&self) -> &DeviceSigningKey {
        &self.signing_key
    }

    #[must_use]
    pub fn encryption_key(&self) -> &DeviceEncryptionKey {
        &self.encryption_key
    }

    pub fn sign_operation(&self, unsigned: SignedOpUnsigned) -> Result<SignedOp, CryptoError> {
        unsigned
            .validate_integrity()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.id_body.author_device_id != self.device_id
            || unsigned.id_body.author_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_device_operation(&self.signing_key.0, unsigned)
    }

    pub(crate) fn sign_pairing_recovery_request(
        &self,
        unsigned: PairingRecoveryRequestUnsigned,
    ) -> Result<PairingRecoveryRequest, CryptoError> {
        if unsigned.requester.device_id != self.device_id
            || unsigned.requester.device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_pairing_recovery_request(&self.signing_key.0, unsigned)
    }

    pub(crate) fn sign_pairing_recovery_bootstrap(
        &self,
        unsigned: PairingRecoveryBootstrapUnsigned,
    ) -> Result<PairingRecoveryBootstrap, CryptoError> {
        if unsigned.metadata.source.device_id != self.device_id
            || unsigned.metadata.source.device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_pairing_recovery_bootstrap(&self.signing_key.0, unsigned)
    }

    pub(crate) fn sign_pairing_recovery_installed(
        &self,
        unsigned: PairingRecoveryInstalledUnsigned,
    ) -> Result<PairingRecoveryInstalled, CryptoError> {
        if unsigned.requester.device_id != self.device_id
            || unsigned.requester.device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_pairing_recovery_installed(&self.signing_key.0, unsigned)
    }

    pub fn sign_friend_request(
        &self,
        unsigned: FriendRequestUnsigned,
    ) -> Result<SignedFriendRequest, CryptoError> {
        unsigned
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.target.attempt.author_device_id != self.device_id
            || unsigned.author_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        crate::signing::sign_friend_request(&self.signing_key.0, unsigned)
    }

    pub fn sign_room_target_join_request(
        &self,
        unsigned: hub_core::room_target_join::RoomTargetJoinRequestUnsigned,
    ) -> Result<hub_core::room_target_join::SignedRoomTargetJoinRequest, CryptoError> {
        unsigned
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.requester_device_id != self.device_id
            || unsigned.requester_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        crate::signing::sign_room_target_join_request(&self.signing_key.0, unsigned)
    }

    pub fn sign_friend_rejection(
        &self,
        unsigned: FriendRejectionUnsigned,
    ) -> Result<SignedFriendRejection, CryptoError> {
        unsigned
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.author.device_id != self.device_id
            || unsigned.author.device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        crate::signing::sign_friend_rejection(&self.signing_key.0, unsigned)
    }

    pub fn sign_friend_cancellation(
        &self,
        unsigned: FriendCancellationUnsigned,
    ) -> Result<SignedFriendCancellation, CryptoError> {
        unsigned
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.author.device_id != self.device_id
            || unsigned.author.device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        crate::signing::sign_friend_cancellation(&self.signing_key.0, unsigned)
    }

    pub fn sign_relationship_event(
        &self,
        unsigned: RelationshipEventUnsigned,
    ) -> Result<SignedRelationshipEvent, CryptoError> {
        unsigned
            .validate_integrity()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.id_body.author_device_id != self.device_id
            || unsigned.id_body.author_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_relationship_event(&self.signing_key.0, unsigned)
    }

    pub fn sign_room_operation(
        &self,
        unsigned: RoomOperationUnsigned,
    ) -> Result<SignedRoomOperation, CryptoError> {
        unsigned
            .validate_integrity()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.id_body.author_device_id != self.device_id
            || unsigned.id_body.author_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_room_operation(&self.signing_key.0, unsigned)
    }

    pub fn sign_room_scoped_operation(
        &self,
        unsigned: RoomScopedOperationUnsigned,
    ) -> Result<SignedRoomScopedOperation, CryptoError> {
        unsigned
            .validate_integrity()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.id_body.author_device_id != self.device_id
            || unsigned.id_body.author_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_room_scoped_operation(&self.signing_key.0, unsigned)
    }

    pub fn sign_room_open_join_request(
        &self,
        unsigned: RoomOpenJoinRequestUnsigned,
    ) -> Result<SignedRoomOpenJoinRequest, CryptoError> {
        let operation = &unsigned.operation.unsigned.id_body;
        if unsigned.requester_account_id != operation.author_account_id
            || operation.author_device_id != self.device_id
            || operation.author_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_room_open_join_request(&self.signing_key.0, unsigned)
    }

    pub fn sign_room_approval_join_request(
        &self,
        unsigned: RoomApprovalJoinRequestUnsigned,
    ) -> Result<SignedRoomApprovalJoinRequest, CryptoError> {
        unsigned
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.requester_device_id != self.device_id
            || unsigned.requester_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_room_approval_join_request(&self.signing_key.0, unsigned)
    }

    pub fn sign_room_approval_join_admission(
        &self,
        unsigned: RoomApprovalJoinAdmissionUnsigned,
    ) -> Result<SignedRoomApprovalJoinAdmission, CryptoError> {
        unsigned
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.admitting_admin_device_id != self.device_id
            || unsigned.admitting_admin_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_room_approval_join_admission(&self.signing_key.0, unsigned)
    }

    pub fn sign_room_approval_join_denial(
        &self,
        unsigned: RoomApprovalJoinDenialUnsigned,
    ) -> Result<SignedRoomApprovalJoinDenial, CryptoError> {
        unsigned
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.resolver_device_id != self.device_id
            || unsigned.resolver_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_room_approval_join_denial(&self.signing_key.0, unsigned)
    }

    pub fn sign_room_approval_join_status(
        &self,
        unsigned: RoomApprovalJoinStatusResponseUnsigned,
    ) -> Result<RoomApprovalJoinStatusResponse, CryptoError> {
        sign_room_approval_join_status(&self.signing_key.0, unsigned)
    }

    pub fn sign_room_approval_join_secret_proof(
        &self,
        unsigned: RoomApprovalJoinSecretProofUnsigned,
    ) -> Result<SignedRoomApprovalJoinSecretProof, CryptoError> {
        unsigned
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        sign_room_approval_join_secret_proof(&self.signing_key.0, unsigned)
    }

    pub fn sign_room_provider_hint(
        &self,
        unsigned: RoomProviderHintUnsigned,
    ) -> Result<SignedRoomProviderHint, CryptoError> {
        if unsigned.provider_device_id != self.device_id
            || unsigned.provider_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        if let Some(route) = &unsigned.route {
            verify_device_route_signature(self.signing_key.public_key(), route)?;
        }
        sign_room_provider_hint(&self.signing_key.0, unsigned)
    }

    pub fn sign_content_provider_claim(
        &self,
        unsigned: ContentProviderClaimUnsigned,
    ) -> Result<ContentProviderClaim, CryptoError> {
        if unsigned.provider_device_id != self.device_id
            || unsigned.provider_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        if let Some(route) = &unsigned.route {
            verify_device_route_signature(self.signing_key.public_key(), route)?;
        }
        sign_content_provider_claim(&self.signing_key.0, unsigned)
    }

    pub fn sign_room_branding_provider_claim(
        &self,
        unsigned: RoomBrandingProviderClaimUnsigned,
    ) -> Result<RoomBrandingProviderClaim, CryptoError> {
        if unsigned.provider_device_id != self.device_id
            || unsigned.provider_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        if let Some(route) = &unsigned.route {
            verify_device_route_signature(self.signing_key.public_key(), route)?;
        }
        sign_room_branding_provider_claim(&self.signing_key.0, unsigned)
    }

    pub(crate) fn sign_channel_object_key_grant(
        &self,
        unsigned: hub_core::channel_object_grant::ChannelObjectKeyGrantUnsigned,
    ) -> Result<hub_core::channel_object_grant::ChannelObjectKeyGrant, CryptoError> {
        unsigned
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.aad.grantor_device_id != self.device_id()
            || unsigned.aad.grantor_device_generation != self.generation()
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        crate::signing::sign_channel_object_key_grant(&self.signing_key.0, unsigned)
    }

    pub(crate) fn sign_channel_epoch_key_grant(
        &self,
        unsigned: hub_core::channel_epoch_key_grant::ChannelEpochKeyGrantUnsigned,
    ) -> Result<hub_core::channel_epoch_key_grant::ChannelEpochKeyGrant, CryptoError> {
        unsigned
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.aad.grantor_device_id != self.device_id()
            || unsigned.aad.grantor_device_generation != self.generation()
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        crate::signing::sign_channel_epoch_key_grant(&self.signing_key.0, unsigned)
    }

    pub(crate) fn sign_media_key_grant(
        &self,
        unsigned: hub_core::audio_media::MediaKeyGrantUnsigned,
    ) -> Result<hub_core::audio_media::SignedMediaKeyGrant, CryptoError> {
        unsigned
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.aad.sender_device_id != self.device_id()
            || unsigned.aad.sender_device_generation != self.generation()
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        crate::signing::sign_media_key_grant(&self.signing_key.0, unsigned)
    }

    pub(crate) fn sign_space_attachment_key_grant(
        &self,
        unsigned: SpaceAttachmentKeyGrantUnsigned,
    ) -> Result<SpaceAttachmentKeyGrant, CryptoError> {
        if unsigned.aad.grantor_device_id != self.device_id
            || unsigned.aad.grantor_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_space_attachment_key_grant(&self.signing_key.0, unsigned)
    }

    pub fn sign_room_durability_claim(
        &self,
        unsigned: RoomDurabilityClaimUnsigned,
    ) -> Result<SignedRoomDurabilityClaim, CryptoError> {
        if unsigned.provider_device_id != self.device_id
            || unsigned.provider_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_room_durability_claim(&self.signing_key.0, unsigned)
    }

    pub fn sign_stream_resume_capability(
        &self,
        unsigned: StreamResumeCapabilityUnsigned,
        issuer_manifest: &hub_core::manifest::DeviceManifest,
    ) -> Result<StreamResumeCapability, CryptoError> {
        unsigned
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        issuer_manifest
            .validate_integrity()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.issuer_account_id != issuer_manifest.id_body.account_id
            || unsigned.issuer_manifest_id != issuer_manifest.manifest_id
            || unsigned.issuer_device_id != self.device_id
            || unsigned.issuer_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        let issuer = issuer_manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| {
                entry.device_id == self.device_id && entry.device_generation == self.generation
            })
            .ok_or(CryptoError::SigningIdentityMismatch)?;
        if issuer.signing_public_key != self.signing_key.public_key() {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_stream_resume_capability(&self.signing_key.0, unsigned)
    }

    pub(crate) fn sign_room_session_proof(
        &self,
        unsigned: RoomSessionProofUnsigned,
    ) -> Result<SignedRoomSessionProof, CryptoError> {
        sign_room_session_proof(&self.signing_key.0, unsigned)
    }

    pub(crate) fn sign_room_scoped_session_proof(
        &self,
        unsigned: RoomScopedProofUnsigned,
    ) -> Result<SignedRoomScopedProof, CryptoError> {
        sign_room_scoped_session_proof(&self.signing_key.0, unsigned)
    }

    pub(crate) fn sign_room_join_session_proof(
        &self,
        unsigned: RoomJoinSessionProofUnsigned,
    ) -> Result<SignedRoomJoinSessionProof, CryptoError> {
        sign_room_join_session_proof(&self.signing_key.0, unsigned)
    }

    pub(crate) fn sign_room_join_session_request_proof(
        &self,
        unsigned: RoomJoinSessionRequestProofUnsigned,
    ) -> Result<SignedRoomJoinSessionRequestProof, CryptoError> {
        sign_room_join_session_request_proof(&self.signing_key.0, unsigned)
    }

    pub(crate) fn sign_room_sibling_proof(
        &self,
        unsigned: RoomSiblingProofUnsigned,
    ) -> Result<SignedRoomSiblingProof, CryptoError> {
        sign_room_sibling_proof(&self.signing_key.0, unsigned)
    }

    pub(crate) fn sign_space_blob_preflight_proof(
        &self,
        unsigned: SpaceBlobPreflightProofUnsigned,
    ) -> Result<SignedSpaceBlobPreflightProof, CryptoError> {
        sign_space_blob_preflight_proof(&self.signing_key.0, unsigned)
    }

    pub(crate) fn sign_stream_session_proof(
        &self,
        unsigned: StreamSessionProofUnsigned,
    ) -> Result<StreamSessionProof, CryptoError> {
        sign_stream_session_proof(&self.signing_key.0, unsigned)
    }

    pub(crate) fn sign_audio_session_proof(
        &self,
        unsigned: AudioSessionProofUnsigned,
    ) -> Result<AudioSessionProof, CryptoError> {
        sign_audio_session_proof(&self.signing_key.0, unsigned)
    }

    pub fn sign_catalog_request(
        &self,
        unsigned: hub_core::device_catalog::CatalogRequestUnsigned,
    ) -> Result<hub_core::device_catalog::CatalogRequest, CryptoError> {
        if unsigned.requester_device_id != self.device_id
            || unsigned.requester_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_catalog_request(&self.signing_key.0, unsigned)
    }

    pub fn sign_catalog_page(
        &self,
        unsigned: hub_core::device_catalog::CatalogPageUnsigned,
    ) -> Result<hub_core::device_catalog::CatalogPage, CryptoError> {
        if unsigned.responder_device_id != self.device_id
            || unsigned.responder_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_catalog_page(&self.signing_key.0, unsigned)
    }

    pub fn sign_peer_governance_request(
        &self,
        unsigned: hub_core::peer_governance_exchange::PeerGovernanceRequestUnsigned,
    ) -> Result<hub_core::peer_governance_exchange::PeerGovernanceRequest, CryptoError> {
        if unsigned.requester_device_id != self.device_id
            || unsigned.requester_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_peer_governance_request(&self.signing_key.0, unsigned)
    }

    pub fn sign_peer_governance_page(
        &self,
        unsigned: hub_core::peer_governance_exchange::PeerGovernancePageUnsigned,
    ) -> Result<hub_core::peer_governance_exchange::PeerGovernancePage, CryptoError> {
        if unsigned.responder_device_id != self.device_id
            || unsigned.responder_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_peer_governance_page(&self.signing_key.0, unsigned)
    }

    pub fn sign_account_governance_request(
        &self,
        unsigned: hub_core::account_governance::AccountGovernanceRequestUnsigned,
    ) -> Result<hub_core::account_governance::AccountGovernanceRequest, CryptoError> {
        if unsigned.requester_device_id != self.device_id
            || unsigned.requester_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_account_governance_request(&self.signing_key.0, unsigned)
    }

    pub fn sign_manifest_refresh_request(
        &self,
        unsigned: hub_core::manifest_refresh::ManifestRefreshRequestUnsigned,
    ) -> Result<hub_core::manifest_refresh::ManifestRefreshRequest, CryptoError> {
        if unsigned.requester_device_id != self.device_id
            || unsigned.requester_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_manifest_refresh_request(&self.signing_key.0, unsigned)
    }

    pub fn sign_manifest_refresh_page(
        &self,
        unsigned: hub_core::manifest_refresh::ManifestRefreshPageUnsigned,
    ) -> Result<hub_core::manifest_refresh::ManifestRefreshPage, CryptoError> {
        if unsigned.responder_device_id != self.device_id
            || unsigned.responder_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_manifest_refresh_page(&self.signing_key.0, unsigned)
    }

    pub fn sign_manifest_authority_binding(
        &self,
        unsigned: ManifestAuthorityBindingUnsigned,
    ) -> Result<ManifestAuthorityBinding, CryptoError> {
        if unsigned.signer_device_id != self.device_id
            || unsigned.signer_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_manifest_authority_binding(&self.signing_key.0, unsigned)
    }

    pub fn sign_account_governance_page(
        &self,
        unsigned: hub_core::account_governance::AccountGovernancePageUnsigned,
    ) -> Result<hub_core::account_governance::AccountGovernancePage, CryptoError> {
        if unsigned.responder_device_id != self.device_id
            || unsigned.responder_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_account_governance_page(&self.signing_key.0, unsigned)
    }

    /// Proves that `operation` was signed by this exact local device key bundle.
    pub fn prove_locally_authored(
        &self,
        operation: &SignedOp,
    ) -> Result<LocallyAuthoredSourceOperation, CryptoError> {
        operation
            .validate_integrity()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if operation.unsigned.id_body.author_device_id != self.device_id
            || operation.unsigned.id_body.author_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        verify_device_operation(self.signing_key.public_key(), operation)?;
        Ok(LocallyAuthoredSourceOperation(operation.clone()))
    }

    pub fn sign_device_route(
        &self,
        unsigned: DeviceRouteUnsigned,
    ) -> Result<DeviceRouteEnvelope, CryptoError> {
        unsigned
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.device_id != self.device_id || unsigned.device_generation != self.generation {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_device_route(&self.signing_key.0, unsigned)
    }

    pub fn sign_pairing_stable_device_proof(
        &self,
        unsigned: PairingStableDeviceProofUnsigned,
    ) -> Result<PairingStableDeviceProof, CryptoError> {
        if unsigned.device_id != self.device_id
            || unsigned.device_generation != self.generation
            || unsigned.signing_public_key != self.signing_key.public_key()
            || unsigned.encryption_public_key != self.encryption_key.public_key()
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_pairing_stable_device_proof(&self.signing_key.0, unsigned)
    }

    pub fn sign_hub_card(&self, unsigned: HubCardUnsigned) -> Result<HubCard, CryptoError> {
        if unsigned.signer_device_id != self.device_id
            || unsigned.signer_device_generation != self.generation
            || unsigned.signer_public_key != self.signing_key.public_key()
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        if let Some(route) = &unsigned.route {
            verify_device_route_signature(self.signing_key.public_key(), route)?;
        }
        let card = sign_hub_card(&self.signing_key.0, unsigned)?;
        if let Some(proof_bytes) = &card.unsigned.inline_manifest_proof {
            let proof = decode_canonical_body::<ManifestGovernanceProof>(proof_bytes.as_slice())
                .map_err(|_| CryptoError::InvalidProtocolBody)?;
            crate::hub_card::verify_hub_card(&card, &proof.manifest)?;
        }
        Ok(card)
    }

    pub fn sign_hub_card_governance_bootstrap_anchor(
        &self,
        unsigned: HubCardGovernanceBootstrapAnchorUnsigned,
    ) -> Result<HubCardGovernanceBootstrapAnchor, CryptoError> {
        if unsigned.responder_device_id != self.device_id
            || unsigned.responder_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_hub_card_governance_bootstrap_anchor(&self.signing_key.0, unsigned)
    }

    pub fn sign_hub_card_governance_bootstrap_page(
        &self,
        unsigned: HubCardGovernanceBootstrapPageUnsigned,
    ) -> Result<HubCardGovernanceBootstrapPage, CryptoError> {
        if unsigned.responder_device_id != self.device_id
            || unsigned.responder_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_hub_card_governance_bootstrap_page(&self.signing_key.0, unsigned)
    }

    pub fn sign_profile_card(
        &self,
        unsigned: ProfileCardUnsigned,
    ) -> Result<ProfileCard, CryptoError> {
        if unsigned.signer_device_id != self.device_id
            || unsigned.signer_device_generation != self.generation
            || unsigned.signer_public_key != self.signing_key.public_key()
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_profile_card(&self.signing_key.0, unsigned)
    }

    pub fn sign_room_member_profile_card(
        &self,
        unsigned: RoomMemberProfileCardUnsigned,
    ) -> Result<RoomMemberProfileCard, CryptoError> {
        if unsigned.signer_device_id != self.device_id
            || unsigned.signer_device_generation != self.generation
            || unsigned.signer_public_key != self.signing_key.public_key()
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_room_member_profile_card(&self.signing_key.0, unsigned)
    }

    pub(crate) fn sign_packet(
        &self,
        signable: &PacketSignable,
    ) -> Result<hub_core::wire::Ed25519Signature, CryptoError> {
        let packet_aad = &signable.packet_id_body.packet_aad;
        if packet_aad.from_device != self.device_id
            || packet_aad.from_device_generation != self.generation
        {
            return Err(CryptoError::SelectorMismatch);
        }
        sign_packet(&self.signing_key.0, signable)
    }

    pub fn sign_current_carriage_proof(
        &self,
        unsigned: CurrentCarriageProofUnsigned,
    ) -> Result<CurrentCarriageProof, CryptoError> {
        unsigned
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.signer_device_id != self.device_id
            || unsigned.signer_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_current_carriage_proof(&self.signing_key.0, unsigned)
    }

    pub fn sign_receipt(
        &self,
        unsigned: hub_core::receipt::ReceiptUnsigned,
    ) -> Result<hub_core::receipt::Receipt, CryptoError> {
        if unsigned.receiving_device != self.device_id
            || unsigned.receiving_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_receipt(&self.signing_key.0, unsigned)
    }

    pub fn sign_room_metadata_acceptance_receipt(
        &self,
        unsigned: RoomMetadataAcceptanceReceiptUnsigned,
    ) -> Result<RoomMetadataAcceptanceReceipt, CryptoError> {
        if unsigned.accepter_device_id != self.device_id
            || unsigned.accepter_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_room_metadata_acceptance_receipt(&self.signing_key.0, unsigned)
    }

    pub fn sign_room_terminal_governance_acceptance_receipt(
        &self,
        unsigned: RoomTerminalGovernanceAcceptanceReceiptUnsigned,
    ) -> Result<RoomTerminalGovernanceAcceptanceReceipt, CryptoError> {
        if unsigned.accepter_device_id != self.device_id
            || unsigned.accepter_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_room_terminal_governance_acceptance_receipt(&self.signing_key.0, unsigned)
    }

    pub fn sign_mailbox_device_command(
        &self,
        unsigned: hub_core::mailbox::MailboxDeviceCommandUnsigned,
    ) -> Result<hub_core::mailbox::MailboxDeviceCommand, CryptoError> {
        if unsigned.device_id != self.device_id || unsigned.device_generation != self.generation {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign_mailbox_device_command(&self.signing_key.0, unsigned)
    }
}

impl fmt::Debug for DeviceKeyBundle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DeviceKeyBundle")
            .field("device_id", &self.device_id)
            .field("generation", &self.generation)
            .field("signing_public_key", &self.signing_key.public_key())
            .field("encryption_public_key", &self.encryption_key.public_key())
            .field("secrets", &"[REDACTED]")
            .finish()
    }
}
