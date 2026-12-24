use std::{
    fmt,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU8, AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use hub_core::{
    ALPN_LIVE_AUDIO,
    audio::{AudioCodecProfile, AudioParticipant, AudioScope, AudioScopeKind, AudioSessionContext},
    audio_session::{
        AudioSessionHello, AudioSessionParameters, AudioSessionParticipantBinding,
        AudioSessionProof, AudioSessionRole, AudioSessionTranscript,
    },
    governance::GovernanceRefs,
    ids::{AccountId, AudioSessionId, IrohEndpointId, PacketId},
    limits::{
        AUDIO_CHANNELS, AUDIO_FRAME_DURATION_MS, AUDIO_MAX_BITRATE_BPS, AUDIO_MIN_BITRATE_BPS,
        AUDIO_SAMPLE_RATE_HZ, STREAM_CONNECTION_RECEIVE_WINDOW_BYTES,
    },
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, ManifestIdBody, derive_manifest_id,
    },
    video_media::{EncryptedVideoFrame, VideoFrameFlags, VideoFrameHeader},
    wire::{
        AudioAdmissionSecret, AudioSessionNonce, WireVersion, derive_audio_admission_capability_id,
    },
};
use hub_crypto::{
    AudioSessionExporterSecret, DeviceKeyBundle, EntropyError, EntropySource,
    create_audio_session_proof, verify_audio_session_proof,
};
use hub_net::{
    AuthenticatedTransportPeer, EndpointConfig, EndpointMode, HubProtocol, HubRouterBuilder,
    KnownPeerEndpoints, KnownPeerGroup, ProtocolLimits,
    live_audio::{
        AudioHandshakeAttempt, AudioHandshakeError, AudioSessionInitiatorAuth, LiveAudioClient,
        LiveAudioProtocolHandler, LiveAudioResponderService, LiveAudioSession,
        PreparedAudioResponder,
    },
    voice_link::{read_video_frame, write_video_frame},
};
use iroh::SecretKey;
use tokio::{sync::oneshot, time::timeout};

#[derive(Clone, Copy, Debug)]
enum ServerBehavior {
    Valid,
    WrongEndpoint,
    WrongRole,
    WrongSession,
    WrongEpoch,
    WrongExporter,
    /// Answers the hello only after this long.
    Slow(Duration),
}

struct MarkerEntropy(u8);

impl EntropySource for MarkerEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.checked_add(1).ok_or(EntropyError::Unavailable)?;
        Ok(())
    }
}

struct Fixture {
    offerer: DeviceKeyBundle,
    answerer: DeviceKeyBundle,
    offerer_manifest: DeviceManifest,
    answerer_manifest: DeviceManifest,
    parameters: AudioSessionParameters,
}

impl Fixture {
    fn new(offerer_endpoint: IrohEndpointId, answerer_endpoint: IrohEndpointId) -> Self {
        let offerer = DeviceKeyBundle::generate(3, &mut MarkerEntropy(20)).unwrap();
        let answerer = DeviceKeyBundle::generate(7, &mut MarkerEntropy(40)).unwrap();
        let offerer_manifest = build_manifest(
            AccountId::from_bytes([1; 32]),
            4,
            &offerer,
            offerer_endpoint,
        );
        let answerer_manifest = build_manifest(
            AccountId::from_bytes([2; 32]),
            8,
            &answerer,
            answerer_endpoint,
        );
        let offerer_binding = participant(&offerer_manifest);
        let answerer_binding = participant(&answerer_manifest);
        let accepted_at_ms = unix_time_ms();
        let max_duration_ms = 120_000;
        let parameters = AudioSessionParameters {
            context: AudioSessionContext {
                session_id: AudioSessionId::from_bytes([3; 16]),
                offerer: offerer_binding.participant,
                answerer: answerer_binding.participant,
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
                max_duration_ms,
            },
            offer_packet_id: PacketId::from_bytes([4; 32]),
            admission_capability_id: derive_audio_admission_capability_id(&admission_secret()),
            offerer: offerer_binding,
            answerer: answerer_binding,
            selected_bitrate_bps: 24_000,
            transport_epoch: 2,
            accepted_at_ms,
            absolute_deadline_ms: accepted_at_ms + max_duration_ms,
        };
        Self {
            offerer,
            answerer,
            offerer_manifest,
            answerer_manifest,
            parameters,
        }
    }

    fn initiator_hello(&self) -> AudioSessionHello {
        AudioSessionHello {
            ext: Default::default(),
            version: WireVersion::new(),
            role: AudioSessionRole::INITIATOR,
            parameters: self.parameters,
            connection_nonce: AudioSessionNonce::from_bytes([0x11; 32]),
        }
    }
}

struct Attempt(Arc<AtomicUsize>, u64);

impl AudioHandshakeAttempt for Attempt {
    fn replay_deadline_ms(&self) -> u64 {
        self.1
    }

    fn commit(&mut self, _now_ms: u64) -> Result<(), AudioHandshakeError> {
        self.0.fetch_add(1, Ordering::AcqRel);
        Ok(())
    }
}

struct TestResponder {
    fixture: Arc<Fixture>,
    behavior: ServerBehavior,
    commits: Arc<AtomicUsize>,
    datagram: Mutex<Option<oneshot::Sender<Vec<u8>>>>,
    /// T13: where the one video frame the initiator sends goes, if any.
    video: Mutex<Option<oneshot::Sender<EncryptedVideoFrame>>>,
}

impl fmt::Debug for TestResponder {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TestResponder")
            .field("behavior", &self.behavior)
            .finish_non_exhaustive()
    }
}

impl LiveAudioResponderService for TestResponder {
    type Authorization = ();
    type Attempt = Attempt;

    async fn prepare_responder(
        &self,
        _peer: AuthenticatedTransportPeer,
        initiator: &AudioSessionHello,
    ) -> Result<PreparedAudioResponder<Self::Attempt>, AudioHandshakeError> {
        initiator
            .parameters
            .validate_exact(self.fixture.parameters)
            .map_err(|_| AudioHandshakeError::Rejected("durable parameters differ"))?;
        let mut responder = initiator.clone();
        responder.role = AudioSessionRole::RESPONDER;
        responder.connection_nonce = AudioSessionNonce::from_bytes([0x22; 32]);
        match self.behavior {
            ServerBehavior::Valid | ServerBehavior::WrongExporter => {}
            ServerBehavior::Slow(delay) => tokio::time::sleep(delay).await,
            ServerBehavior::WrongEndpoint => {
                responder.parameters.answerer.endpoint_id = IrohEndpointId::from_bytes([0x99; 32]);
            }
            ServerBehavior::WrongRole => responder.role = AudioSessionRole::INITIATOR,
            ServerBehavior::WrongSession => {
                responder.parameters.context.session_id = AudioSessionId::from_bytes([0x88; 16]);
            }
            ServerBehavior::WrongEpoch => responder.parameters.transport_epoch += 1,
        }
        Ok(PreparedAudioResponder::new(
            responder,
            Attempt(
                self.commits.clone(),
                self.fixture.parameters.absolute_deadline_ms,
            ),
        ))
    }

    async fn prove_responder(
        &self,
        transcript: &AudioSessionTranscript,
        exporter: &AudioSessionExporterSecret,
    ) -> Result<AudioSessionProof, AudioHandshakeError> {
        let wrong_exporter = AudioSessionExporterSecret::try_from_bytes([0x77; 32]).unwrap();
        create_audio_session_proof(
            &self.fixture.answerer,
            &self.fixture.answerer_manifest,
            self.fixture.parameters,
            transcript,
            AudioSessionRole::RESPONDER,
            if matches!(self.behavior, ServerBehavior::WrongExporter) {
                &wrong_exporter
            } else {
                exporter
            },
            None,
        )
        .map_err(|_| AudioHandshakeError::Rejected("responder proof failed"))
    }

    async fn authorize_initiator(
        &self,
        _peer: AuthenticatedTransportPeer,
        transcript: &AudioSessionTranscript,
        exporter: &AudioSessionExporterSecret,
        proof: &AudioSessionProof,
    ) -> Result<Self::Authorization, AudioHandshakeError> {
        verify_audio_session_proof(
            self.fixture.parameters,
            transcript,
            AudioSessionRole::INITIATOR,
            exporter,
            &self.fixture.offerer_manifest,
            proof,
        )
        .map_err(|_| AudioHandshakeError::InvalidProof)
    }

    async fn run_session(
        &self,
        session: LiveAudioSession<Self::Authorization>,
    ) -> Result<(), AudioHandshakeError> {
        let sender = self.datagram.lock().expect("datagram lock").take();
        if let Some(sender) = sender {
            let payload = timeout(Duration::from_secs(5), session.connection().read_datagram())
                .await
                .map_err(|_| AudioHandshakeError::Timeout)?
                .map_err(|_| AudioHandshakeError::Rejected("datagram receive failed"))?;
            let _ = sender.send(payload.to_vec());
        }
        let video = self.video.lock().expect("video lock").take();
        if let Some(video) = video {
            let mut stream = session
                .connection()
                .accept_uni()
                .await
                .map_err(|_| AudioHandshakeError::Rejected("video stream accept failed"))?;
            let frame = read_video_frame(&mut stream)
                .await
                .map_err(|_| AudioHandshakeError::Rejected("video frame read failed"))?;
            let _ = video.send(frame);
        }
        Ok(())
    }
}

struct TestInitiator {
    fixture: Arc<Fixture>,
    commits: Arc<AtomicUsize>,
    wrong_secret: bool,
}

impl fmt::Debug for TestInitiator {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("TestInitiator").finish()
    }
}

impl AudioSessionInitiatorAuth for TestInitiator {
    type Authorization = ();
    type Attempt = Attempt;

    async fn begin_initiator(
        &self,
        initiator: &AudioSessionHello,
    ) -> Result<Self::Attempt, AudioHandshakeError> {
        initiator
            .parameters
            .validate_exact(self.fixture.parameters)
            .map_err(|_| AudioHandshakeError::Rejected("durable parameters differ"))?;
        Ok(Attempt(
            self.commits.clone(),
            self.fixture.parameters.absolute_deadline_ms,
        ))
    }

    async fn authorize_responder(
        &self,
        _peer: AuthenticatedTransportPeer,
        transcript: &AudioSessionTranscript,
        exporter: &AudioSessionExporterSecret,
        proof: &AudioSessionProof,
    ) -> Result<Self::Authorization, AudioHandshakeError> {
        verify_audio_session_proof(
            self.fixture.parameters,
            transcript,
            AudioSessionRole::RESPONDER,
            exporter,
            &self.fixture.answerer_manifest,
            proof,
        )
        .map_err(|_| AudioHandshakeError::InvalidProof)
    }

    async fn prove_initiator(
        &self,
        transcript: &AudioSessionTranscript,
        exporter: &AudioSessionExporterSecret,
    ) -> Result<AudioSessionProof, AudioHandshakeError> {
        let mut proof = create_audio_session_proof(
            &self.fixture.offerer,
            &self.fixture.offerer_manifest,
            self.fixture.parameters,
            transcript,
            AudioSessionRole::INITIATOR,
            exporter,
            Some(&admission_secret()),
        )
        .map_err(|_| AudioHandshakeError::Rejected("initiator proof failed"))?;
        if self.wrong_secret {
            proof.unsigned.admission_secret = Some(AudioAdmissionSecret::from_bytes([0x99; 32]));
        }
        Ok(proof)
    }
}

#[tokio::test]
async fn authenticated_live_audio_admits_datagram_after_ready() {
    let limits = ProtocolLimits::for_protocol(HubProtocol::LiveAudio);
    assert_eq!(limits.max_connections, 16);
    assert_eq!(limits.max_streams, 272);
    assert_eq!(limits.max_bi_streams, 1);
    assert_eq!(limits.max_uni_streams, 128);
    assert_eq!(
        limits.receive_window_bytes,
        Some(STREAM_CONNECTION_RECEIVE_WINDOW_BYTES)
    );
    let (server, client, fixture) = endpoints_and_fixture().await;
    let commits = Arc::new(AtomicUsize::new(0));
    let (sent, received) = oneshot::channel();
    let (video_sent, video_received) = oneshot::channel();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::LiveAudio,
            LiveAudioProtocolHandler::new(
                fixture.parameters.answerer.endpoint_id,
                TestResponder {
                    fixture: fixture.clone(),
                    behavior: ServerBehavior::Valid,
                    commits: commits.clone(),
                    datagram: Mutex::new(Some(sent)),
                    video: Mutex::new(Some(video_sent)),
                },
            ),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let audio = LiveAudioClient::new(
        fixture.parameters.offerer.endpoint_id,
        Arc::new(TestInitiator {
            fixture: fixture.clone(),
            commits: commits.clone(),
            wrong_secret: false,
        }),
    );

    let session = audio
        .connect(&client, router.endpoint().addr(), fixture.initiator_hello())
        .await
        .unwrap();
    assert_eq!(
        session
            .transcript()
            .hello_transcript
            .initiator_hello
            .parameters,
        fixture.parameters
    );
    assert!(session.connection().max_datagram_size().is_some());
    session
        .connection()
        .send_datagram(b"opus-frame".to_vec())
        .unwrap();
    assert_eq!(
        timeout(Duration::from_secs(5), received)
            .await
            .unwrap()
            .unwrap(),
        b"opus-frame"
    );
    assert_eq!(commits.load(Ordering::Acquire), 2);

    // T13: a screen share's frame crosses on a stream of its own, which a
    // live-audio connection allows although the endpoint allows none.
    let header = VideoFrameHeader {
        codec: AudioCodecProfile::VP8,
        flags: VideoFrameFlags::KEYFRAME,
        track: 1,
        encoding: 0,
        generation: 3,
        key_epoch: 1,
        sequence: 0,
        capture_timestamp_us: 1,
        ciphertext_len: 0,
    };
    let frame = EncryptedVideoFrame::new(header, vec![0x44; 150_000]).unwrap();
    let mut stream = session.connection().open_uni().await.unwrap();
    write_video_frame(&mut stream, &frame).await.unwrap();
    assert_eq!(
        timeout(Duration::from_secs(5), video_received)
            .await
            .unwrap()
            .unwrap(),
        frame
    );

    drop(session);
    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn live_audio_rejects_wrong_endpoint_role_exporter_session_epoch_and_secret() {
    for behavior in [
        ServerBehavior::WrongEndpoint,
        ServerBehavior::WrongRole,
        ServerBehavior::WrongExporter,
        ServerBehavior::WrongSession,
        ServerBehavior::WrongEpoch,
    ] {
        assert_rejected(behavior, false).await;
    }
    assert_rejected(ServerBehavior::Valid, true).await;
}

#[tokio::test]
async fn live_audio_rejects_authenticated_replay() {
    let (server, client, fixture) = endpoints_and_fixture().await;
    let commits = Arc::new(AtomicUsize::new(0));
    let (sent, received) = oneshot::channel();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::LiveAudio,
            LiveAudioProtocolHandler::new(
                fixture.parameters.answerer.endpoint_id,
                TestResponder {
                    fixture: fixture.clone(),
                    behavior: ServerBehavior::Valid,
                    commits: commits.clone(),
                    datagram: Mutex::new(Some(sent)),
                    video: Mutex::new(None),
                },
            ),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let audio = LiveAudioClient::new(
        fixture.parameters.offerer.endpoint_id,
        Arc::new(TestInitiator {
            fixture: fixture.clone(),
            commits: commits.clone(),
            wrong_secret: false,
        }),
    );
    let hello = fixture.initiator_hello();
    let session = audio
        .connect(&client, router.endpoint().addr(), hello.clone())
        .await
        .unwrap();
    session
        .connection()
        .send_datagram(b"first".to_vec())
        .unwrap();
    assert_eq!(received.await.unwrap(), b"first");
    drop(session);
    assert!(
        audio
            .connect(&client, router.endpoint().addr(), hello)
            .await
            .is_err()
    );
    assert_eq!(commits.load(Ordering::Acquire), 2);

    client.close().await;
    router.shutdown().await.unwrap();
}

async fn assert_rejected(behavior: ServerBehavior, wrong_secret: bool) {
    let (server, client, fixture) = endpoints_and_fixture().await;
    let commits = Arc::new(AtomicUsize::new(0));
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::LiveAudio,
            LiveAudioProtocolHandler::new(
                fixture.parameters.answerer.endpoint_id,
                TestResponder {
                    fixture: fixture.clone(),
                    behavior,
                    commits: commits.clone(),
                    datagram: Mutex::new(None),
                    video: Mutex::new(None),
                },
            ),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let audio = LiveAudioClient::new(
        fixture.parameters.offerer.endpoint_id,
        Arc::new(TestInitiator {
            fixture: fixture.clone(),
            commits: commits.clone(),
            wrong_secret,
        }),
    );
    assert!(
        audio
            .connect(&client, router.endpoint().addr(), fixture.initiator_hello())
            .await
            .is_err()
    );
    assert_eq!(commits.load(Ordering::Acquire), 0);
    client.close().await;
    router.shutdown().await.unwrap();
}

async fn endpoints_and_fixture() -> (iroh::Endpoint, iroh::Endpoint, Arc<Fixture>) {
    static NEXT_ENDPOINT_KEY: AtomicU8 = AtomicU8::new(81);
    let server_key = NEXT_ENDPOINT_KEY.fetch_add(2, Ordering::Relaxed);
    let client_key = server_key
        .checked_add(1)
        .expect("endpoint test key overflow");
    let server = EndpointConfig::new(
        SecretKey::from_bytes(&[server_key; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let client = EndpointConfig::new(
        SecretKey::from_bytes(&[client_key; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let fixture = Arc::new(Fixture::new(
        IrohEndpointId::from_bytes(*client.id().as_bytes()),
        IrohEndpointId::from_bytes(*server.id().as_bytes()),
    ));
    (server, client, fixture)
}

fn participant(manifest: &DeviceManifest) -> AudioSessionParticipantBinding {
    let device = &manifest.id_body.active_devices.as_slice()[0];
    AudioSessionParticipantBinding {
        participant: AudioParticipant {
            account_id: manifest.id_body.account_id,
            device_id: device.device_id,
            device_generation: device.device_generation,
            manifest_id: manifest.manifest_id,
        },
        endpoint_id: device.iroh_endpoint_id,
    }
}

fn build_manifest(
    account_id: AccountId,
    generation: u32,
    device: &DeviceKeyBundle,
    endpoint_id: IrohEndpointId,
) -> DeviceManifest {
    let id_body = ManifestIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id,
        generation,
        governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
        active_devices: ActiveDevices::new(vec![ActiveDeviceEntry {
            device_id: device.device_id(),
            device_generation: device.generation(),
            signing_public_key: device.signing_key().public_key(),
            encryption_public_key: device.encryption_key().public_key(),
            iroh_endpoint_id: endpoint_id,
        }])
        .unwrap(),
    };
    DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&id_body).unwrap(),
        id_body,
    }
}

fn admission_secret() -> AudioAdmissionSecret {
    AudioAdmissionSecret::from_bytes([0x55; 32])
}

fn unix_time_ms() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

fn holding_responder(fixture: &Arc<Fixture>) -> LiveAudioProtocolHandler<TestResponder> {
    LiveAudioProtocolHandler::new(
        fixture.parameters.answerer.endpoint_id,
        TestResponder {
            fixture: fixture.clone(),
            behavior: ServerBehavior::Valid,
            commits: Arc::new(AtomicUsize::new(0)),
            datagram: Mutex::new(None),
            video: Mutex::new(None),
        },
    )
}

/// BE-01 follow-up: a live-audio connection gets no stream credit for a
/// share's frames before its handshake authenticated the peer.
#[tokio::test]
async fn a_live_audio_connection_gets_no_frame_streams_before_its_handshake() {
    let (server, client, fixture) = endpoints_and_fixture().await;
    let router = HubRouterBuilder::new(server)
        .accept_handler(HubProtocol::LiveAudio, holding_responder(&fixture))
        .unwrap()
        .spawn()
        .unwrap();
    let connection = client
        .connect(router.endpoint().addr(), ALPN_LIVE_AUDIO)
        .await
        .unwrap();
    assert!(
        timeout(Duration::from_secs(1), connection.open_uni())
            .await
            .is_err(),
        "an unauthenticated peer may open frame streams"
    );
    drop(connection);
    client.close().await;
    router.shutdown().await.unwrap();
}

/// BE-01 follow-up: strangers -- endpoints the router's known peers do not
/// name -- hold at most their share of the live-audio connections before
/// their handshake, so a contact's call still gets in.
#[tokio::test]
async fn strangers_hold_at_most_their_share_of_live_audio_connections() {
    let (server, client, fixture) = endpoints_and_fixture().await;
    let known = KnownPeerEndpoints::default();
    known.replace(KnownPeerGroup::Account, [client.id()]);
    let router = HubRouterBuilder::new(server)
        .with_known_peers(known)
        .accept_handler(HubProtocol::LiveAudio, holding_responder(&fixture))
        .unwrap()
        .spawn()
        .unwrap();
    let address = router.endpoint().addr();
    let mut strangers = Vec::new();
    let mut connections = Vec::new();
    for seed in 0..8_u8 {
        let stranger = EndpointConfig::new(
            SecretKey::from_bytes(&[0xb0 + seed; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        for _ in 0..2 {
            if let Ok(connection) = stranger.connect(address.clone(), ALPN_LIVE_AUDIO).await {
                connections.push(connection);
            }
        }
        strangers.push(stranger);
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let admitted = connections
        .iter()
        .filter(|connection| connection.close_reason().is_none())
        .count();
    println!(
        "{admitted} of {} stranger connections admitted",
        connections.len()
    );
    assert!(
        admitted <= 2,
        "{admitted} stranger connections from one address are admitted"
    );

    let contact = client.connect(address, ALPN_LIVE_AUDIO).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        contact.close_reason().is_none(),
        "the contact's connection was refused: {:?}",
        contact.close_reason()
    );

    drop((connections, contact));
    for stranger in strangers {
        stranger.close().await;
    }
    client.close().await;
    router.shutdown().await.unwrap();
}

/// A caller gives a peer only so long to answer a dial, yet lets one that answered finish its
/// handshake: a phone behind a slow relay is not dialed over and over in vain.
#[tokio::test]
async fn a_short_reach_ends_a_silent_dial_and_leaves_a_slow_handshake_alone() {
    let (server, client, fixture) = endpoints_and_fixture().await;
    let reach = Duration::from_secs(1);
    let commits = Arc::new(AtomicUsize::new(0));
    // The responder keeps the session while it waits for a datagram.
    let (datagram, _received) = oneshot::channel();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::LiveAudio,
            LiveAudioProtocolHandler::new(
                fixture.parameters.answerer.endpoint_id,
                TestResponder {
                    fixture: fixture.clone(),
                    behavior: ServerBehavior::Slow(reach * 2),
                    commits: commits.clone(),
                    datagram: Mutex::new(Some(datagram)),
                    video: Mutex::new(None),
                },
            ),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let audio = LiveAudioClient::new(
        fixture.parameters.offerer.endpoint_id,
        Arc::new(TestInitiator {
            fixture: fixture.clone(),
            commits,
            wrong_secret: false,
        }),
    );
    let started = std::time::Instant::now();
    audio
        .connect_within(
            &client,
            router.endpoint().addr(),
            fixture.initiator_hello(),
            reach,
        )
        .await
        .expect("the peer answered in time, its handshake took longer");
    assert!(started.elapsed() >= reach * 2);

    let silent = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let nobody = iroh::EndpointAddr::new(SecretKey::from_bytes(&[250; 32]).public())
        .with_ip_addr(silent.local_addr().unwrap());
    let started = std::time::Instant::now();
    assert!(
        audio
            .connect_within(&client, nobody, fixture.initiator_hello(), reach)
            .await
            .is_err()
    );
    assert!(started.elapsed() < reach * 2, "{:?}", started.elapsed());
    client.close().await;
    router.shutdown().await.unwrap();
}
