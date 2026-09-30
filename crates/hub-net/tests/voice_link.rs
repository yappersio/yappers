use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use hub_core::{
    audio_media::EncryptedMediaDatagram,
    ids::{AccountId, ManifestId, RoomChannelId, RoomId},
    video_media::{EncryptedVideoFrame, VideoFrameFlags, VideoFrameHeader},
    voice_link::{VoiceLinkCloseReason, VoiceLinkHello, VoiceLinkRole, VoiceLinkTranscript},
    voice_state::VoiceJoinId,
    wire::AudioCodecProfile,
};
use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource};
use hub_net::{
    AuthenticatedTransportPeer, EndpointConfig, EndpointMode, HubRouterBuildError,
    HubRouterBuilder, HubTransportPath,
    voice_link::{
        IrohVoiceLinkAcceptHandler, IrohVoiceLinkDialer, VoiceLinkAuthority, VoiceLinkCapacity,
        VoiceLinkParticipant, accept_voice_link, dial_voice_link, read_video_frame,
        write_video_frame,
    },
};
use iroh::SecretKey;
use tokio::time::timeout;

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
    let (handler, mut incoming) = IrohVoiceLinkAcceptHandler::channel();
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
    let bob_capacity = VoiceLinkCapacity::new();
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
                accept_voice_link(transport, &bob_capacity, &bob).await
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

#[tokio::test]
async fn the_voice_link_protocol_registers_once_per_router() {
    let endpoint = EndpointConfig::new(SecretKey::from_bytes(&[0x73; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let (first, _first_links) = IrohVoiceLinkAcceptHandler::channel();
    let (second, _second_links) = IrohVoiceLinkAcceptHandler::channel();
    let error = HubRouterBuilder::new(endpoint.clone())
        .accept_voice_link(first)
        .unwrap()
        .accept_voice_link(second)
        .unwrap_err();
    assert_eq!(error, HubRouterBuildError::DuplicateVoiceLinkProtocol);
    endpoint.close().await;
}
