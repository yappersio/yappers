use super::*;
use hub_app::{
    AudioAuthorityError, AudioCaptureFrame, AudioSessionResponderAuthService, DmCallDirection,
    DmCallError, DmCallNetwork, DmCallOutcome, DmCallPhase, DmCallRecord, DmCallView,
    IncomingAudioSessions, LiveAudioSessionEnd, incoming_audio_responder, live_audio_media_channel,
    prepare_audio_session, run_live_audio_session,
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
use tokio::time::{sleep, timeout};

#[path = "dm_call_authority_tests.rs"]
mod dm_call_authority_tests;
#[path = "dm_call_offer_tests.rs"]
mod dm_call_offer_tests;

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
    install_initial_account(&sender_app, &sender, SENDER_MNEMONIC, 141);
    install_initial_account(&receiver_app, &receiver, RECEIVER_MNEMONIC, 151);
    let installed_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    sender_app
        .install_local_hub_card(&sender_card, installed_at)
        .unwrap();
    receiver_app
        .install_local_hub_card(&receiver_card, installed_at)
        .unwrap();
    know_peer(&sender_app, &receiver);
    know_peer(&receiver_app, &sender);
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
            1_000,
            &mut PatternEntropy(161),
        )
        .unwrap();
    current_admission::admit(
        Arc::clone(&receiver_app),
        &receiver_device,
        &requested.request,
        sender.proof.governance_operations.as_slice(),
        2_000,
    )
    .await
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
        FriendControlBody::decision(accepted.decision),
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
        sender_manifest: sender_manifest.decode().unwrap(),
        receiver_manifest: receiver_manifest.decode().unwrap(),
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
        ext: Default::default(),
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
        ext: Default::default(),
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
        ext: Default::default(),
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
        ext: Default::default(),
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
            accept.clone(),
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

    let mut responder_hello = prepared.hello.clone();
    responder_hello.role = AudioSessionRole::RESPONDER;
    responder_hello.connection_nonce = hub_core::wire::AudioSessionNonce::from_bytes([194; 32]);
    let exporter = AudioSessionExporterSecret::try_from_bytes([195; 32]).unwrap();
    let transcript = bind_audio_session_exporter(
        AudioSessionHelloTranscript {
            version: WireVersion::new(),
            initiator_hello: prepared.hello.clone(),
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
        ext: Default::default(),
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
        .recent(pair.sender_account, 50)
        .unwrap();
    let receiver_activity_before = pair
        .receiver_app
        .activity()
        .recent(pair.receiver_account, 50)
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
            report.packet_frames + report.plc_frames
        );
        assert!(report.stretched_frames <= report.packet_frames);
        assert!((1..=5).contains(&report.received_frames));
        assert_eq!(report.lost_frames, 0);
        assert!(report.late_frames <= report.received_frames);
        assert!(report.max_queue_frames <= u16::from(hub_audio::RECEIVER_REPORT_MAX_QUEUE_FRAMES));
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
            .recent(pair.sender_account, 50)
            .unwrap(),
        sender_activity_before
    );
    assert_eq!(
        pair.receiver_app
            .activity()
            .recent(pair.receiver_account, 50)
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

    let sender_task = tokio::spawn(run_live_audio_session(sender_session, sender_io));
    let receiver_task = tokio::spawn(run_live_audio_session(receiver_session, receiver_io));
    // Past the 10 s after which a silent call used to end: silence never
    // ends a voice session. Real time: each session runs on its own audio
    // thread and clock, which a paused test clock does not move.
    sleep(Duration::from_secs(10) + Duration::from_millis(AUDIO_FRAME_DURATION_MS.into())).await;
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

/// Review B1: once a call's deadline passes, its link ends at once as `Deadline` on the audio
/// thread, with no store read, and the session ends with it instead of spinning on the
/// elapsed deadline.
#[tokio::test]
async fn a_live_audio_call_ends_at_its_deadline() {
    const CALL_MS: u64 = 5_000;
    let pair = accepted_pair().await;
    let mut context = context(&pair);
    context.max_duration_ms = CALL_MS;
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    // The accept is stamped a second before now: the deadline is now + 4 s.
    establish_audio_controls(&pair, context, now_ms);
    let deadline_ms = now_ms - 1_000 + CALL_MS;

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
    let sender_task = tokio::spawn(run_live_audio_session(sender_session, sender_io));
    let receiver_task = tokio::spawn(run_live_audio_session(receiver_session, receiver_io));

    // Real time: each session runs on its own audio thread and clock. Both must end on their
    // own within a second of the deadline; the media handles are never stopped.
    let left_ms = deadline_ms.saturating_sub(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64,
    );
    let ended = timeout(Duration::from_millis(left_ms + 1_000), async {
        tokio::join!(sender_task, receiver_task)
    })
    .await
    .expect("both sessions end within a second of the deadline");
    let ended_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    assert!(ended_ms >= deadline_ms, "ended before the deadline");
    for (side, result) in [("sender", ended.0), ("receiver", ended.1)] {
        let report = result.unwrap().unwrap();
        assert_eq!(
            report.end,
            LiveAudioSessionEnd::Deadline,
            "{side} session end"
        );
    }
    drop((sender_media, receiver_media));

    sender_endpoint.close().await;
    receiver_router.shutdown().await.unwrap();
    receiver_endpoint.close().await;
}

fn establish_audio_controls(pair: &AcceptedPair, context: AudioSessionContext, now_ms: u64) {
    let offer = AudioOffer {
        ext: Default::default(),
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
        ext: Default::default(),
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

/// One side of a DM call over real endpoints: its account endpoint with the
/// live-audio responder, and every record its calls left.
struct DmCallSide {
    app: Arc<HubApp>,
    router: hub_net::HubRouter,
    records: tokio::sync::watch::Receiver<Vec<DmCallRecord>>,
    _incoming: IncomingAudioSessions,
}

/// Two accepted friends, each with a DM call side dialing the other's.
struct DmCallPair {
    _caller_dir: tempfile::TempDir,
    _callee_dir: tempfile::TempDir,
    caller: DmCallSide,
    callee: DmCallSide,
    caller_account: AccountId,
    callee_account: AccountId,
    caller_device: Arc<DeviceKeyBundle>,
    callee_device: Arc<DeviceKeyBundle>,
    /// Each side's DM call network, attached while these live.
    _networks: [DmCallNetwork; 2],
}

async fn dm_call_side(
    app: &Arc<HubApp>,
    account: AccountId,
    device: &Arc<DeviceKeyBundle>,
    manifest: &hub_core::manifest::DeviceManifest,
    endpoint_secret: iroh::SecretKey,
) -> DmCallSide {
    let endpoint = hub_net::EndpointConfig::new(endpoint_secret, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let (responder, incoming) = incoming_audio_responder(AudioSessionResponderAuthService::new(
        Arc::clone(app),
        account,
        Arc::clone(device),
    ));
    let router = HubRouterBuilder::new(endpoint)
        .accept_handler(
            HubProtocol::LiveAudio,
            LiveAudioProtocolHandler::new(
                manifest.id_body.active_devices.as_slice()[0].iroh_endpoint_id,
                responder,
            ),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let (records, receiver) = tokio::sync::watch::channel(Vec::new());
    app.dm_calls()
        .set_record_sink(move |record| records.send_modify(|all| all.push(record)));
    DmCallSide {
        app: Arc::clone(app),
        router,
        records: receiver,
        _incoming: incoming,
    }
}

/// `side`'s DM calls ring out from its endpoint as `device` of `account`,
/// finding `peer`'s device at its router's address, and nothing else.
fn dm_call_dials(
    side: &DmCallSide,
    account: AccountId,
    device: &Arc<DeviceKeyBundle>,
    peer: &DmCallSide,
    peer_manifest: &hub_core::manifest::DeviceManifest,
) -> DmCallNetwork {
    let peer_endpoint_id = peer_manifest.id_body.active_devices.as_slice()[0].iroh_endpoint_id;
    let peer_address = peer.router.endpoint().addr();
    side.app.dm_calls().attach_network(
        side.router.endpoint().clone(),
        account,
        Arc::clone(device),
        Arc::new(move |endpoint_id: IrohEndpointId| {
            (endpoint_id == peer_endpoint_id).then(|| peer_address.clone())
        }),
    )
}

async fn dm_call_pair() -> DmCallPair {
    let AcceptedPair {
        _sender_dir,
        _receiver_dir,
        sender_app,
        receiver_app,
        sender_device,
        receiver_device,
        sender_manifest,
        receiver_manifest,
        sender_endpoint_secret,
        receiver_endpoint_secret,
        sender_account,
        receiver_account,
        sender_live,
        receiver_live,
        ..
    } = accepted_pair().await;
    drop(sender_live);
    drop(receiver_live);
    tokio::task::yield_now().await;
    let caller = dm_call_side(
        &sender_app,
        sender_account,
        &sender_device,
        &sender_manifest,
        sender_endpoint_secret,
    )
    .await;
    let callee = dm_call_side(
        &receiver_app,
        receiver_account,
        &receiver_device,
        &receiver_manifest,
        receiver_endpoint_secret,
    )
    .await;
    let networks = [
        dm_call_dials(
            &caller,
            sender_account,
            &sender_device,
            &callee,
            &receiver_manifest,
        ),
        dm_call_dials(
            &callee,
            receiver_account,
            &receiver_device,
            &caller,
            &sender_manifest,
        ),
    ];
    DmCallPair {
        _caller_dir: _sender_dir,
        _callee_dir: _receiver_dir,
        caller,
        callee,
        caller_account: sender_account,
        callee_account: receiver_account,
        caller_device: sender_device,
        callee_device: receiver_device,
        _networks: networks,
    }
}

async fn dm_call_until(
    side: &DmCallSide,
    done: impl Fn(Option<DmCallView>) -> bool,
) -> Option<DmCallView> {
    let mut views = side.app.dm_calls().subscribe();
    timeout(Duration::from_secs(10), async {
        loop {
            let view = *views.borrow_and_update();
            if done(view) {
                return view;
            }
            views.changed().await.unwrap();
        }
    })
    .await
    .expect("the DM call never got there")
}

async fn dm_call_records(side: &DmCallSide, count: usize) -> Vec<DmCallRecord> {
    dm_call_records_within(side, count, Duration::from_secs(10)).await
}

async fn dm_call_records_within(
    side: &DmCallSide,
    count: usize,
    bound: Duration,
) -> Vec<DmCallRecord> {
    let mut records = side.records.clone();
    timeout(bound, async {
        loop {
            if records.borrow_and_update().len() >= count {
                return records.borrow().clone();
            }
            records.changed().await.unwrap();
        }
    })
    .await
    .expect("the DM call never ended")
}

fn dm_call_in_progress(view: Option<DmCallView>) -> bool {
    view.is_some_and(|view| view.phase == DmCallPhase::InCall)
}

#[tokio::test]
async fn dm_call_rings_over_live_audio_carries_audio_both_ways_and_hangs_up_on_both_sides() {
    let pair = dm_call_pair().await;
    let (caller, callee) = (&pair.caller, &pair.callee);

    let (caller_media, caller_io) = live_audio_media_channel();
    let started = caller
        .app
        .dm_calls()
        .start_for_owner(
            caller.app.dm_calls().owner().unwrap(),
            pair.callee_account,
            caller_io,
            true,
        )
        .unwrap();
    let ring = dm_call_until(callee, |view| view.is_some()).await.unwrap();
    assert!(ring.video);
    assert_eq!(ring.call_id, started.call_id);
    assert_eq!(ring.direction, DmCallDirection::Incoming);
    assert_eq!(ring.phase, DmCallPhase::Ringing);
    assert_eq!(ring.peer_account_id, pair.caller_account);
    dm_call_until(caller, |view| view.is_some_and(|view| view.peer_ringing)).await;

    let (callee_media, callee_io) = live_audio_media_channel();
    callee
        .app
        .dm_calls()
        .accept(started.call_id, callee_io)
        .unwrap();
    dm_call_until(caller, dm_call_in_progress).await;
    dm_call_until(callee, dm_call_in_progress).await;

    for index in 0..25_u64 {
        let caller_pcm = vec![1_000 + index as i16; hub_audio::FRAME_SAMPLES_PER_CHANNEL];
        let callee_pcm = vec![-1_000 - index as i16; hub_audio::FRAME_SAMPLES_PER_CHANNEL];
        let caller_frame = AudioCaptureFrame::new(caller_pcm, 1_000_000 + index * 20_000);
        let callee_frame = AudioCaptureFrame::new(callee_pcm, 2_000_000 + index * 20_000);
        let _ = caller_media.submit_capture(caller_frame.unwrap());
        let _ = callee_media.submit_capture(callee_frame.unwrap());
        sleep(Duration::from_millis(20)).await;
    }
    let caller_hears = timeout(Duration::from_secs(3), caller_media.next_playout())
        .await
        .expect("the caller hears the callee")
        .unwrap();
    let callee_hears = timeout(Duration::from_secs(3), callee_media.next_playout())
        .await
        .expect("the callee hears the caller")
        .unwrap();
    assert_eq!(
        caller_hears.pcm().len(),
        hub_audio::FRAME_SAMPLES_PER_CHANNEL
    );
    assert_eq!(
        callee_hears.pcm().len(),
        hub_audio::FRAME_SAMPLES_PER_CHANNEL
    );

    caller.app.dm_calls().hang_up();
    let caller_record = dm_call_records(caller, 1).await[0];
    let callee_record = dm_call_records(callee, 1).await[0];
    for (record, direction) in [
        (caller_record, DmCallDirection::Outgoing),
        (callee_record, DmCallDirection::Incoming),
    ] {
        assert_eq!(record.call_id, started.call_id);
        assert_eq!(record.outcome, DmCallOutcome::Completed);
        assert_eq!(record.direction, direction);
        assert!(record.connected_at_ms.is_some());
        assert!(
            record.duration_ms >= 300,
            "{direction:?} lasted {} ms",
            record.duration_ms
        );
    }
    dm_call_until(caller, |view| view.is_none()).await;
    dm_call_until(callee, |view| view.is_none()).await;
    assert!(caller_media.is_stopped());
    assert!(callee_media.is_stopped());

    caller.router.shutdown().await.unwrap();
    callee.router.shutdown().await.unwrap();
}

#[tokio::test]
async fn dm_call_declined_over_live_audio_ends_both_sides_holds_the_caller_off_and_strangers_fail()
{
    let pair = dm_call_pair().await;
    let (caller, callee) = (&pair.caller, &pair.callee);

    let (caller_media, caller_io) = live_audio_media_channel();
    let started = caller
        .app
        .dm_calls()
        .start(pair.callee_account, caller_io)
        .unwrap();
    dm_call_until(callee, |view| view.is_some()).await;
    callee.app.dm_calls().decline(started.call_id).unwrap();
    assert_eq!(
        dm_call_records(caller, 1).await[0].outcome,
        DmCallOutcome::Declined
    );
    assert_eq!(
        dm_call_records(callee, 1).await[0].outcome,
        DmCallOutcome::Declined
    );
    dm_call_until(caller, |view| view.is_none()).await;
    dm_call_until(callee, |view| view.is_none()).await;
    assert!(caller_media.is_stopped());

    assert_eq!(
        caller
            .app
            .dm_calls()
            .start(AccountId::from_bytes([9; 32]), live_audio_media_channel().1),
        Err(DmCallError::NotAContact),
        "only an accepted contact can be called"
    );

    // US-04: straight after the decline, the caller's own book refuses another ring with
    // "declined, try later" before anything rings on the callee.
    assert_eq!(
        caller
            .app
            .dm_calls()
            .start(pair.callee_account, live_audio_media_channel().1),
        Err(DmCallError::DeclinedTryLater)
    );
    assert!(callee.app.dm_calls().current().is_none());
    assert_eq!(callee.records.borrow().len(), 1);

    caller.router.shutdown().await.unwrap();
    callee.router.shutdown().await.unwrap();
}

/// Where the callee's only device cannot be found, the call keeps calling and ends
/// unavailable. A fresh pair: a decline would hold the caller off first (US-04).
#[tokio::test]
async fn dm_call_to_an_offline_peer_ends_unavailable() {
    let pair = dm_call_pair().await;
    let (caller, callee) = (&pair.caller, &pair.callee);

    // Where the callee's only device cannot be found, the call keeps calling
    // (test round #8: it is dialed again and again) and ends unavailable when the
    // 30 s ring ends; nothing rings on the callee.
    let _offline = caller.app.dm_calls().attach_network(
        caller.router.endpoint().clone(),
        pair.caller_account,
        Arc::clone(&pair.caller_device),
        Arc::new(|_: IrohEndpointId| -> Option<hub_net::IrohEndpointAddr> { None }),
    );
    let (_media, io) = live_audio_media_channel();
    caller
        .app
        .dm_calls()
        .start(pair.callee_account, io)
        .unwrap();
    assert_eq!(
        dm_call_records_within(caller, 1, Duration::from_secs(45)).await[0].outcome,
        DmCallOutcome::Unavailable
    );
    assert!(callee.app.dm_calls().current().is_none());
    assert!(callee.records.borrow().is_empty());

    caller.router.shutdown().await.unwrap();
    callee.router.shutdown().await.unwrap();
}
