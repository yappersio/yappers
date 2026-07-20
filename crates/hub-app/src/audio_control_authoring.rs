use std::sync::Arc;

use hub_core::{
    audio::{
        AUDIO_ACCEPT_CONTENT_TYPE, AUDIO_OFFER_CONTENT_TYPE, AUDIO_REJECT_CONTENT_TYPE,
        AUDIO_STOP_CONTENT_TYPE, AudioAccept, AudioOffer, AudioParticipant, AudioReject, AudioStop,
    },
    codec::encode_canonical_body,
    friend::FriendPacketBody,
    ids::AccountId,
    manifest::ManifestProofBytes,
    wire::{ContentType, PacketKind, PayloadClass, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, EntropySource, PacketMetadata, encrypt_packet_with_nonce};
use hub_store::{AudioControl, OutboxDelivery, SenderSelector};

use crate::{
    AuthoredFriendPacket, HubApp,
    friend_ingress::validate_manifest_proof,
    friend_packet_authoring::{require_accepted_contact, validate_local_device},
};

pub struct AudioControlAuthoring<'app> {
    app: &'app HubApp,
}

impl<'app> AudioControlAuthoring<'app> {
    pub(crate) const fn new(app: &'app HubApp) -> Self {
        Self { app }
    }

    pub fn offer<E: EntropySource>(
        &self,
        device: Arc<DeviceKeyBundle>,
        local_manifest_proof: ManifestProofBytes,
        offer: AudioOffer,
        entropy: &mut E,
    ) -> Result<AuthoredFriendPacket, AudioControlAuthoringError> {
        self.enqueue(
            device,
            local_manifest_proof,
            OutboundAudioControl::Offer(offer),
            entropy,
        )
    }

    pub fn accept<E: EntropySource>(
        &self,
        device: Arc<DeviceKeyBundle>,
        local_manifest_proof: ManifestProofBytes,
        accept: AudioAccept,
        entropy: &mut E,
    ) -> Result<AuthoredFriendPacket, AudioControlAuthoringError> {
        self.enqueue(
            device,
            local_manifest_proof,
            OutboundAudioControl::Accept(accept),
            entropy,
        )
    }

    pub fn reject<E: EntropySource>(
        &self,
        device: Arc<DeviceKeyBundle>,
        local_manifest_proof: ManifestProofBytes,
        reject: AudioReject,
        entropy: &mut E,
    ) -> Result<AuthoredFriendPacket, AudioControlAuthoringError> {
        self.enqueue(
            device,
            local_manifest_proof,
            OutboundAudioControl::Reject(reject),
            entropy,
        )
    }

    pub fn stop<E: EntropySource>(
        &self,
        device: Arc<DeviceKeyBundle>,
        local_manifest_proof: ManifestProofBytes,
        stop: AudioStop,
        entropy: &mut E,
    ) -> Result<AuthoredFriendPacket, AudioControlAuthoringError> {
        self.enqueue(
            device,
            local_manifest_proof,
            OutboundAudioControl::Stop(stop),
            entropy,
        )
    }

    fn enqueue<E: EntropySource>(
        &self,
        device: Arc<DeviceKeyBundle>,
        local_manifest_proof: ManifestProofBytes,
        control: OutboundAudioControl,
        entropy: &mut E,
    ) -> Result<AuthoredFriendPacket, AudioControlAuthoringError> {
        let local = validate_manifest_proof(&local_manifest_proof)?;
        let local_account = local.manifest.id_body.account_id;
        validate_local_device(self.app, &local.manifest, &device)?;
        let local_participant = AudioParticipant {
            account_id: local_account,
            device_id: device.device_id(),
            device_generation: device.generation(),
            manifest_id: local.manifest.manifest_id,
        };
        let peer_account = control.peer_account(local_participant)?;
        require_accepted_contact(self.app, local_account, peer_account)?;
        let peer_route = self
            .app
            .store()
            .hub_cards()
            .current(peer_account)?
            .ok_or(AudioControlAuthoringError::PeerRouteUnavailable)?;
        let payload = control.encode()?;
        let content_type = ContentType::new(control.content_type().to_owned())
            .map_err(|_| AudioControlAuthoringError::InvalidProtocolConstant)?;
        let sender = SenderSelector {
            account_id: local_account,
            device_id: device.device_id(),
            device_generation: device.generation(),
        };
        let delivery = self.app.store().outbox().enqueue_new_audio_control(
            sender,
            peer_account,
            local.manifest.id_body.governance_heads.as_slice(),
            control.as_store_control(),
            entropy,
            |allocation, entropy| {
                encrypt_packet_with_nonce(
                    &device,
                    &local.manifest,
                    peer_route.manifest(),
                    PacketMetadata {
                        delivery_id: allocation.delivery_id,
                        delivery_revision: allocation.delivery_revision,
                        packet_seq: allocation.packet_seq,
                        created_at_ms: control.created_at_ms(),
                        expires_at_ms: Some(control.expires_at_ms()),
                        kind: PacketKind::GENERIC,
                        content_type,
                        schema_version: 1,
                        payload_class: PayloadClass::SESSION_CONTROL,
                    },
                    allocation.nonce,
                    &payload,
                    entropy,
                )
            },
        )?;
        let _ = self
            .app
            .activity()
            .publish_sent(&device, &local.manifest, &delivery.envelope);
        let authority = self
            .app
            .current_manifest_authority(local_account)?
            .for_packet(&device, &delivery.envelope)?;
        Ok(authored_packet(authority, delivery))
    }
}

enum OutboundAudioControl {
    Offer(AudioOffer),
    Accept(AudioAccept),
    Reject(AudioReject),
    Stop(AudioStop),
}

impl OutboundAudioControl {
    fn peer_account(
        &self,
        local: AudioParticipant,
    ) -> Result<AccountId, AudioControlAuthoringError> {
        let context = self.context();
        let expected_sender = match self {
            Self::Offer(_) => context.offerer,
            Self::Accept(_) => context.answerer,
            Self::Reject(value) => value.actor,
            Self::Stop(value) => value.actor,
        };
        if expected_sender != local {
            return Err(AudioControlAuthoringError::LocalParticipantMismatch);
        }
        if local.account_id == context.offerer.account_id {
            Ok(context.answerer.account_id)
        } else if local.account_id == context.answerer.account_id {
            Ok(context.offerer.account_id)
        } else {
            Err(AudioControlAuthoringError::LocalParticipantMismatch)
        }
    }

    fn context(&self) -> hub_core::audio::AudioSessionContext {
        match self {
            Self::Offer(value) => value.context,
            Self::Accept(value) => value.context,
            Self::Reject(value) => value.context,
            Self::Stop(value) => value.context,
        }
    }

    fn content_type(&self) -> &'static str {
        match self {
            Self::Offer(_) => AUDIO_OFFER_CONTENT_TYPE,
            Self::Accept(_) => AUDIO_ACCEPT_CONTENT_TYPE,
            Self::Reject(_) => AUDIO_REJECT_CONTENT_TYPE,
            Self::Stop(_) => AUDIO_STOP_CONTENT_TYPE,
        }
    }

    fn created_at_ms(&self) -> u64 {
        match self {
            Self::Offer(value) => value.created_at_ms,
            Self::Accept(value) => value.created_at_ms,
            Self::Reject(value) => value.created_at_ms,
            Self::Stop(value) => value.created_at_ms,
        }
    }

    fn expires_at_ms(&self) -> u64 {
        match self {
            Self::Offer(value) => value.expires_at_ms,
            Self::Accept(value) => value.expires_at_ms,
            Self::Reject(value) => value.expires_at_ms,
            Self::Stop(value) => value.expires_at_ms,
        }
    }

    fn encode(&self) -> Result<Vec<u8>, hub_core::codec::CanonicalWireError> {
        match self {
            Self::Offer(value) => encode_canonical_body(value),
            Self::Accept(value) => encode_canonical_body(value),
            Self::Reject(value) => encode_canonical_body(value),
            Self::Stop(value) => encode_canonical_body(value),
        }
    }

    fn as_store_control(&self) -> AudioControl<'_> {
        match self {
            Self::Offer(value) => AudioControl::Offer(value),
            Self::Accept(value) => AudioControl::Accept(value),
            Self::Reject(value) => AudioControl::Reject(value),
            Self::Stop(value) => AudioControl::Stop(value),
        }
    }
}

fn authored_packet(
    authority: crate::ManifestAuthorityExchange,
    delivery: OutboxDelivery,
) -> AuthoredFriendPacket {
    AuthoredFriendPacket {
        packet: FriendPacketBody {
            version: WireVersion::new(),
            sender_manifest_governance_proof: authority.carrier,
            packet: delivery.envelope.clone(),
        },
        authority_pages: authority.pages,
        delivery,
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AudioControlAuthoringError {
    #[error("friend packet authoring failed: {0}")]
    FriendPacket(#[source] Box<crate::FriendPacketAuthoringError>),
    #[error(transparent)]
    FriendIngress(#[from] crate::FriendIngressError),
    #[error(transparent)]
    HubCard(#[from] hub_store::HubCardStoreError),
    #[error(transparent)]
    Outbox(#[from] hub_store::OutboxStoreError),
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    #[error("local account/device/manifest is not the required audio control actor")]
    LocalParticipantMismatch,
    #[error("current peer route is unavailable")]
    PeerRouteUnavailable,
    #[error("audio control protocol constant is invalid")]
    InvalidProtocolConstant,
    #[error(transparent)]
    ManifestAuthority(#[from] crate::ManifestAuthorityError),
}

impl From<crate::FriendPacketAuthoringError> for AudioControlAuthoringError {
    fn from(error: crate::FriendPacketAuthoringError) -> Self {
        Self::FriendPacket(Box::new(error))
    }
}
