use std::sync::Arc;

use hub_core::{
    audio::{
        AUDIO_ACCEPT_CONTENT_TYPE, AUDIO_OFFER_CONTENT_TYPE, AUDIO_REJECT_CONTENT_TYPE,
        AUDIO_STOP_CONTENT_TYPE, AudioAccept, AudioOffer, AudioParticipant, AudioReject, AudioStop,
    },
    codec::encode_canonical_body,
    ids::AccountId,
    manifest::ManifestProofBytes,
    wire::{ContentType, PacketKind, PayloadClass},
};
use hub_crypto::{DeviceKeyBundle, EntropySource, PacketMetadata, encrypt_packet_for_devices};
use hub_store::{AudioControl, OutboxDelivery, SenderSelector};

use crate::{
    HubApp,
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
    ) -> Result<OutboxDelivery, AudioControlAuthoringError> {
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
    ) -> Result<OutboxDelivery, AudioControlAuthoringError> {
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
    ) -> Result<OutboxDelivery, AudioControlAuthoringError> {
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
    ) -> Result<OutboxDelivery, AudioControlAuthoringError> {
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
    ) -> Result<OutboxDelivery, AudioControlAuthoringError> {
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
        let recipients = crate::delivery_retry::recipient_devices::served_devices(
            self.app,
            local_account,
            peer_account,
            peer_route.manifest(),
        );
        let delivery = self.app.store().outbox().enqueue_new_audio_control(
            sender,
            peer_account,
            local.manifest.id_body.governance_heads.as_slice(),
            control.as_store_control(),
            entropy,
            |allocation, entropy| {
                encrypt_packet_for_devices(
                    &device,
                    &local.manifest,
                    peer_route.manifest(),
                    &recipients,
                    PacketMetadata {
                        delivery_id: allocation.delivery_id,
                        delivery_revision: allocation.delivery_revision,
                        packet_seq: allocation.packet_seq,
                        created_at_ms: control.created_at_ms(),
                        expires_at_ms: Some(control.expires_at_ms()),
                        kind: PacketKind::GENERIC,
                        content_type: content_type.clone(),
                        schema_version: 1,
                        payload_class: PayloadClass::SESSION_CONTROL,
                    },
                    allocation.nonce,
                    &payload,
                    entropy,
                )
            },
        )?;
        let _ = self.app.publish_state_invalidation(
            delivery.envelope.from_account,
            [crate::StateInvalidationScope::Activity],
        );
        Ok(delivery)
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
}

impl From<crate::FriendPacketAuthoringError> for AudioControlAuthoringError {
    fn from(error: crate::FriendPacketAuthoringError) -> Self {
        Self::FriendPacket(Box::new(error))
    }
}

#[cfg(test)]
mod tests {
    use hub_core::{
        audio::{AudioScope, AudioSessionContext},
        ids::AudioSessionId,
        wire::{AudioCodecProfile, AudioScopeKind, WireVersion},
    };

    use super::*;
    use crate::friend_private_decision::lifecycle_tests::{
        AcceptedFixture, AccountFixture, PatternEntropy,
    };

    /// What `account`'s signed account log holds: its own source operations and the revision
    /// of each of its account documents.
    fn account_log_footprint(app: &HubApp, account: AccountId) -> (u64, Vec<(u64, [u8; 32])>) {
        let operations = app
            .store()
            .local_sources()
            .usage(account)
            .unwrap()
            .operation_count;
        let documents = app
            .store()
            .documents()
            .catalog_entries(account)
            .unwrap()
            .into_iter()
            .map(|entry| (entry.revision, *entry.document_id.as_bytes()))
            .collect();
        (operations, documents)
    }

    /// P-ACCOUNT-LOG AL2: a call ring is an activity row, never an account operation: the
    /// account log, its documents and its stored view stay as they were.
    #[test]
    fn a_call_ring_writes_no_account_operation() {
        let fixture = AcceptedFixture::new();
        let app = &fixture.app;
        let account = fixture.local.account_id();
        app.current_account_view(account).unwrap();
        let footprint = account_log_footprint(app, account);
        let rows = app.store().packet_activity().count(account).unwrap();
        let rebuilds = app.account_view_refreshes_for_test();
        let participant = |fixture: &AccountFixture| {
            let device = fixture.device(0);
            AudioParticipant {
                account_id: fixture.account_id(),
                device_id: device.device_id(),
                device_generation: device.generation(),
                manifest_id: fixture.proof.manifest.decode().unwrap().manifest_id,
            }
        };
        let now_ms = hub_core::time::unix_now_ms().unwrap();
        let proof =
            ManifestProofBytes::new(encode_canonical_body(&fixture.local.proof).unwrap()).unwrap();
        let ring = app
            .audio_control_authoring()
            .offer(
                fixture.local.device(0),
                proof,
                AudioOffer {
                    ext: Default::default(),
                    version: WireVersion::new(),
                    context: AudioSessionContext {
                        session_id: AudioSessionId::from_bytes([153; 16]),
                        offerer: participant(&fixture.local),
                        answerer: participant(&fixture.peer),
                        scope: AudioScope {
                            kind: AudioScopeKind::DIRECT,
                            room_id: None,
                            room_authority: None,
                        },
                        codec_profile: AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS,
                        channels: hub_core::limits::AUDIO_CHANNELS,
                        sample_rate_hz: hub_core::limits::AUDIO_SAMPLE_RATE_HZ,
                        frame_duration_ms: hub_core::limits::AUDIO_FRAME_DURATION_MS,
                        min_bitrate_bps: hub_core::limits::AUDIO_MIN_BITRATE_BPS,
                        max_bitrate_bps: hub_core::limits::AUDIO_MAX_BITRATE_BPS,
                        max_duration_ms: hub_core::limits::AUDIO_MAX_DURATION_MS,
                    },
                    created_at_ms: now_ms - 1_000,
                    expires_at_ms: now_ms + 10_000,
                },
                &mut PatternEntropy(154),
            )
            .unwrap();

        assert_eq!(account_log_footprint(app, account), footprint);
        assert_eq!(app.account_view_refreshes_for_test(), rebuilds);
        assert!(
            app.store()
                .account_views()
                .load_current_checkpoint(account)
                .unwrap()
                .is_some(),
            "a session control left the account view stale"
        );
        assert_eq!(
            app.store().packet_activity().count(account).unwrap(),
            rows + 1
        );
        assert!(
            app.activity()
                .recent(account, 50)
                .unwrap()
                .iter()
                .any(|item| item.delivery_id == ring.envelope.delivery_id)
        );
    }
}
