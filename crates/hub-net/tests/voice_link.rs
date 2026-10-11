use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use hub_core::{
    audio_media::EncryptedMediaDatagram,
    ids::{AccountId, ManifestId, RoomChannelId, RoomId},
    video_media::{EncryptedVideoFrame, VideoFrameFlags, VideoFrameHeader},
    voice_link::{
        VOICE_LINK_ALPN, VoiceLinkCloseReason, VoiceLinkHello, VoiceLinkRole, VoiceLinkTranscript,
    },
    voice_state::VoiceJoinId,
    wire::AudioCodecProfile,
};
use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource};
use hub_net::{
    AuthenticatedTransportPeer, EndpointConfig, EndpointMode, HubRouterBuildError,
    HubRouterBuilder, HubTransportPath, IrohEndpoint, KnownPeerEndpoints, KnownPeerGroup,
    voice_link::{
        InboundVoiceLink, IrohVoiceLinkAcceptHandler, IrohVoiceLinkDialer,
        MAX_STRANGER_PENDING_VOICE_LINKS, STRANGER_VOICE_LINK_DEADLINE, VoiceLink,
        VoiceLinkAuthority, VoiceLinkCapacity, VoiceLinkError, VoiceLinkParticipant,
        accept_voice_link, dial_voice_link, read_video_frame, write_video_frame,
    },
};
use iroh::{
    SecretKey,
    endpoint::{Connection, ConnectionError},
    protocol::Router,
};
use tokio::{sync::mpsc, task::JoinSet, time::timeout};

struct MarkerEntropy(u8);

impl EntropySource for MarkerEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

fn participant(seed: u8, account: u8) -> VoiceLinkParticipant {
    VoiceLinkParticipant {
        room_id: RoomId::from_bytes([0x61; 32]),
        channel_id: RoomChannelId::from_bytes([0x62; 32]),
        account_id: AccountId::from_bytes([account; 32]),
        manifest_id: ManifestId::from_bytes([account.wrapping_add(1); 32]),
        join_id: VoiceJoinId::from_bytes([account.wrapping_add(2); 16]),
        device: Arc::new(DeviceKeyBundle::generate(1, &mut MarkerEntropy(seed)).unwrap()),
    }
}

struct Participant(VoiceLinkParticipant);

impl VoiceLinkAuthority for Participant {
    fn now_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| {
                u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
            })
    }

    async fn local_participant(
        &self,
        _initiator: &VoiceLinkHello,
    ) -> Result<VoiceLinkParticipant, VoiceLinkCloseReason> {
        Ok(self.0.clone())
    }

    async fn admit_peer(
        &self,
        _peer: AuthenticatedTransportPeer,
        _transcript: &VoiceLinkTranscript,
        _local_role: VoiceLinkRole,
    ) -> Result<(), VoiceLinkCloseReason> {
        Ok(())
    }
}

#[tokio::test]
async fn voice_link_opens_over_a_local_iroh_router_and_carries_direct_media() {
    let server = EndpointConfig::new(SecretKey::from_bytes(&[0x71; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let bob_capacity = VoiceLinkCapacity::new();
    let (handler, mut incoming) = IrohVoiceLinkAcceptHandler::channel(bob_capacity.clone());
    let router = HubRouterBuilder::new(server)
        .accept_voice_link(handler)
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(SecretKey::from_bytes(&[0x72; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();

    let alice = Participant(participant(10, 0x31));
    let bob = Participant(participant(20, 0x32));
    let alice_capacity = VoiceLinkCapacity::new();
    let dialer = IrohVoiceLinkDialer::new(client.clone());
    let (alice_link, bob_link) = timeout(Duration::from_secs(10), async {
        tokio::join!(
            dial_voice_link(
                &dialer,
                router.endpoint().addr(),
                &alice_capacity,
                &alice.0,
                &alice,
            ),
            async {
                let transport = incoming.recv().await.unwrap();
                accept_voice_link(transport, &bob).await
            }
        )
    })
    .await
    .unwrap();
    let (alice_link, bob_link) = (alice_link.unwrap(), bob_link.unwrap());
    assert_eq!(alice_link.transcript(), bob_link.transcript());
    assert_eq!(alice_link.media_session_id(), bob_link.media_session_id());

    // Loopback is a direct path, so media flows.
    timeout(
        Duration::from_secs(5),
        alice_link
            .path_changes()
            .wait_for(|path| *path == HubTransportPath::Direct),
    )
    .await
    .unwrap()
    .unwrap();
    let frame = EncryptedMediaDatagram {
        session_id: alice_link.media_session_id(),
        receiver_device_id: alice_link.peer_hello().device_id,
        key_epoch: 1,
        sequence: 1,
        codec: AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS,
        ciphertext: vec![0x5a; 160],
    };
    alice_link.send_media(&frame).unwrap();
    assert_eq!(
        timeout(Duration::from_secs(5), bob_link.recv_media())
            .await
            .unwrap()
            .unwrap(),
        frame
    );

    alice_link.send_heartbeat().await.unwrap();
    assert!(bob_link.recv_control().await.is_ok());

    // T13: a video frame crosses on a stream of its own, which a voice link
    // allows its peer although the endpoint allows none by default.
    let header = VideoFrameHeader {
        codec: AudioCodecProfile::H264_ANNEXB,
        flags: VideoFrameFlags::KEYFRAME,
        generation: 7,
        key_epoch: 1,
        sequence: 0,
        capture_timestamp_us: 1,
        ciphertext_len: 0,
    };
    let video = EncryptedVideoFrame::new(header, vec![0x6b; 200_000]).unwrap();
    let mut stream = alice_link.open_video_stream().await.unwrap();
    let (sent, received) = timeout(Duration::from_secs(10), async {
        tokio::join!(write_video_frame(&mut stream, &video), async {
            let mut incoming = bob_link.accept_video_stream().await.unwrap();
            read_video_frame(&mut incoming).await
        })
    })
    .await
    .unwrap();
    sent.unwrap();
    assert_eq!(received.unwrap(), video);
    let stats = alice_link.stats();
    assert_eq!(stats.path, HubTransportPath::Direct);
    assert!(stats.rtt.is_some() && stats.congestion_window_bytes.is_some());
    assert!(stats.sent_bytes >= 200_000);

    drop((alice_link, bob_link));
    assert_eq!(alice_capacity.held(), 0);
    assert_eq!(bob_capacity.held(), 0);
    client.close().await;
    router.shutdown().await.unwrap();
}

/// BE-01: how long a stranger's inbound link may take from its admission to
/// an authorized handshake.
const STRANGER_DEADLINE: Duration = STRANGER_VOICE_LINK_DEADLINE;
/// Most stranger handshakes one device answers at once.
const MAX_STRANGER_HANDSHAKES: usize = MAX_STRANGER_PENDING_VOICE_LINKS;

/// What the router hands the voice links' drain.
type Incoming = mpsc::Receiver<InboundVoiceLink>;
type Inbound = InboundVoiceLink;

/// The voice link handler a device registers, admitting into `capacity`.
fn voice_handler(capacity: &VoiceLinkCapacity) -> (IrohVoiceLinkAcceptHandler, Incoming) {
    IrohVoiceLinkAcceptHandler::channel(capacity.clone())
}

/// The responder's side of the handshake on a link its router admitted.
async fn answer(
    inbound: Inbound,
    capacity: &VoiceLinkCapacity,
    authority: &Participant,
) -> Result<VoiceLink, VoiceLinkError> {
    let _ = capacity;
    accept_voice_link(inbound, authority).await
}

async fn local_endpoint(secret: &SecretKey) -> IrohEndpoint {
    EndpointConfig::new(secret.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap()
}

/// A device's voice link side as its account's protocol server runs it: the
/// shared router takes voice connections, and one task answers each inbound
/// link in a task of its own, as the application's does.
struct Responder {
    router: Router,
    capacity: VoiceLinkCapacity,
    /// Handshakes being answered now.
    answering: Arc<AtomicUsize>,
    /// Links whose handshake succeeded.
    opened: mpsc::UnboundedReceiver<VoiceLink>,
}

impl Responder {
    /// Serves on a loopback endpoint of `secret`, knowing `members`.
    async fn start(secret: u8, members: &[iroh::EndpointId]) -> Self {
        let endpoint = local_endpoint(&SecretKey::from_bytes(&[secret; 32])).await;
        let known = KnownPeerEndpoints::default();
        known.replace(KnownPeerGroup::Spaces, members.iter().copied());
        let capacity = VoiceLinkCapacity::new();
        let (handler, incoming) = voice_handler(&capacity);
        let router = HubRouterBuilder::new(endpoint)
            .with_known_peers(known)
            .accept_voice_link(handler)
            .unwrap()
            .spawn()
            .unwrap();
        let answering = Arc::new(AtomicUsize::new(0));
        let (links, opened) = mpsc::unbounded_channel();
        tokio::spawn(drain(
            incoming,
            capacity.clone(),
            Arc::clone(&answering),
            links,
        ));
        Self {
            router,
            capacity,
            answering,
            opened,
        }
    }

    fn answering(&self) -> usize {
        self.answering.load(Ordering::Acquire)
    }
}

async fn drain(
    mut incoming: Incoming,
    capacity: VoiceLinkCapacity,
    answering: Arc<AtomicUsize>,
    links: mpsc::UnboundedSender<VoiceLink>,
) {
    let authority = Arc::new(Participant(participant(20, 0x32)));
    let mut tasks = JoinSet::new();
    loop {
        tokio::select! {
            inbound = incoming.recv() => {
                let Some(inbound) = inbound else { return };
                answering.fetch_add(1, Ordering::AcqRel);
                let (capacity, answering, links, authority) = (
                    capacity.clone(),
                    Arc::clone(&answering),
                    links.clone(),
                    Arc::clone(&authority),
                );
                tasks.spawn(async move {
                    let answered = answer(inbound, &capacity, &authority).await;
                    answering.fetch_sub(1, Ordering::AcqRel);
                    if let Ok(link) = answered {
                        let _ = links.send(link);
                    }
                });
            }
            Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
        }
    }
}

/// Opens a connection on the voice link ALPN that opens its stream and
/// sends one byte of its hello, then nothing; `None` when it is refused.
async fn stalled_connection(
    from: &IrohEndpoint,
    to: iroh::EndpointAddr,
) -> Option<(Connection, iroh::endpoint::SendStream)> {
    let connection = from.connect(to, VOICE_LINK_ALPN).await.ok()?;
    let (mut send, _recv) = connection.open_bi().await.ok()?;
    send.write_all(&[0]).await.ok()?;
    Some((connection, send))
}

/// The close code of a connection the responder closed.
fn close_code(error: &ConnectionError) -> Option<u64> {
    match error {
        ConnectionError::ApplicationClosed(close) => Some(close.error_code.into_inner()),
        _ => None,
    }
}

/// BE-01: eighty stranger connections that open their stream and stall
/// cost the responder at most its stranger budget of handshakes, hold none
/// of its link places, and are all closed by the stranger's deadline, while
/// a Space member still links and its audio arrives.
#[tokio::test]
async fn a_flood_of_stalled_voice_connections_stays_bounded_and_a_member_still_links() {
    let member_key = SecretKey::from_bytes(&[0x75; 32]);
    let mut responder = Responder::start(0x74, &[member_key.public()]).await;
    let server = responder.router.endpoint().addr();

    let mut strangers = Vec::new();
    let mut stalled = Vec::new();
    let mut connections = Vec::new();
    for seed in 0..4_u8 {
        let stranger = local_endpoint(&SecretKey::from_bytes(&[0x80 + seed; 32])).await;
        for _ in 0..20 {
            if let Some((connection, send)) = stalled_connection(&stranger, server.clone()).await {
                connections.push(connection);
                stalled.push(send);
            }
        }
        strangers.push(stranger);
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        responder.answering() <= MAX_STRANGER_HANDSHAKES,
        "{} stranger handshakes are answered at once",
        responder.answering()
    );
    assert_eq!(responder.capacity.held(), 0, "strangers hold link places");

    let member = local_endpoint(&member_key).await;
    let alice = Participant(participant(10, 0x31));
    let alice_link = timeout(
        Duration::from_secs(10),
        dial_voice_link(
            &IrohVoiceLinkDialer::new(member.clone()),
            server.clone(),
            &VoiceLinkCapacity::new(),
            &alice.0,
            &alice,
        ),
    )
    .await
    .expect("the member's dial ends")
    .expect("the member links through the flood");
    let bob_link = timeout(Duration::from_secs(5), responder.opened.recv())
        .await
        .unwrap()
        .unwrap();
    let frame = EncryptedMediaDatagram {
        session_id: alice_link.media_session_id(),
        receiver_device_id: alice_link.peer_hello().device_id,
        key_epoch: 1,
        sequence: 1,
        codec: AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS,
        ciphertext: vec![0x5a; 160],
    };
    alice_link.send_media(&frame).unwrap();
    assert_eq!(
        timeout(Duration::from_secs(5), bob_link.recv_media())
            .await
            .unwrap()
            .unwrap(),
        frame
    );

    for connection in &connections {
        timeout(
            STRANGER_DEADLINE + Duration::from_secs(3),
            connection.closed(),
        )
        .await
        .expect("a stalled stranger outlived its deadline");
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(responder.answering(), 0);
    assert_eq!(
        responder.capacity.held(),
        1,
        "only the member's link stands"
    );

    drop((alice_link, bob_link, stalled));
    for endpoint in strangers.into_iter().chain([member]) {
        endpoint.close().await;
    }
    responder.router.shutdown().await.unwrap();
}

/// BE-01: a stranger that opens its stream and stalls inside its hello holds
/// no link place while the responder waits, and its connection is closed
/// `TIMEOUT` at the stranger's deadline.
#[tokio::test]
async fn a_voice_connection_stalled_inside_its_hello_is_closed_at_its_deadline() {
    let responder = Responder::start(0x76, &[]).await;
    let stranger = local_endpoint(&SecretKey::from_bytes(&[0x77; 32])).await;
    let (connection, _send) = stalled_connection(&stranger, responder.router.endpoint().addr())
        .await
        .expect("one stranger is admitted");
    let started = std::time::Instant::now();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(responder.answering(), 1);
    assert_eq!(
        responder.capacity.held(),
        0,
        "an unauthenticated peer holds a link place"
    );
    let closed = timeout(
        STRANGER_DEADLINE + Duration::from_secs(2),
        connection.closed(),
    )
    .await
    .expect("the stalled connection outlived its deadline");
    assert!(started.elapsed() >= STRANGER_DEADLINE - Duration::from_secs(1));
    assert_eq!(
        close_code(&closed),
        Some(u64::from(VoiceLinkCloseReason::TIMEOUT.code()))
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(responder.answering(), 0);
    stranger.close().await;
    responder.router.shutdown().await.unwrap();
}

/// BE-01: a connection the router queued for the voice links' drain is
/// closed as soon as nobody drains them any more, instead of waiting there
/// for as long as its peer keeps it alive.
#[tokio::test]
async fn dropping_the_voice_link_receiver_closes_every_queued_connection() {
    let member_key = SecretKey::from_bytes(&[0x79; 32]);
    let endpoint = local_endpoint(&SecretKey::from_bytes(&[0x78; 32])).await;
    let known = KnownPeerEndpoints::default();
    known.replace(KnownPeerGroup::Spaces, [member_key.public()]);
    let capacity = VoiceLinkCapacity::new();
    let (handler, incoming) = voice_handler(&capacity);
    let router = HubRouterBuilder::new(endpoint)
        .with_known_peers(known)
        .accept_voice_link(handler)
        .unwrap()
        .spawn()
        .unwrap();
    let member = local_endpoint(&member_key).await;
    let connection = member
        .connect(router.endpoint().addr(), VOICE_LINK_ALPN)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(incoming.len(), 1, "the router queued the connection");

    drop(incoming);
    timeout(Duration::from_secs(2), connection.closed())
        .await
        .expect("the queued connection stayed open with nobody to answer it");
    member.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn the_voice_link_protocol_registers_once_per_router() {
    let endpoint = EndpointConfig::new(SecretKey::from_bytes(&[0x73; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let capacity = VoiceLinkCapacity::new();
    let (first, _first_links) = IrohVoiceLinkAcceptHandler::channel(capacity.clone());
    let (second, _second_links) = IrohVoiceLinkAcceptHandler::channel(capacity);
    let error = HubRouterBuilder::new(endpoint.clone())
        .accept_voice_link(first)
        .unwrap()
        .accept_voice_link(second)
        .unwrap_err();
    assert_eq!(error, HubRouterBuildError::DuplicateVoiceLinkProtocol);
    endpoint.close().await;
}
