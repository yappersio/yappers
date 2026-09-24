use super::*;
use hub_app::{
    AudioAuthorityError, AudioCaptureFrame, AudioSessionResponderAuthService, LiveAudioSessionEnd,
    incoming_audio_responder, live_audio_media_channel, prepare_audio_session,
    run_live_audio_session,
};
use hub_core::{
    audio::{
        AudioAccept, AudioAdmissionSecret, AudioCodecProfile, AudioOffer, AudioParticipant,
        AudioScope, AudioScopeKind, AudioSessionContext, AudioStop, AudioStopReason,
    },
    audio_session::{AudioSessionHelloTranscript, AudioSessionRole},
    ids::AudioSessionId,
    limits::{
        AUDIO_CHANNELS, AUDIO_CONTROL_TTL_MS, AUDIO_FRAME_DURATION_MS, AUDIO_MAX_BITRATE_BPS,
        AUDIO_MAX_DURATION_MS, AUDIO_MIN_BITRATE_BPS, AUDIO_SAMPLE_RATE_HZ,
    },
};
use hub_crypto::{
    AudioSessionExporterSecret, bind_audio_session_exporter, create_audio_session_proof,
};
use hub_net::{
    EndpointMode, HubProtocol, HubRouterBuilder, HubTransportPath,
    live_audio::{AudioSessionInitiatorAuth, LiveAudioClient, LiveAudioProtocolHandler},
};
use tokio::time::{advance, pause, sleep, timeout};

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
    sender_endpoint_secret: iroh::SecretKey,
    receiver_endpoint_secret: iroh::SecretKey,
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
    let sender_endpoint_secret = sender.endpoint_secret.clone();
    let receiver_endpoint_secret = receiver.endpoint_secret.clone();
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
    .receive_test(
        sender_live.peer(),
        FriendControlBody::Request(requested.request),
    )
    .unwrap();
    sender_app
        .deliveries()
        .apply_test_receipt_exchange(&request_receipt, 2_100)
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
    .receive_test(
        receiver_live.peer(),
        FriendControlBody::Decision(accepted.decision),
    )
    .unwrap();
    receiver_app
        .deliveries()
        .apply_test_receipt_exchange(&decision_receipt, 3_100)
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
        sender_endpoint_secret,
        receiver_endpoint_secret,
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
        .unwrap()
        .prepare_for_test(&pair.sender_app, &pair.sender_device);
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
        .receive_test(pair.sender_live.peer(), authored_offer.packet.clone())
        .unwrap();
    let duplicate_receipt = receiver_ingress
        .receive_test(pair.sender_live.peer(), authored_offer.packet)
        .unwrap();
    assert_eq!(first_receipt.receipt, duplicate_receipt.receipt);
    pair.sender_app
        .deliveries()
        .apply_test_receipt_exchange(&first_receipt, 5_100)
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
        .unwrap()
        .prepare_for_test(&pair.receiver_app, &pair.receiver_device);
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
    .receive_test(pair.receiver_live.peer(), authored_accept.packet)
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

#[tokio::test]
async fn live_audio_runtime_binds_durable_acceptance_and_stops_on_authority_change() {
    let pair = accepted_pair().await;
    let context = context(&pair);
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let offer = AudioOffer {
        version: WireVersion::new(),
        context,
        created_at_ms: now_ms - 2_000,
        expires_at_ms: now_ms - 2_000 + AUDIO_CONTROL_TTL_MS,
    };
    let authored_offer = pair
        .sender_app
        .audio_control_authoring()
        .offer(
            Arc::clone(&pair.sender_device),
            pair.sender_proof.clone(),
            offer,
            &mut PatternEntropy(191),
        )
        .unwrap()
        .prepare_for_test(&pair.sender_app, &pair.sender_device);
    let offer_receipt = FriendPacketIngress::new(
        Arc::clone(&pair.receiver_app),
        Arc::clone(&pair.receiver_device),
        pair.receiver_proof.clone(),
    )
    .unwrap()
    .receive_test(pair.sender_live.peer(), authored_offer.packet)
    .unwrap();

    let accept = AudioAccept {
        version: WireVersion::new(),
        context,
        offer_packet_id: offer_receipt.receipt.unsigned.packet_id,
        selected_bitrate_bps: 24_000,
        admission_secret: AudioAdmissionSecret::from_bytes([192; 32]),
        created_at_ms: now_ms - 1_000,
        expires_at_ms: now_ms - 1_000 + AUDIO_CONTROL_TTL_MS,
    };
    let authored_accept = pair
        .receiver_app
        .audio_control_authoring()
        .accept(
            Arc::clone(&pair.receiver_device),
            pair.receiver_proof.clone(),
            accept,
            &mut PatternEntropy(193),
        )
        .unwrap()
        .prepare_for_test(&pair.receiver_app, &pair.receiver_device);
    FriendPacketIngress::new(
        Arc::clone(&pair.sender_app),
        Arc::clone(&pair.sender_device),
        pair.sender_proof.clone(),
    )
    .unwrap()
    .receive_test(pair.receiver_live.peer(), authored_accept.packet)
    .unwrap();

    let prepared = prepare_audio_session(
        Arc::clone(&pair.sender_app),
        pair.sender_account,
        Arc::clone(&pair.sender_device),
        context.session_id,
    )
    .unwrap();
    assert_eq!(prepared.hello.role, AudioSessionRole::INITIATOR);
    assert_eq!(prepared.hello.parameters.context, context);
    assert_eq!(
        prepared.destination.id.as_bytes(),
        pair.receiver_manifest.id_body.active_devices.as_slice()[0]
            .iroh_endpoint_id
            .as_bytes()
    );

    let mut responder_hello = prepared.hello;
    responder_hello.role = AudioSessionRole::RESPONDER;
    responder_hello.connection_nonce = hub_core::wire::AudioSessionNonce::from_bytes([194; 32]);
    let exporter = AudioSessionExporterSecret::try_from_bytes([195; 32]).unwrap();
    let transcript = bind_audio_session_exporter(
        AudioSessionHelloTranscript {
            version: WireVersion::new(),
            initiator_hello: prepared.hello,
            responder_hello,
        },
        &exporter,
    )
    .unwrap();
    let responder_proof = create_audio_session_proof(
        &pair.receiver_device,
        &pair.receiver_manifest,
        prepared.hello.parameters,
        &transcript,
        AudioSessionRole::RESPONDER,
        &exporter,
        None,
    )
    .unwrap();
    let authority = prepared
        .authorization
        .authorize_responder(
            pair.receiver_live.peer(),
            &transcript,
            &exporter,
            &responder_proof,
        )
        .await
        .unwrap();
    authority.revalidate().unwrap();

    let stop = AudioStop {
        version: WireVersion::new(),
        context,
        offer_packet_id: accept.offer_packet_id,
        actor: context.answerer,
        reason: AudioStopReason::CANCELLED,
        created_at_ms: now_ms,
        expires_at_ms: now_ms + AUDIO_CONTROL_TTL_MS,
    };
    let authored_stop = pair
        .receiver_app
        .audio_control_authoring()
        .stop(
            Arc::clone(&pair.receiver_device),
            pair.receiver_proof.clone(),
            stop,
            &mut PatternEntropy(196),
        )
        .unwrap()
        .prepare_for_test(&pair.receiver_app, &pair.receiver_device);
    FriendPacketIngress::new(
        Arc::clone(&pair.sender_app),
        Arc::clone(&pair.sender_device),
        pair.sender_proof.clone(),
    )
    .unwrap()
    .receive_test(pair.receiver_live.peer(), authored_stop.packet)
    .unwrap();
    assert_eq!(authority.revalidate(), Err(AudioAuthorityError::Changed));
}

#[tokio::test]
async fn authenticated_live_audio_exchanges_pcm_without_durable_media() {
    let pair = accepted_pair().await;
    let context = context(&pair);
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    establish_audio_controls(&pair, context, now_ms);

    drop(pair.sender_live);
    drop(pair.receiver_live);
    tokio::task::yield_now().await;

    let receiver_endpoint = hub_net::EndpointConfig::new(
        pair.receiver_endpoint_secret.clone(),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let (responder, mut incoming) =
        incoming_audio_responder(AudioSessionResponderAuthService::new(
            Arc::clone(&pair.receiver_app),
            pair.receiver_account,
            Arc::clone(&pair.receiver_device),
        ));
    let receiver_router = HubRouterBuilder::new(receiver_endpoint.clone())
        .accept_handler(
            HubProtocol::LiveAudio,
            LiveAudioProtocolHandler::new(
                pair.receiver_manifest.id_body.active_devices.as_slice()[0].iroh_endpoint_id,
                responder,
            ),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let sender_endpoint =
        hub_net::EndpointConfig::new(pair.sender_endpoint_secret.clone(), EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap();
    let prepared = prepare_audio_session(
        Arc::clone(&pair.sender_app),
        pair.sender_account,
        Arc::clone(&pair.sender_device),
        context.session_id,
    )
    .unwrap();
    let client = LiveAudioClient::new(
        pair.sender_manifest.id_body.active_devices.as_slice()[0].iroh_endpoint_id,
        Arc::new(prepared.authorization),
    );
    let sender_session = client
        .connect(
            &sender_endpoint,
            receiver_router.endpoint().addr(),
            prepared.hello,
        )
        .await
        .unwrap();
    let receiver_session = timeout(Duration::from_secs(5), incoming.recv())
        .await
        .unwrap()
        .unwrap()
        .into_session();
    let packet_persistence_before = [
        pair.sender_app
            .store()
            .packet_persistence_snapshot()
            .unwrap(),
        pair.receiver_app
            .store()
            .packet_persistence_snapshot()
            .unwrap(),
    ];
    let sender_activity_before = pair
        .sender_app
        .activity()
        .current(pair.sender_account)
        .unwrap();
    let receiver_activity_before = pair
        .receiver_app
        .activity()
        .current(pair.receiver_account)
        .unwrap();
    let sender_diagnostics_before = pair
        .sender_app
        .activity()
        .recent_local_diagnostics(pair.sender_account, 50)
        .unwrap();
    let receiver_diagnostics_before = pair
        .receiver_app
        .activity()
        .recent_local_diagnostics(pair.receiver_account, 50)
        .unwrap();
    let sender_session_before = pair
        .sender_app
        .store()
        .audio_sessions()
        .get(pair.sender_account, context.session_id)
        .unwrap();
    let receiver_session_before = pair
        .receiver_app
        .store()
        .audio_sessions()
        .get(pair.receiver_account, context.session_id)
        .unwrap();

    let (sender_media, sender_io) = live_audio_media_channel();
    let (receiver_media, receiver_io) = live_audio_media_channel();
    let sender_task = tokio::spawn(run_live_audio_session(sender_session, sender_io));
    let receiver_task = tokio::spawn(run_live_audio_session(receiver_session, receiver_io));
    for index in 0..5_u64 {
        let sender_pcm = vec![1_000 + index as i16; hub_audio::FRAME_SAMPLES_PER_CHANNEL];
        let receiver_pcm = vec![-1_000 - index as i16; hub_audio::FRAME_SAMPLES_PER_CHANNEL];
        assert_ne!(
            sender_media.submit_capture(
                AudioCaptureFrame::new(sender_pcm, 1_000_000 + index * 20_000).unwrap()
            ),
            hub_app::MediaQueuePush::IgnoredMuted
        );
        assert_ne!(
            receiver_media.submit_capture(
                AudioCaptureFrame::new(receiver_pcm, 2_000_000 + index * 20_000).unwrap()
            ),
            hub_app::MediaQueuePush::IgnoredMuted
        );
        sleep(Duration::from_millis(20)).await;
    }

    let sender_playout = timeout(Duration::from_secs(3), sender_media.next_playout())
        .await
        .unwrap()
        .unwrap();
    let receiver_playout = timeout(Duration::from_secs(3), receiver_media.next_playout())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        sender_playout.pcm().len(),
        hub_audio::FRAME_SAMPLES_PER_CHANNEL
    );
    assert_eq!(
        receiver_playout.pcm().len(),
        hub_audio::FRAME_SAMPLES_PER_CHANNEL
    );
    sleep(Duration::from_millis(600)).await;
    assert!(!sender_task.is_finished());
    assert!(!receiver_task.is_finished());

    sender_media.stop();
    receiver_media.stop();
    let sender_report = timeout(Duration::from_secs(5), sender_task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let receiver_report = timeout(Duration::from_secs(5), receiver_task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    for report in [sender_report, receiver_report] {
        assert_eq!(report.end, LiveAudioSessionEnd::LocalStop);
        assert_eq!(report.path, HubTransportPath::Direct);
        assert!(report.duration_ms >= 500);
        assert!((1..=5).contains(&report.sent_frames));
        assert!(report.playout_frames > 0);
        assert_eq!(
            report.playout_frames,
            report.packet_frames + report.fec_frames + report.plc_frames
        );
        assert_eq!(
            report.playout_frames,
            report.received_frames + report.lost_frames
        );
        assert_eq!(report.received_frames, report.packet_frames);
        assert_eq!(report.lost_frames, report.fec_frames + report.plc_frames);
        assert!(report.late_frames <= report.playout_frames);
        assert!(usize::from(report.max_queue_frames) <= hub_audio::MAX_JITTER_BUFFER_FRAMES);
        assert!(report.final_rtt_ms <= hub_audio::RECEIVER_REPORT_MAX_RTT_MS);
    }

    sender_endpoint.close().await;
    receiver_router.shutdown().await.unwrap();
    receiver_endpoint.close().await;
    assert_eq!(
        [
            pair.sender_app
                .store()
                .packet_persistence_snapshot()
                .unwrap(),
            pair.receiver_app
                .store()
                .packet_persistence_snapshot()
                .unwrap(),
        ],
        packet_persistence_before,
        "live media changed durable packet state"
    );
    assert_eq!(
        pair.sender_app
            .activity()
            .current(pair.sender_account)
            .unwrap(),
        sender_activity_before
    );
    assert_eq!(
        pair.receiver_app
            .activity()
            .current(pair.receiver_account)
            .unwrap(),
        receiver_activity_before
    );
    assert_eq!(
        pair.sender_app
            .activity()
            .recent_local_diagnostics(pair.sender_account, 50)
            .unwrap(),
        sender_diagnostics_before
    );
    assert_eq!(
        pair.receiver_app
            .activity()
            .recent_local_diagnostics(pair.receiver_account, 50)
            .unwrap(),
        receiver_diagnostics_before
    );
    assert_eq!(
        pair.sender_app
            .store()
            .audio_sessions()
            .get(pair.sender_account, context.session_id)
            .unwrap(),
        sender_session_before
    );
    assert_eq!(
        pair.receiver_app
            .store()
            .audio_sessions()
            .get(pair.receiver_account, context.session_id)
            .unwrap(),
        receiver_session_before
    );
}

#[tokio::test]
async fn authenticated_silent_live_audio_keeps_running_until_stopped() {
    let pair = accepted_pair().await;
    let context = context(&pair);
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    establish_audio_controls(&pair, context, now_ms);

    drop(pair.sender_live);
    drop(pair.receiver_live);
    tokio::task::yield_now().await;

    let receiver_endpoint = hub_net::EndpointConfig::new(
        pair.receiver_endpoint_secret.clone(),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let (responder, mut incoming) =
        incoming_audio_responder(AudioSessionResponderAuthService::new(
            Arc::clone(&pair.receiver_app),
            pair.receiver_account,
            Arc::clone(&pair.receiver_device),
        ));
    let receiver_router = HubRouterBuilder::new(receiver_endpoint.clone())
        .accept_handler(
            HubProtocol::LiveAudio,
            LiveAudioProtocolHandler::new(
                pair.receiver_manifest.id_body.active_devices.as_slice()[0].iroh_endpoint_id,
                responder,
            ),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let sender_endpoint =
        hub_net::EndpointConfig::new(pair.sender_endpoint_secret.clone(), EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap();
    let prepared = prepare_audio_session(
        Arc::clone(&pair.sender_app),
        pair.sender_account,
        Arc::clone(&pair.sender_device),
        context.session_id,
    )
    .unwrap();
    let client = LiveAudioClient::new(
        pair.sender_manifest.id_body.active_devices.as_slice()[0].iroh_endpoint_id,
        Arc::new(prepared.authorization),
    );
    let sender_session = client
        .connect(
            &sender_endpoint,
            receiver_router.endpoint().addr(),
            prepared.hello,
        )
        .await
        .unwrap();
    let receiver_session = timeout(Duration::from_secs(5), incoming.recv())
        .await
        .unwrap()
        .unwrap()
        .into_session();
    let (sender_media, sender_io) = live_audio_media_channel();
    let (receiver_media, receiver_io) = live_audio_media_channel();

    pause();
    let sender_task = tokio::spawn(run_live_audio_session(sender_session, sender_io));
    let receiver_task = tokio::spawn(run_live_audio_session(receiver_session, receiver_io));
    tokio::task::yield_now().await;
    // Past the 10 s after which a silent call used to end: silence never
    // ends a voice session.
    advance(Duration::from_secs(10) + Duration::from_millis(AUDIO_FRAME_DURATION_MS.into())).await;
    tokio::task::yield_now().await;
    assert!(!sender_task.is_finished());
    assert!(!receiver_task.is_finished());

    sender_media.stop();
    receiver_media.stop();
    let (sender_result, receiver_result) = tokio::join!(sender_task, receiver_task);
    for (side, result) in [("sender", sender_result), ("receiver", receiver_result)] {
        let report = result.unwrap().unwrap();
        assert_eq!(
            report.end,
            LiveAudioSessionEnd::LocalStop,
            "{side} session end"
        );
        assert!(
            report.duration_ms > 10_000,
            "{side} session duration was {} ms",
            report.duration_ms,
        );
        assert_eq!(report.sent_frames, 0, "{side} sent frames while silent");
        assert_eq!(
            report.playout_frames, 0,
            "{side} played frames while silent"
        );
    }

    sender_endpoint.close().await;
    receiver_router.shutdown().await.unwrap();
    receiver_endpoint.close().await;
}

fn establish_audio_controls(pair: &AcceptedPair, context: AudioSessionContext, now_ms: u64) {
    let offer = AudioOffer {
        version: WireVersion::new(),
        context,
        created_at_ms: now_ms - 2_000,
        expires_at_ms: now_ms - 2_000 + AUDIO_CONTROL_TTL_MS,
    };
    let authored_offer = pair
        .sender_app
        .audio_control_authoring()
        .offer(
            Arc::clone(&pair.sender_device),
            pair.sender_proof.clone(),
            offer,
            &mut PatternEntropy(201),
        )
        .unwrap()
        .prepare_for_test(&pair.sender_app, &pair.sender_device);
    let offer_receipt = FriendPacketIngress::new(
        Arc::clone(&pair.receiver_app),
        Arc::clone(&pair.receiver_device),
        pair.receiver_proof.clone(),
    )
    .unwrap()
    .receive_test(pair.sender_live.peer(), authored_offer.packet)
    .unwrap();
    let accept = AudioAccept {
        version: WireVersion::new(),
        context,
        offer_packet_id: offer_receipt.receipt.unsigned.packet_id,
        selected_bitrate_bps: 24_000,
        admission_secret: AudioAdmissionSecret::from_bytes([202; 32]),
        created_at_ms: now_ms - 1_000,
        expires_at_ms: now_ms - 1_000 + AUDIO_CONTROL_TTL_MS,
    };
    let authored_accept = pair
        .receiver_app
        .audio_control_authoring()
        .accept(
            Arc::clone(&pair.receiver_device),
            pair.receiver_proof.clone(),
            accept,
            &mut PatternEntropy(203),
        )
        .unwrap()
        .prepare_for_test(&pair.receiver_app, &pair.receiver_device);
    FriendPacketIngress::new(
        Arc::clone(&pair.sender_app),
        Arc::clone(&pair.sender_device),
        pair.sender_proof.clone(),
    )
    .unwrap()
    .receive_test(pair.receiver_live.peer(), authored_accept.packet)
    .unwrap();
}
