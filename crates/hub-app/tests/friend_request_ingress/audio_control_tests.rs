use super::*;
use hub_core::{
    audio::{
        AudioAccept, AudioAdmissionSecret, AudioCodecProfile, AudioOffer, AudioParticipant,
        AudioScope, AudioScopeKind, AudioSessionContext,
    },
    ids::AudioSessionId,
    limits::{
        AUDIO_CHANNELS, AUDIO_CONTROL_TTL_MS, AUDIO_FRAME_DURATION_MS, AUDIO_MAX_BITRATE_BPS,
        AUDIO_MAX_DURATION_MS, AUDIO_MIN_BITRATE_BPS, AUDIO_SAMPLE_RATE_HZ,
    },
};

struct AcceptedPair {
    _sender_dir: tempfile::TempDir,
    _receiver_dir: tempfile::TempDir,
    sender_app: Arc<HubApp>,
    receiver_app: Arc<HubApp>,
    sender_device: Arc<DeviceKeyBundle>,
    receiver_device: Arc<DeviceKeyBundle>,
    sender_proof: ManifestProofBytes,
    receiver_proof: ManifestProofBytes,
    sender_manifest: hub_core::manifest::DeviceManifest,
    receiver_manifest: hub_core::manifest::DeviceManifest,
    sender_account: AccountId,
    receiver_account: AccountId,
    sender_live: support::LiveAuthenticatedPeer,
    receiver_live: support::LiveAuthenticatedPeer,
}

async fn accepted_pair() -> AcceptedPair {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 141);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 151);
    let sender_account = sender.root.account_id();
    let receiver_account = receiver.root.account_id();
    let sender_proof = sender.proof_bytes();
    let receiver_proof = receiver.proof_bytes();
    let sender_manifest = sender.proof.manifest.clone();
    let receiver_manifest = receiver.proof.manifest.clone();
    let sender_card = sender.card();
    let receiver_card = receiver.card();
    let sender_live = support::live_authenticated_peer(sender.endpoint_secret.clone()).await;
    let receiver_live = support::live_authenticated_peer(receiver.endpoint_secret.clone()).await;
    let sender_dir = tempfile::tempdir().unwrap();
    let receiver_dir = tempfile::tempdir().unwrap();
    let sender_app = Arc::new(HubApp::open(Some(sender_dir.path())).unwrap());
    let receiver_app = Arc::new(HubApp::open(Some(receiver_dir.path())).unwrap());
    install_local_account(&sender_app, &sender);
    install_local_account(&receiver_app, &receiver);
    let sender_device = Arc::new(sender.device);
    let receiver_device = Arc::new(receiver.device);

    let requested = sender_app
        .friend_authoring()
        .request(
            Arc::clone(&sender_device),
            sender_proof.clone(),
            &sender_card,
            &receiver_card,
            FriendDisplayName::new("Sender".to_owned()).unwrap(),
            None,
            1_000,
            &mut PatternEntropy(161),
        )
        .unwrap();
    let request_receipt = FriendRequestIngress::with_clock(
        Arc::clone(&receiver_app),
        Arc::clone(&receiver_device),
        receiver_proof.clone(),
        fixed_time,
    )
    .unwrap()
    .receive(
        sender_live.peer(),
        FriendControlBody::Request(requested.request),
    )
    .unwrap();
    sender_app
        .deliveries()
        .apply_receipt_body(&request_receipt, 2_100)
        .unwrap();
    let accepted = receiver_app
        .friend_authoring()
        .accept(
            Arc::clone(&receiver_device),
            receiver_proof.clone(),
            &receiver_card,
            sender_account,
            requested.request_id,
            2_500,
            &mut PatternEntropy(171),
        )
        .unwrap();
    let decision_receipt = FriendRequestIngress::with_clock(
        Arc::clone(&sender_app),
        Arc::clone(&sender_device),
        sender_proof.clone(),
        later_time,
    )
    .unwrap()
    .receive(
        receiver_live.peer(),
        FriendControlBody::Decision(accepted.decision),
    )
    .unwrap();
    receiver_app
        .deliveries()
        .apply_receipt_body(&decision_receipt, 3_100)
        .unwrap();

    AcceptedPair {
        _sender_dir: sender_dir,
        _receiver_dir: receiver_dir,
        sender_app,
        receiver_app,
        sender_device,
        receiver_device,
        sender_proof,
        receiver_proof,
        sender_manifest,
        receiver_manifest,
        sender_account,
        receiver_account,
        sender_live,
        receiver_live,
    }
}

fn participant(
    account_id: AccountId,
    device: &DeviceKeyBundle,
    manifest: &hub_core::manifest::DeviceManifest,
) -> AudioParticipant {
    AudioParticipant {
        account_id,
        device_id: device.device_id(),
        device_generation: device.generation(),
        manifest_id: manifest.manifest_id,
    }
}

fn context(pair: &AcceptedPair) -> AudioSessionContext {
    AudioSessionContext {
        session_id: AudioSessionId::from_bytes([181; 16]),
        offerer: participant(
            pair.sender_account,
            &pair.sender_device,
            &pair.sender_manifest,
        ),
        answerer: participant(
            pair.receiver_account,
            &pair.receiver_device,
            &pair.receiver_manifest,
        ),
        scope: AudioScope {
            kind: AudioScopeKind::DIRECT,
            room_id: None,
            room_authority: None,
        },
        codec_profile: AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS,
        channels: AUDIO_CHANNELS,
        sample_rate_hz: AUDIO_SAMPLE_RATE_HZ,
        frame_duration_ms: AUDIO_FRAME_DURATION_MS,
        min_bitrate_bps: AUDIO_MIN_BITRATE_BPS,
        max_bitrate_bps: AUDIO_MAX_BITRATE_BPS,
        max_duration_ms: AUDIO_MAX_DURATION_MS,
    }
}

fn offer_receive_time() -> u64 {
    5_000
}

fn accept_receive_time() -> u64 {
    7_000
}

#[tokio::test]
async fn durable_audio_offer_accept_uses_receipts_without_media_payload_source() {
    let pair = accepted_pair().await;
    let context = context(&pair);
    let offer = AudioOffer {
        version: WireVersion::new(),
        context,
        created_at_ms: 4_000,
        expires_at_ms: 4_000 + AUDIO_CONTROL_TTL_MS,
    };
    let authored_offer = pair
        .sender_app
        .audio_control_authoring()
        .offer(
            Arc::clone(&pair.sender_device),
            pair.sender_proof.clone(),
            offer,
            &mut PatternEntropy(182),
        )
        .unwrap();
    assert!(
        pair.sender_app
            .store()
            .outbox()
            .payload_source(authored_offer.delivery.envelope.delivery_id)
            .unwrap()
            .is_none()
    );

    let receiver_ingress = FriendPacketIngress::with_clock(
        Arc::clone(&pair.receiver_app),
        Arc::clone(&pair.receiver_device),
        pair.receiver_proof.clone(),
        offer_receive_time,
    )
    .unwrap();
    let first_receipt = receiver_ingress
        .receive(pair.sender_live.peer(), authored_offer.packet.clone())
        .unwrap();
    let duplicate_receipt = receiver_ingress
        .receive(pair.sender_live.peer(), authored_offer.packet)
        .unwrap();
    assert_eq!(first_receipt.receipt, duplicate_receipt.receipt);
    pair.sender_app
        .deliveries()
        .apply_receipt_body(&first_receipt, 5_100)
        .unwrap();

    let accept = AudioAccept {
        version: WireVersion::new(),
        context,
        offer_packet_id: first_receipt.receipt.unsigned.packet_id,
        selected_bitrate_bps: 24_000,
        admission_secret: AudioAdmissionSecret::from_bytes([183; 32]),
        created_at_ms: 6_000,
        expires_at_ms: 6_000 + AUDIO_CONTROL_TTL_MS,
    };
    let authored_accept = pair
        .receiver_app
        .audio_control_authoring()
        .accept(
            Arc::clone(&pair.receiver_device),
            pair.receiver_proof.clone(),
            accept,
            &mut PatternEntropy(184),
        )
        .unwrap();
    assert!(
        pair.receiver_app
            .store()
            .outbox()
            .payload_source(authored_accept.delivery.envelope.delivery_id)
            .unwrap()
            .is_none()
    );
    FriendPacketIngress::with_clock(
        Arc::clone(&pair.sender_app),
        Arc::clone(&pair.sender_device),
        pair.sender_proof.clone(),
        accept_receive_time,
    )
    .unwrap()
    .receive(pair.receiver_live.peer(), authored_accept.packet)
    .unwrap();

    assert!(
        pair.sender_app
            .store()
            .audio_sessions()
            .get(pair.sender_account, context.session_id)
            .unwrap()
            .is_some()
    );
    assert!(
        pair.receiver_app
            .store()
            .audio_sessions()
            .get(pair.receiver_account, context.session_id)
            .unwrap()
            .is_some()
    );
}
