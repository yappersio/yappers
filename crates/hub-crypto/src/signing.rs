//! Typed canonical signing and strict verification.

// This macro implements Signed and preserves the existing typed entry points; it adds no protocol layer.
macro_rules! signed_body {
    ($signed:ty, $unsigned:ty, $domain:ident, $signature:ident;
     $validate:ident, $error:ident; $($vis:vis $verify:ident)?;
     [$($derived:ident => $derive:path),*] [$($key:ident)?]) => {
        impl $crate::signing::Signed for $signed {
            type Unsigned = $unsigned;
            const DOMAIN: hub_core::domains::SignatureDomain = hub_core::domains::SignatureDomain::$domain;
            const SHAPE_ERROR: $crate::CryptoError = $crate::CryptoError::$error;
            fn unsigned(&self) -> &Self::Unsigned { &self.unsigned }
            fn signature(&self) -> hub_core::wire::Ed25519Signature { self.$signature }
            fn set_signature(&mut self, signature: hub_core::wire::Ed25519Signature) { self.$signature = signature; }
            fn validate(&self) -> Result<(), $crate::CryptoError> {
                self.$validate().map_err(|_| Self::SHAPE_ERROR)
            }
            fn new(unsigned: Self::Unsigned, _public_key: hub_core::wire::Ed25519PublicKey) -> Result<Self, $crate::CryptoError> {
                $(let $derived = $derive(&unsigned).map_err(|_| Self::SHAPE_ERROR)?;)*
                Ok(Self {
                    version: hub_core::wire::WireVersion::new(), unsigned,
                    $signature: hub_core::wire::Ed25519Signature::from_bytes([0; 64]),
                    $($derived,)* $($key: _public_key,)?
                })
            }
        }
        $($vis fn $verify(key: hub_core::wire::Ed25519PublicKey, value: &$signed) -> Result<(), $crate::CryptoError> {
            $crate::signing::verify(key, value)
        })?
    };
}

mod channel_object_grant;
mod checkpoint_attestation;
pub use checkpoint_attestation::verify_checkpoint_attestation_signature;
mod media_admission;
mod media_key_grant;
pub use channel_object_grant::verify_channel_object_key_grant_signature;
mod room_scoped_reaction;
pub use room_scoped_reaction::verify_room_scoped_reaction_state;
mod room_scoped_poll;
pub use room_scoped_poll::{
    verify_room_scoped_poll_definition_state, verify_room_scoped_poll_end_state,
    verify_room_scoped_poll_vote_state,
};
mod room_target_join;
pub use media_admission::{MediaAdmissionSigningKey, verify_media_admission_lease_signature};
pub use media_key_grant::verify_media_key_grant_signature;
mod presence_state;
pub use presence_state::verify_presence_state_signature;
mod room_member_profile_card;
pub use room_member_profile_card::verify_room_member_profile_card;
pub use room_target_join::verify_room_target_join_request_signature;
mod typing_signal;
pub use typing_signal::verify_typing_signal_signature;
mod draw_relay;
pub(crate) use draw_relay::sign_draw_relay;
pub use draw_relay::verify_draw_relay_signature;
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
pub use voice_state::verify_voice_state_signature;

use hub_core::{
    account_governance::{
        AccountGovernancePage, AccountGovernancePageUnsigned, AccountGovernanceRequest,
        AccountGovernanceRequestUnsigned, derive_account_governance_page_id,
        derive_account_governance_request_id,
    },
    audio_session::{AudioSessionProof, AudioSessionProofUnsigned},
    bot_add::{BotAddRequest, BotAddRequestUnsigned},
    codec::{CanonicalBody, encode_canonical_body},
    device_catalog::{
        CatalogPage, CatalogPageUnsigned, CatalogRequest, CatalogRequestUnsigned,
        derive_catalog_page_id, derive_catalog_request_id,
    },
    dm_history_share::{DmHistoryShareGrantUnsigned, SignedDmHistoryShareGrant},
    domains::{SignatureDomain, signature_preimage},
    friend_request_control::{
        FriendCancellationUnsigned, FriendRejectionUnsigned, FriendRequestUnsigned,
        SignedFriendCancellation, SignedFriendRejection, SignedFriendRequest,
    },
    governance::{GovernanceEnvelope, GovernanceUnsigned, SignedOp, SignedOpUnsigned},
    hub_card::HubCard,
    hub_card_governance_bootstrap::{
        HubCardGovernanceBootstrapAnchor, HubCardGovernanceBootstrapAnchorUnsigned,
        HubCardGovernanceBootstrapPage, HubCardGovernanceBootstrapPageUnsigned,
        derive_hub_card_governance_bootstrap_anchor_id,
        derive_hub_card_governance_bootstrap_page_id,
    },
    ids::AccountId,
    manifest::{
        ActiveDeviceEntry, DeviceManifest, DeviceManifestCheckpoint,
        DeviceManifestCheckpointUnsigned, DeviceRouteEnvelope, DeviceRouteUnsigned,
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
    wire::{Ed25519PublicKey, Ed25519Signature, WireVersion},
};
use zeroize::Zeroizing;

use crate::{
    CryptoError,
    provider::{SigningSecret, verify_strict},
};

signed_body! {
    PairingRecoveryRequest, PairingRecoveryRequestUnsigned, PairingRecoveryRequest, requester_signature;
    validate_shape, PairingRecoveryFailed; pub(crate) verify_pairing_recovery_request_signature;
    [] []
}

signed_body! {
    hub_core::app_realtime::AppRealtimeFrame,
    hub_core::app_realtime::AppRealtimeFrameUnsigned,
    AppRealtimeFrame,
    device_signature;
    validate_shape, InvalidProtocolBody; pub verify_app_realtime_frame_signature;
    [] []
}

signed_body! {
    hub_core::bot_interaction::BotInteraction,
    hub_core::bot_interaction::BotInteractionUnsigned,
    BotInteraction,
    device_signature;
    validate_shape, InvalidProtocolBody; pub verify_bot_interaction_signature;
    [] []
}

signed_body! {
    BotAddRequest,
    BotAddRequestUnsigned,
    BotAddRequest,
    device_signature;
    validate_shape, InvalidProtocolBody; pub verify_bot_add_request_signature;
    [] []
}

signed_body! {
    hub_core::soundboard::SoundboardPlay,
    hub_core::soundboard::SoundboardPlayUnsigned,
    SoundboardPlay,
    device_signature;
    validate_shape, InvalidProtocolBody; pub verify_soundboard_play_signature;
    [] []
}

signed_body! {
    hub_core::sticker_pack::StickerPackManifest,
    hub_core::sticker_pack::StickerPackManifestUnsigned,
    StickerPackManifest,
    device_signature;
    validate_shape, InvalidProtocolBody; pub verify_sticker_pack_manifest_signature;
    [] []
}

signed_body! {
    PairingRecoveryBootstrap, PairingRecoveryBootstrapUnsigned, PairingRecoveryBootstrap, source_signature;
    validate_shape, PairingRecoveryFailed; pub verify_pairing_recovery_bootstrap_signature;
    [] []
}

signed_body! {
    PairingRecoveryInstalled, PairingRecoveryInstalledUnsigned, PairingRecoveryInstalled, requester_signature;
    validate_shape, PairingRecoveryFailed; pub(crate) verify_pairing_recovery_installed_signature;
    [] []
}

pub(crate) fn sign_root_governance(
    signing_key: &SigningSecret,
    unsigned: GovernanceUnsigned,
) -> Result<GovernanceEnvelope, CryptoError> {
    if unsigned
        .id_body
        .is_known_action(hub_core::wire::GovernanceActionKind::DEVICE_ACTIVATED)
        || unsigned
            .id_body
            .is_known_action(hub_core::wire::GovernanceActionKind::CHECKPOINT_SEEN)
    {
        return Err(CryptoError::InvalidProtocolBody);
    }
    unsigned
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let root_signature = sign_canonical(signing_key, SignatureDomain::RootGovernance, &unsigned)?;
    Ok(GovernanceEnvelope {
        signer: hub_core::governance::GovernanceSigner::Root,
        unsigned,
        signature: root_signature,
    })
}

pub fn verify_root_governance(
    account_id: AccountId,
    envelope: &GovernanceEnvelope,
) -> Result<(), CryptoError> {
    if !matches!(
        envelope.signer,
        hub_core::governance::GovernanceSigner::Root
    ) {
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
        envelope.signature,
    )
}

/// Signs a device governance operation: an activation or a checkpoint seen.
pub(crate) fn sign_device_governance(
    signing_key: &SigningSecret,
    unsigned: GovernanceUnsigned,
) -> Result<GovernanceEnvelope, CryptoError> {
    if !matches!(
        unsigned.id_body.action_kind,
        hub_core::wire::GovernanceActionKind::DEVICE_ACTIVATED
            | hub_core::wire::GovernanceActionKind::CHECKPOINT_SEEN
    ) {
        return Err(CryptoError::InvalidProtocolBody);
    }
    unsigned
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let signature = sign_canonical(signing_key, SignatureDomain::DeviceActivation, &unsigned)?;
    Ok(GovernanceEnvelope {
        signer: hub_core::governance::GovernanceSigner::Device {
            signing_public_key: signing_key.public_key(),
        },
        unsigned,
        signature,
    })
}

pub(crate) fn verify_device_activation_signature(
    account_id: AccountId,
    envelope: &GovernanceEnvelope,
) -> Result<(), CryptoError> {
    let hub_core::governance::GovernanceSigner::Device { signing_public_key } = envelope.signer
    else {
        return Err(CryptoError::InvalidProtocolBody);
    };
    envelope
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    if envelope.unsigned.id_body.account_id != account_id {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    verify_canonical(
        signing_public_key,
        SignatureDomain::DeviceActivation,
        &envelope.unsigned,
        envelope.signature,
    )
}

signed_body! {
    DeviceManifestCheckpoint, DeviceManifestCheckpointUnsigned, DeviceManifest, root_signature;
    validate_shape, InvalidProtocolBody; ;
    [] []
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

signed_body! {
    SignedOp, SignedOpUnsigned, DeviceOperation, device_signature;
    validate_integrity, InvalidProtocolBody; pub verify_device_operation;
    [] []
}

signed_body! {
    SignedFriendRequest, FriendRequestUnsigned, FriendRequest, device_signature;
    validate_shape, InvalidProtocolBody; pub verify_friend_request_signature;
    [] []
}

// Verifies canonical shape and signature against the supplied public key only.
// Manifest, device and relationship epoch authority require separate admission.

signed_body! {
    SignedFriendRejection, FriendRejectionUnsigned, FriendRejection, device_signature;
    validate_shape, InvalidProtocolBody; pub verify_friend_rejection_signature;
    [] []
}

// Verifies canonical shape and signature against the supplied public key only.
// Manifest, device and relationship epoch authority require separate admission.

signed_body! {
    SignedFriendCancellation, FriendCancellationUnsigned, FriendCancellation, device_signature;
    validate_shape, InvalidProtocolBody; pub verify_friend_cancellation_signature;
    [] []
}

// Verifies canonical shape and signature against the supplied public key only.
// Manifest, device and relationship epoch authority require separate admission.

signed_body! {
    SignedRelationshipEvent, RelationshipEventUnsigned, RelationshipEvent, device_signature;
    validate_integrity, InvalidProtocolBody; pub verify_relationship_event_signature;
    [] []
}

// Verifies event integrity and signature against the supplied key only.
//
// Account, manifest, generation, governance, and lane authority must be
// checked by the relationship reducer before this result grants authority.

signed_body! {
    SignedRoomScopedOperation, RoomScopedOperationUnsigned, RoomScopedOperation, device_signature;
    validate_integrity, InvalidProtocolBody; pub verify_room_scoped_operation_signature;
    [] []
}

// Verifies the supplied device key and scoped transcript, not account, grant,
// partition membership, generation proof or predecessor closure authority.

signed_body! {
    AudioSessionProof, AudioSessionProofUnsigned, AudioSessionProof, device_signature;
    validate_shape, InvalidProtocolBody; ;
    [] [signing_public_key]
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

signed_body! {
    CatalogRequest, CatalogRequestUnsigned, DeviceCatalogRequest, device_signature;
    validate_shape, InvalidProtocolBody; pub verify_catalog_request_signature;
    [request_id => derive_catalog_request_id] []
}

signed_body! {
    CatalogPage, CatalogPageUnsigned, DeviceCatalogPage, responder_signature;
    validate_shape, InvalidProtocolBody; pub verify_catalog_page_signature;
    [page_id => derive_catalog_page_id] []
}

signed_body! {
    PeerGovernanceRequest, PeerGovernanceRequestUnsigned, PeerGovernanceRequest, requester_signature;
    validate_shape, InvalidProtocolBody; pub verify_peer_governance_request_signature;
    [request_id => derive_peer_governance_request_id] []
}

signed_body! {
    PeerGovernancePage, PeerGovernancePageUnsigned, PeerGovernancePage, responder_signature;
    validate_shape, InvalidProtocolBody; pub verify_peer_governance_page_signature;
    [page_id => derive_peer_governance_page_id] []
}

signed_body! {
    ManifestRefreshRequest, ManifestRefreshRequestUnsigned, ManifestRefreshRequest, requester_signature;
    validate_shape, InvalidProtocolBody; pub verify_manifest_refresh_request_signature;
    [request_id => derive_manifest_refresh_request_id] []
}

signed_body! {
    ManifestRefreshPage, ManifestRefreshPageUnsigned, ManifestRefreshPage, responder_signature;
    validate_shape, InvalidProtocolBody; pub verify_manifest_refresh_page_signature;
    [page_id => derive_manifest_refresh_page_id] []
}

signed_body! {
    ManifestAuthorityBinding, ManifestAuthorityBindingUnsigned, ManifestAuthorityBinding, device_signature;
    validate_shape, InvalidProtocolBody; pub verify_manifest_authority_binding_signature;
    [binding_id => derive_manifest_authority_binding_id] []
}

signed_body! {
    AccountGovernanceRequest, AccountGovernanceRequestUnsigned, AccountGovernanceRequest, requester_signature;
    validate_shape, InvalidProtocolBody; pub verify_account_governance_request_signature;
    [request_id => derive_account_governance_request_id] []
}

signed_body! {
    AccountGovernancePage, AccountGovernancePageUnsigned, AccountGovernancePage, responder_signature;
    validate_shape, InvalidProtocolBody; pub verify_account_governance_page_signature;
    [page_id => derive_account_governance_page_id] []
}

signed_body! {
    HubCardGovernanceBootstrapAnchor, HubCardGovernanceBootstrapAnchorUnsigned, HubCardGovernanceBootstrapAnchor, responder_signature;
    validate_shape, InvalidProtocolBody; pub verify_hub_card_governance_bootstrap_anchor_signature;
    [anchor_id => derive_hub_card_governance_bootstrap_anchor_id] []
}

signed_body! {
    HubCardGovernanceBootstrapPage, HubCardGovernanceBootstrapPageUnsigned, HubCardGovernanceBootstrapPage, responder_signature;
    validate_shape, InvalidProtocolBody; pub verify_hub_card_governance_bootstrap_page_signature;
    [page_id => derive_hub_card_governance_bootstrap_page_id] []
}

signed_body! {
    DeviceRouteEnvelope, DeviceRouteUnsigned, DeviceRoute, device_signature;
    validate_shape, InvalidProtocolBody; pub verify_device_route_signature;
    [] []
}

signed_body! {
    PairingStableDeviceProof, PairingStableDeviceProofUnsigned, PairingControl, device_signature;
    validate_shape, InvalidProtocolBody; pub verify_pairing_stable_device_proof;
    [] []
}

pub fn verify_hub_card_signature(card: &HubCard) -> Result<(), CryptoError> {
    card.validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        card.unsigned.signer_public_key,
        SignatureDomain::HubCard,
        &card.unsigned,
        card.device_signature,
    )
}

signed_body! {
    ProfileCard, ProfileCardUnsigned, ProfileCard, device_signature;
    validate_shape, InvalidProtocolBody; ;
    [] []
}

signed_body! {
    SignedDmHistoryShareGrant, DmHistoryShareGrantUnsigned, DmHistoryShareGrant, device_signature;
    validate_shape, InvalidProtocolBody; pub verify_dm_history_share_grant_signature;
    [] []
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

signed_body! {
    CurrentCarriageProof, CurrentCarriageProofUnsigned, CurrentCarriageProof, device_signature;
    validate_shape, InvalidProtocolBody; pub verify_current_carriage_proof_signature;
    [] []
}

signed_body! {
    Receipt, ReceiptUnsigned, Receipt, device_signature;
    validate_shape, InvalidProtocolBody; ;
    [] []
}

#[derive(Clone)]
pub struct VerifiedReceipt(Receipt);

impl VerifiedReceipt {
    pub(crate) fn from_local_device(
        device: &crate::DeviceKeyBundle,
        unsigned: hub_core::receipt::ReceiptUnsigned,
    ) -> Result<Self, CryptoError> {
        let receipt = device.sign_receipt(unsigned)?;
        verify_canonical(
            device.signing_key().public_key(),
            SignatureDomain::Receipt,
            &receipt.unsigned,
            receipt.device_signature,
        )?;
        Ok(Self(receipt))
    }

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
    verify_receipt_signature(device, receipt)
}

/// Verifies a receipt signed by `author`, the receiving device's entry an artifact authority
/// evaluation resolved: from the named recipient manifest, or from the receiver's base governance
/// checkpoint when that manifest is below it (Blocker 2, option C).
pub fn verify_receipt_signature(
    author: &ActiveDeviceEntry,
    receipt: &Receipt,
) -> Result<VerifiedReceipt, CryptoError> {
    receipt
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    if author.device_id != receipt.unsigned.receiving_device
        || author.device_generation != receipt.unsigned.receiving_device_generation
    {
        return Err(CryptoError::SelectorMismatch);
    }
    verify_canonical(
        author.signing_public_key,
        SignatureDomain::Receipt,
        &receipt.unsigned,
        receipt.device_signature,
    )?;
    Ok(VerifiedReceipt(receipt.clone()))
}

/// A fixed-domain signed body. Role-dependent domains retain their explicit dispatch.
pub(crate) trait Signed: Sized {
    type Unsigned: CanonicalBody;
    const DOMAIN: SignatureDomain;
    const SHAPE_ERROR: CryptoError;
    fn unsigned(&self) -> &Self::Unsigned;
    fn signature(&self) -> Ed25519Signature;
    fn set_signature(&mut self, signature: Ed25519Signature);
    fn validate(&self) -> Result<(), CryptoError>;
    fn new(unsigned: Self::Unsigned, public_key: Ed25519PublicKey) -> Result<Self, CryptoError>;
}

pub(crate) fn sign<T: Signed>(
    key: &SigningSecret,
    unsigned: T::Unsigned,
) -> Result<T, CryptoError> {
    // Fill derived identifiers before signing, retaining their original validation/error mapping.
    let mut value = T::new(unsigned, key.public_key())?;
    let canonical = Zeroizing::new(encode_canonical_body(value.unsigned()).map_err(|error| {
        if matches!(
            error,
            hub_core::codec::CanonicalWireError::InvalidShape { .. }
        ) {
            T::SHAPE_ERROR
        } else {
            CryptoError::CanonicalTranscriptFailed
        }
    })?);
    let preimage = Zeroizing::new(
        signature_preimage(T::DOMAIN, &canonical)
            .map_err(|_| CryptoError::CanonicalTranscriptFailed)?,
    );
    value.set_signature(key.sign(&preimage));
    Ok(value)
}

pub(crate) fn verify<T: Signed>(key: Ed25519PublicKey, value: &T) -> Result<(), CryptoError> {
    // Signed envelopes can carry additional IDs or key bindings beyond their unsigned body.
    value.validate()?;
    verify_canonical(key, T::DOMAIN, value.unsigned(), value.signature())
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

#[cfg(test)]
mod signed_domain_tests {
    use super::Signed;
    #[test]
    fn every_signed_implementation_has_a_unique_domain() {
        let domains = [
            <hub_core::dm_history_share::SignedDmHistoryShareGrant as Signed>::DOMAIN,
            <hub_core::pairing_recovery::PairingRecoveryRequest as Signed>::DOMAIN,
            <hub_core::pairing_recovery::PairingRecoveryBootstrap as Signed>::DOMAIN,
            <hub_core::pairing_recovery::PairingRecoveryInstalled as Signed>::DOMAIN,
            <hub_core::manifest::DeviceManifestCheckpoint as Signed>::DOMAIN,
            <hub_core::governance::SignedOp as Signed>::DOMAIN,
            <hub_core::friend_request_control::SignedFriendRequest as Signed>::DOMAIN,
            <hub_core::friend_request_control::SignedFriendRejection as Signed>::DOMAIN,
            <hub_core::friend_request_control::SignedFriendCancellation as Signed>::DOMAIN,
            <hub_core::relationship::SignedRelationshipEvent as Signed>::DOMAIN,
            <hub_core::room_scoped_operation::SignedRoomScopedOperation as Signed>::DOMAIN,
            <hub_core::audio_session::AudioSessionProof as Signed>::DOMAIN,
            <hub_core::device_catalog::CatalogRequest as Signed>::DOMAIN,
            <hub_core::device_catalog::CatalogPage as Signed>::DOMAIN,
            <hub_core::peer_governance_exchange::PeerGovernanceRequest as Signed>::DOMAIN,
            <hub_core::peer_governance_exchange::PeerGovernancePage as Signed>::DOMAIN,
            <hub_core::manifest_refresh::ManifestRefreshRequest as Signed>::DOMAIN,
            <hub_core::manifest_refresh::ManifestRefreshPage as Signed>::DOMAIN,
            <hub_core::manifest_authority::ManifestAuthorityBinding as Signed>::DOMAIN,
            <hub_core::account_governance::AccountGovernanceRequest as Signed>::DOMAIN,
            <hub_core::account_governance::AccountGovernancePage as Signed>::DOMAIN,
            <hub_core::hub_card_governance_bootstrap::HubCardGovernanceBootstrapAnchor as Signed>::DOMAIN,
            <hub_core::hub_card_governance_bootstrap::HubCardGovernanceBootstrapPage as Signed>::DOMAIN,
            <hub_core::manifest::DeviceRouteEnvelope as Signed>::DOMAIN,
            <hub_core::pairing::PairingStableDeviceProof as Signed>::DOMAIN,
            <hub_core::hub_card::HubCard as Signed>::DOMAIN,
            <hub_core::profile_card::ProfileCard as Signed>::DOMAIN,
            <hub_core::sender_authority::CurrentCarriageProof as Signed>::DOMAIN,
            <hub_core::receipt::Receipt as Signed>::DOMAIN,
            <hub_core::channel_object_grant::ChannelObjectKeyGrant as Signed>::DOMAIN,
            <hub_core::governance_checkpoint::SignedCheckpointAttestation as Signed>::DOMAIN,
            <hub_core::audio_media::SignedMediaKeyGrant as Signed>::DOMAIN,
            <hub_core::presence_state::SignedPresenceState as Signed>::DOMAIN,
            <hub_core::room_member_profile_card::RoomMemberProfileCard as Signed>::DOMAIN,
            <hub_core::room_scoped_reaction::RoomScopedReactionState as Signed>::DOMAIN,
            <hub_core::room_target_join::SignedRoomTargetJoinRequest as Signed>::DOMAIN,
            <hub_core::typing_signal::SignedTypingSignal as Signed>::DOMAIN,
            <hub_core::voice_state::SignedVoiceState as Signed>::DOMAIN,
            <hub_core::media_admission::SignedMediaAdmissionLease as Signed>::DOMAIN,
            <hub_core::soundboard::SoundboardPlay as Signed>::DOMAIN,
            <hub_core::app_realtime::AppRealtimeFrame as Signed>::DOMAIN,
            <hub_core::sticker_pack::StickerPackManifest as Signed>::DOMAIN,
        ];
        let mut seen = std::collections::HashSet::new();
        for domain in domains {
            assert!(
                seen.insert(domain.as_bytes()),
                "duplicate domain: {:?}",
                domain.as_bytes()
            );
        }
    }
}
