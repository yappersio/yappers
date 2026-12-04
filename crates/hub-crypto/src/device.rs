//! Independent device identity, signing key, and HPKE recipient key.

use std::fmt;

use hub_core::{
    audio_session::{AudioSessionProof, AudioSessionProofUnsigned},
    bot_add::{BotAddRequest, BotAddRequestUnsigned},
    codec::{CanonicalBody, CanonicalBytes, decode_canonical_body},
    dm_history_share::{DmHistoryShareGrantUnsigned, SignedDmHistoryShareGrant},
    domains::{SignatureDomain, signature_preimage},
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
    reporting::{
        ReportStatement, ReportStatusStatement, SignedReport, SignedReportStatus, report_id,
    },
    room_scoped_operation::{RoomScopedOperationUnsigned, SignedRoomScopedOperation},
    room_scoped_session::{RoomScopedProofUnsigned, SignedRoomScopedProof},
    sender_authority::{CurrentCarriageProof, CurrentCarriageProofUnsigned},
    wire::{Ed25519PublicKey, Ed25519Signature, X25519PublicKey, derive_encryption_key_id},
};
use zeroize::{ZeroizeOnDrop, Zeroizing};

use crate::{
    CryptoError, EntropySource,
    provider::{HpkeRecipientSecret, SigningSecret},
    signing::{sign, sign_packet, sign_room_scoped_session_proof, verify_device_route_signature},
};

pub struct DeviceSigningKey(SigningSecret);

// The only field is a signing secret that zeroizes on drop (see provider.rs).
impl ZeroizeOnDrop for DeviceSigningKey {}

// The real field type; provider.rs proves its own ed25519 key leaf.
const _: fn() = || {
    fn zeroizes_on_drop<T: ZeroizeOnDrop>() {}
    zeroizes_on_drop::<SigningSecret>();
};

impl DeviceSigningKey {
    #[must_use]
    pub fn public_key(&self) -> Ed25519PublicKey {
        self.0.public_key()
    }

    /// Signs exact bytes under a caller-selected purpose-bound domain.
    pub(crate) fn sign_bytes(&self, message: &[u8]) -> Ed25519Signature {
        self.0.sign(message)
    }

    /// This device's activation; with [`Self::sign_checkpoint_seen`] the only governance
    /// operations a device signs.
    pub fn activate_device(
        &self,
        payload: hub_core::governance::DeviceActivatedPayload,
        parents: hub_core::governance::GovernanceRefs,
        logical_height: u64,
    ) -> Result<hub_core::governance::GovernanceEnvelope, CryptoError> {
        use hub_core::governance::{
            GovernanceActionPayload, GovernanceOpIdBody, GovernanceUnsigned,
            derive_governance_op_id,
        };
        let action_payload = GovernanceActionPayload::new(
            hub_core::codec::encode_canonical_body(&payload)
                .map_err(|_| CryptoError::CanonicalTranscriptFailed)?,
        )
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
        let id_body = GovernanceOpIdBody {
            ext: Default::default(),
            version: hub_core::wire::WireVersion::new(),
            account_id: payload.account_id,
            parents,
            logical_height,
            action_kind: hub_core::wire::GovernanceActionKind::DEVICE_ACTIVATED,
            action_schema_version: 1,
            action_payload,
        };
        let governance_op_id = derive_governance_op_id(&id_body)
            .map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
        crate::signing::sign_device_governance(
            &self.0,
            GovernanceUnsigned {
                version: hub_core::wire::WireVersion::new(),
                governance_op_id,
                id_body,
            },
        )
    }

    /// Signs this device generation's `CHECKPOINT_SEEN` over `parents`, its current governance
    /// heads (which descend from the checkpoint the payload names).
    pub fn sign_checkpoint_seen(
        &self,
        payload: &hub_core::governance::GovernanceCheckpointSeenPayload,
        parents: hub_core::governance::GovernanceRefs,
        logical_height: u64,
    ) -> Result<hub_core::governance::GovernanceEnvelope, CryptoError> {
        use hub_core::governance::{
            GovernanceActionPayload, GovernanceOpIdBody, GovernanceUnsigned,
            derive_governance_op_id,
        };
        let action_payload = GovernanceActionPayload::new(
            hub_core::codec::encode_canonical_body(payload)
                .map_err(|_| CryptoError::CanonicalTranscriptFailed)?,
        )
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
        let id_body = GovernanceOpIdBody {
            ext: Default::default(),
            version: hub_core::wire::WireVersion::new(),
            account_id: payload.account_id,
            parents,
            logical_height,
            action_kind: hub_core::wire::GovernanceActionKind::CHECKPOINT_SEEN,
            action_schema_version: 1,
            action_payload,
        };
        let governance_op_id = derive_governance_op_id(&id_body)
            .map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
        crate::signing::sign_device_governance(
            &self.0,
            GovernanceUnsigned {
                version: hub_core::wire::WireVersion::new(),
                governance_op_id,
                id_body,
            },
        )
    }

    /// Test fixtures only: signs any governance operation as this device, under the device
    /// governance domain, so tests can build device-signed actions this build does not read.
    #[cfg(any(test, feature = "internal-test-hooks"))]
    pub fn sign_governance_for_test(
        &self,
        unsigned: hub_core::governance::GovernanceUnsigned,
    ) -> Result<hub_core::governance::GovernanceEnvelope, CryptoError> {
        let signature = crate::signing::sign_canonical(
            &self.0,
            hub_core::domains::SignatureDomain::DeviceActivation,
            &unsigned,
        )?;
        Ok(hub_core::governance::GovernanceEnvelope {
            signer: hub_core::governance::GovernanceSigner::Device {
                signing_public_key: self.0.public_key(),
            },
            unsigned,
            signature,
        })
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

// The only field is an HPKE recipient secret that zeroizes on drop (see provider.rs).
impl ZeroizeOnDrop for DeviceEncryptionKey {}

// The real field type; provider.rs proves its own Zeroizing buffer leaf.
const _: fn() = || {
    fn zeroizes_on_drop<T: ZeroizeOnDrop>() {}
    zeroizes_on_drop::<HpkeRecipientSecret>();
};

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

// Both key fields zeroize on drop; the id and generation are public.
impl ZeroizeOnDrop for DeviceKeyBundle {}

// The real secret field types; the id and generation are not claimed.
const _: fn() = || {
    fn zeroizes_on_drop<T: ZeroizeOnDrop>() {}
    zeroizes_on_drop::<DeviceSigningKey>();
    zeroizes_on_drop::<DeviceEncryptionKey>();
};

impl DeviceKeyBundle {
    /// Signs a private report as this Space member device, with a separate domain.
    pub fn sign_space_report(
        &self,
        statement: ReportStatement,
    ) -> Result<SignedReport, CryptoError> {
        let signer = (statement.device_id, statement.device_generation);
        let (statement, signature) =
            self.sign_report_statement(SignatureDomain::SpaceReport, signer, &statement)?;
        Ok(SignedReport {
            report_id: report_id(statement.as_bytes()),
            statement,
            signature,
        })
    }
    /// Signs a terminal private moderator decision.
    pub fn sign_space_report_status(
        &self,
        statement: ReportStatusStatement,
    ) -> Result<SignedReportStatus, CryptoError> {
        let signer = (statement.device_id, statement.device_generation);
        let (statement, signature) =
            self.sign_report_statement(SignatureDomain::SpaceReportStatus, signer, &statement)?;
        Ok(SignedReportStatus {
            statement,
            signature,
        })
    }
    /// Signs the exact canonical bytes the envelope carries.
    fn sign_report_statement<T: CanonicalBody, const N: usize>(
        &self,
        domain: SignatureDomain,
        signer: (DeviceId, u32),
        statement: &T,
    ) -> Result<(CanonicalBytes<T, N>, Ed25519Signature), CryptoError> {
        if signer != (self.device_id(), self.generation()) {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        let bytes =
            CanonicalBytes::from_value(statement).map_err(|_| CryptoError::InvalidProtocolBody)?;
        let preimage = signature_preimage(domain, bytes.as_bytes())
            .map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
        Ok((bytes, self.signing_key.0.sign(&preimage)))
    }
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
        sign(&self.signing_key.0, unsigned)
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
        sign(&self.signing_key.0, unsigned)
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
        sign(&self.signing_key.0, unsigned)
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
        sign(&self.signing_key.0, unsigned)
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
        sign(&self.signing_key.0, unsigned)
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
        sign(&self.signing_key.0, unsigned)
    }

    /// Note 33, S7r2: signs one app realtime frame as the device that sends
    /// it; the frame must be well formed and name this device and generation.
    pub fn sign_app_realtime_frame(
        &self,
        unsigned: hub_core::app_realtime::AppRealtimeFrameUnsigned,
    ) -> Result<hub_core::app_realtime::AppRealtimeFrame, CryptoError> {
        unsigned
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.sender_device_id != self.device_id
            || unsigned.sender_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign(&self.signing_key.0, unsigned)
    }

    /// Signs one bot add request as the device its requester sent it from; the request must be
    /// well formed and name this device and generation.
    pub fn sign_bot_add_request(
        &self,
        unsigned: BotAddRequestUnsigned,
    ) -> Result<BotAddRequest, CryptoError> {
        unsigned
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.requester_device_id != self.device_id
            || unsigned.requester_device_generation != self.generation
            || unsigned.requester_public_key != self.signing_key.public_key()
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign(&self.signing_key.0, unsigned)
    }

    /// Signs one bot interaction as the device its member pressed, chose or called from; the
    /// interaction must be well formed and name this device and generation.
    pub fn sign_bot_interaction(
        &self,
        unsigned: hub_core::bot_interaction::BotInteractionUnsigned,
    ) -> Result<hub_core::bot_interaction::BotInteraction, CryptoError> {
        unsigned
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.sender_device_id != self.device_id
            || unsigned.sender_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign(&self.signing_key.0, unsigned)
    }

    /// Signs one soundboard play as the device its person pressed from; the
    /// play must be well formed and name this device and generation.
    pub fn sign_soundboard_play(
        &self,
        unsigned: hub_core::soundboard::SoundboardPlayUnsigned,
    ) -> Result<hub_core::soundboard::SoundboardPlay, CryptoError> {
        unsigned
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.sender_device_id != self.device_id
            || unsigned.sender_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign(&self.signing_key.0, unsigned)
    }

    /// Signs its account's public sticker pack manifest as this device; the
    /// manifest must be well formed and name this device and generation.
    pub fn sign_sticker_pack_manifest(
        &self,
        unsigned: hub_core::sticker_pack::StickerPackManifestUnsigned,
    ) -> Result<hub_core::sticker_pack::StickerPackManifest, CryptoError> {
        unsigned
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.author_device_id != self.device_id
            || unsigned.author_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign(&self.signing_key.0, unsigned)
    }

    /// Signs a voice state as its participant device (plan milestone M12);
    /// the state must be well formed and name this device and generation.
    pub fn sign_voice_state(
        &self,
        unsigned: hub_core::voice_state::VoiceStateUnsigned,
    ) -> Result<hub_core::voice_state::SignedVoiceState, CryptoError> {
        unsigned
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.device_id != self.device_id || unsigned.device_generation != self.generation {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign(&self.signing_key.0, unsigned)
    }

    /// Signs one frame of this device's screen share (T13); the origin must
    /// be well formed and name this device as its sharer.
    pub fn sign_video_frame(
        &self,
        origin: &hub_core::video_media::VideoFrameOrigin,
    ) -> Result<hub_core::wire::Ed25519Signature, CryptoError> {
        origin
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if origin.sharer_device_id != self.device_id {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        crate::signing::sign_video_frame(&self.signing_key.0, origin)
    }

    /// Signs one stroke batch drawn on this device's shared screen, for its
    /// relay down the share's tree; the origin must be well formed and name
    /// this device as its sharer.
    pub fn sign_draw_relay(
        &self,
        origin: &hub_core::video_media::DrawRelayOrigin,
    ) -> Result<hub_core::wire::Ed25519Signature, CryptoError> {
        origin
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if origin.sharer_device_id != self.device_id {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        crate::signing::sign_draw_relay(&self.signing_key.0, origin)
    }

    /// Signs one frame of this device's voice in a large call
    /// (P-VOICE-FORWARDERS); the origin must be well formed and name this
    /// device as its speaker.
    pub fn sign_voice_frame(
        &self,
        origin: &hub_core::voice_bundle::VoiceFrameOrigin,
    ) -> Result<hub_core::wire::Ed25519Signature, CryptoError> {
        origin
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if origin.speaker_device_id != self.device_id {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        crate::signing::sign_voice_frame(&self.signing_key.0, origin)
    }

    /// Signs a presence state as its author device (plan slice S44a); the
    /// state must be well formed and name this device and generation.
    pub fn sign_presence_state(
        &self,
        unsigned: hub_core::presence_state::PresenceStateUnsigned,
    ) -> Result<hub_core::presence_state::SignedPresenceState, CryptoError> {
        unsigned
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.device_id != self.device_id || unsigned.device_generation != self.generation {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign(&self.signing_key.0, unsigned)
    }

    /// Signs a redacted room member profile card as its signer device (plan
    /// slice S47b); the card must be well formed and name this device, its
    /// generation and signing key.
    pub fn sign_room_member_profile_card(
        &self,
        unsigned: hub_core::room_member_profile_card::RoomMemberProfileCardUnsigned,
    ) -> Result<hub_core::room_member_profile_card::RoomMemberProfileCard, CryptoError> {
        unsigned
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.signer_device_id != self.device_id
            || unsigned.signer_device_generation != self.generation
            || unsigned.signer_public_key != self.signing_key.public_key()
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign(&self.signing_key.0, unsigned)
    }

    /// #51: signs a reaction state as its reactor's device; the state must
    /// be well formed and name this device and generation.
    pub fn sign_room_scoped_reaction_state(
        &self,
        unsigned: hub_core::room_scoped_reaction::RoomScopedReactionStateUnsigned,
    ) -> Result<hub_core::room_scoped_reaction::RoomScopedReactionState, CryptoError> {
        unsigned
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.device_id != self.device_id || unsigned.device_generation != self.generation {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign(&self.signing_key.0, unsigned)
    }

    /// Polls: signs a poll definition as its author's device; the state must
    /// be well formed and name this device and generation.
    pub fn sign_room_scoped_poll_definition_state(
        &self,
        unsigned: hub_core::room_scoped_poll::RoomScopedPollDefinitionStateUnsigned,
    ) -> Result<hub_core::room_scoped_poll::RoomScopedPollDefinitionState, CryptoError> {
        unsigned
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.device_id != self.device_id || unsigned.device_generation != self.generation {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign(&self.signing_key.0, unsigned)
    }

    /// Polls: signs a poll vote as its voter's device; the state must be well
    /// formed and name this device and generation.
    pub fn sign_room_scoped_poll_vote_state(
        &self,
        unsigned: hub_core::room_scoped_poll::RoomScopedPollVoteStateUnsigned,
    ) -> Result<hub_core::room_scoped_poll::RoomScopedPollVoteState, CryptoError> {
        unsigned
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.device_id != self.device_id || unsigned.device_generation != self.generation {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign(&self.signing_key.0, unsigned)
    }

    /// Polls: signs a poll end as its author's device; the state must be well
    /// formed and name this device and generation.
    pub fn sign_room_scoped_poll_end_state(
        &self,
        unsigned: hub_core::room_scoped_poll::RoomScopedPollEndStateUnsigned,
    ) -> Result<hub_core::room_scoped_poll::RoomScopedPollEndState, CryptoError> {
        unsigned
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.device_id != self.device_id || unsigned.device_generation != self.generation {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign(&self.signing_key.0, unsigned)
    }

    /// Signs a typing signal as its author device (plan slice S44a); the
    /// signal must be well formed and name this device and generation.
    pub fn sign_typing_signal(
        &self,
        unsigned: hub_core::typing_signal::TypingSignalUnsigned,
    ) -> Result<hub_core::typing_signal::SignedTypingSignal, CryptoError> {
        unsigned
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.device_id != self.device_id || unsigned.device_generation != self.generation {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign(&self.signing_key.0, unsigned)
    }

    /// Signs an attestation of a governance checkpoint this device
    /// recomputed (P-SPACE-CHECKPOINTS section 6); it must be well formed and
    /// name this device and generation.
    pub fn sign_checkpoint_attestation(
        &self,
        unsigned: hub_core::governance_checkpoint::CheckpointAttestationUnsigned,
    ) -> Result<hub_core::governance_checkpoint::SignedCheckpointAttestation, CryptoError> {
        unsigned
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.device_id != self.device_id || unsigned.device_generation != self.generation {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign(&self.signing_key.0, unsigned)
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
        sign(&self.signing_key.0, unsigned)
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
        sign(&self.signing_key.0, unsigned)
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
        sign(&self.signing_key.0, unsigned)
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
        sign(&self.signing_key.0, unsigned)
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
        sign(&self.signing_key.0, unsigned)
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
        sign(&self.signing_key.0, unsigned)
    }

    pub(crate) fn sign_room_scoped_session_proof(
        &self,
        unsigned: RoomScopedProofUnsigned,
    ) -> Result<SignedRoomScopedProof, CryptoError> {
        sign_room_scoped_session_proof(&self.signing_key.0, unsigned)
    }

    /// TH-36: this device's signature over its join-link request.
    pub(crate) fn sign_join_link_request_statement(
        &self,
        statement: &hub_core::room_join_link::RoomJoinLinkRequestStatement,
    ) -> Result<hub_core::wire::Ed25519Signature, CryptoError> {
        crate::signing::sign_canonical(
            &self.signing_key.0,
            hub_core::domains::SignatureDomain::RoomJoinLinkRequest,
            statement,
        )
    }

    pub(crate) fn sign_voice_link_proof(
        &self,
        unsigned: hub_core::voice_link::VoiceLinkProofUnsigned,
    ) -> Result<hub_core::voice_link::SignedVoiceLinkProof, CryptoError> {
        crate::signing::sign_voice_link_device_proof(&self.signing_key.0, unsigned)
    }

    pub(crate) fn sign_audio_session_proof(
        &self,
        unsigned: AudioSessionProofUnsigned,
    ) -> Result<AudioSessionProof, CryptoError> {
        sign(&self.signing_key.0, unsigned)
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
        sign(&self.signing_key.0, unsigned)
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
        sign(&self.signing_key.0, unsigned)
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
        sign(&self.signing_key.0, unsigned)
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
        sign(&self.signing_key.0, unsigned)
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
        sign(&self.signing_key.0, unsigned)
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
        sign(&self.signing_key.0, unsigned)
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
        sign(&self.signing_key.0, unsigned)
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
        sign(&self.signing_key.0, unsigned)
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
        sign(&self.signing_key.0, unsigned)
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
        sign(&self.signing_key.0, unsigned)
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
        sign(&self.signing_key.0, unsigned)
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
        let card: HubCard = sign(&self.signing_key.0, unsigned)?;
        if let Some(proof_bytes) = &card.unsigned.inline_manifest_proof {
            let proof = decode_canonical_body::<ManifestGovernanceProof>(proof_bytes.as_slice())
                .map_err(|_| CryptoError::InvalidProtocolBody)?;
            crate::hub_card::check_hub_card(
                &card,
                &proof
                    .manifest
                    .decode()
                    .map_err(|_| CryptoError::InvalidProtocolBody)?,
            )?;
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
        sign(&self.signing_key.0, unsigned)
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
        sign(&self.signing_key.0, unsigned)
    }

    /// #182: signs one DM-history share grant for this device. The unsigned body names the
    /// signing device and generation, which must be this one.
    pub fn sign_dm_history_share_grant(
        &self,
        unsigned: DmHistoryShareGrantUnsigned,
    ) -> Result<SignedDmHistoryShareGrant, CryptoError> {
        unsigned
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.signer_device_id != self.device_id
            || unsigned.signer_device_generation != self.generation
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        sign(&self.signing_key.0, unsigned)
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
        sign(&self.signing_key.0, unsigned)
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
        sign(&self.signing_key.0, unsigned)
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
        sign(&self.signing_key.0, unsigned)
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
