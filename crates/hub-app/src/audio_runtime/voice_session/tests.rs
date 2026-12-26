//! What a voice session does with the media settings: a person's volume
//! reaches the links their account holds, the moment a link comes up and
//! whenever the volume changes. Legacy volume tests use engine links with no
//! transport. The fairness scenario uses real encrypted MemoryVoiceNetwork
//! links and the actor with a virtual scheduler clock, not wall-clock latency.

use hub_audio::{FRAME_SAMPLES_PER_CHANNEL, PeerVolume, VoiceSender};
use tokio_util::sync::CancellationToken;

use super::*;

/// Predefined participants are the authority seam here. The real exporter proof,
/// media grants/AEAD, signed bundles and VoiceSession actor are exercised below;
/// this fixture does not claim to test the application's membership fold.
#[derive(Clone)]
struct FairnessAuthority {
    local: hub_net::voice_link::VoiceLinkParticipant,
    peer: hub_net::voice_link::VoiceLinkParticipant,
    peer_endpoint: hub_core::ids::IrohEndpointId,
}
impl FairnessAuthority {
    fn matches(&self, hello: &hub_core::voice_link::VoiceLinkHello) -> bool {
        hello.room_id == self.peer.room_id
            && hello.channel_id == self.peer.channel_id
            && hello.account_id == self.peer.account_id
            && hello.device_id == self.peer.device.device_id()
            && hello.device_generation == self.peer.device.generation()
            && hello.join_id == self.peer.join_id
            && hello.manifest_id == self.peer.manifest_id
            && hello.device_signing_public_key == self.peer.device.signing_key().public_key()
    }
}
impl hub_net::voice_link::VoiceLinkAuthority for FairnessAuthority {
    fn now_ms(&self) -> u64 {
        runtime_time_ms().unwrap()
    }
    async fn local_participant(
        &self,
        hello: &hub_core::voice_link::VoiceLinkHello,
    ) -> Result<hub_net::voice_link::VoiceLinkParticipant, hub_core::voice_link::VoiceLinkCloseReason>
    {
        if self.matches(hello) {
            Ok(self.local.clone())
        } else {
            Err(hub_core::voice_link::VoiceLinkCloseReason::UNAUTHORIZED)
        }
    }
    async fn admit_peer(
        &self,
        peer: hub_net::AuthenticatedTransportPeer,
        transcript: &hub_core::voice_link::VoiceLinkTranscript,
        role: hub_core::voice_link::VoiceLinkRole,
    ) -> Result<(), hub_core::voice_link::VoiceLinkCloseReason> {
        let hello = if role == hub_core::voice_link::VoiceLinkRole::INITIATOR {
            &transcript.responder
        } else {
            &transcript.initiator
        };
        if peer.endpoint_id() == self.peer_endpoint && self.matches(hello) {
            Ok(())
        } else {
            Err(hub_core::voice_link::VoiceLinkCloseReason::UNAUTHORIZED)
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_skipped_frame_is_reported_as_send_pressure_once() {
    use hub_core::ids::{ManifestId, RoomChannelId, RoomId};
    use hub_crypto::{DeviceKeyBundle, IrohEndpointSecret, OsEntropy};
    use hub_net::voice_link::{
        MemoryVoiceNetwork, VoiceLinkCapacity, VoiceLinkParticipant, accept_voice_link,
        dial_voice_link,
    };
    use std::sync::atomic::AtomicBool;

    let room = RoomId::from_bytes([41; 32]);
    let channel = RoomChannelId::from_bytes([42; 32]);
    let participant = |marker: u8| VoiceLinkParticipant {
        room_id: room,
        channel_id: channel,
        account_id: account(marker),
        manifest_id: ManifestId::from_bytes([marker; 32]),
        join_id: VoiceJoinId::from_bytes([marker; 16]),
        device: Arc::new(DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap()),
    };
    let local = participant(1);
    let remote = participant(2);
    let endpoints: Vec<_> = (1..=2u8)
        .map(|marker| IrohEndpointSecret::from_bytes([marker; 32]).endpoint_id())
        .collect();
    let network = MemoryVoiceNetwork::new();
    let incoming = network.listen(endpoints[0]);
    let capacity = VoiceLinkCapacity::new();
    let remote_capacity = VoiceLinkCapacity::new();
    let dialer = network.dialer(endpoints[1]);
    let local_authority = FairnessAuthority {
        local: local.clone(),
        peer: remote.clone(),
        peer_endpoint: endpoints[1],
    };
    let remote_authority = FairnessAuthority {
        local: remote.clone(),
        peer: local.clone(),
        peer_endpoint: endpoints[0],
    };
    let (dialed, accepted) = tokio::join!(
        dial_voice_link(
            dialer.as_ref(),
            hub_net::endpoint_addr_from_id(endpoints[0]).unwrap(),
            &remote_capacity,
            &remote,
            &remote_authority,
        ),
        async {
            let inbound = capacity
                .admit_inbound(
                    incoming.accept().await.unwrap(),
                    hub_net::PeerStanding::Account,
                )
                .unwrap();
            accept_voice_link(inbound, &local_authority).await
        }
    );
    let _remote_link = Arc::new(dialed.unwrap());
    let (forward_inbox, _forward_receiver) = super::super::forward_control::forward_control_inbox();
    let (ended, _) = mpsc::unbounded_channel();
    let (events, _events) = mpsc::channel(8);
    let mut space = SpaceLink::start(
        SpaceLinkSetup {
            link: Arc::new(accepted.unwrap()),
            local_device: Arc::clone(&local.device),
            peer_encryption_public_key: remote.device.encryption_key().public_key(),
            peer_heard: Arc::new(AtomicBool::new(true)),
            ended,
            stream_inbox: None,
            forward_inbox,
        },
        local.device.device_id(),
        VoiceLinkId::new(1),
        events,
    )
    .unwrap();

    let binding = space.binding();
    let frame = |sequence| MediaDatagram {
        binding,
        flags: 0,
        sequence,
        capture_timestamp_us: 1,
        payload: vec![1; 40],
    };
    network.set_queued_datagram_bytes(endpoints[0], endpoints[1], 6 * 1024);
    space
        .send_media(&frame(1), runtime_time_ms().unwrap())
        .unwrap();
    assert_eq!(space.take_send_pressure(), 1);
    assert_eq!(space.take_send_pressure(), 0);
    assert_eq!(space.sent_frames(), 0);

    network.set_queued_datagram_bytes(endpoints[0], endpoints[1], 0);
    space
        .send_media(&frame(2), runtime_time_ms().unwrap())
        .unwrap();
    assert_eq!(space.take_send_pressure(), 0);
    assert_eq!(space.sent_frames(), 1);
}

/// Review M1 (and `spawn_voice_session`): a session on its own audio thread that ends closes
/// each Space link `DONE` on the app's runtime, which outlives the session's own runtime, and
/// its report names every link it held.
#[tokio::test]
async fn a_spawned_session_that_ends_closes_its_space_links_done() {
    use super::super::live_audio_media_channel;
    use hub_core::ids::{ManifestId, RoomChannelId, RoomId};
    use hub_crypto::{DeviceKeyBundle, IrohEndpointSecret, OsEntropy};
    use hub_net::voice_link::{
        MemoryVoiceNetwork, VoiceLinkCapacity, VoiceLinkParticipant, accept_voice_link,
        dial_voice_link,
    };
    use std::sync::atomic::AtomicBool;

    let room = RoomId::from_bytes([61; 32]);
    let channel = RoomChannelId::from_bytes([62; 32]);
    let participant = |marker: u8| VoiceLinkParticipant {
        room_id: room,
        channel_id: channel,
        account_id: account(marker),
        manifest_id: ManifestId::from_bytes([marker; 32]),
        join_id: VoiceJoinId::from_bytes([marker; 16]),
        device: Arc::new(DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap()),
    };
    let local = participant(1);
    let remote = participant(2);
    let endpoints: Vec<_> = (1..=2u8)
        .map(|marker| IrohEndpointSecret::from_bytes([marker; 32]).endpoint_id())
        .collect();
    let network = MemoryVoiceNetwork::new();
    let incoming = network.listen(endpoints[0]);
    let capacity = VoiceLinkCapacity::new();
    let remote_capacity = VoiceLinkCapacity::new();
    let dialer = network.dialer(endpoints[1]);
    let local_authority = FairnessAuthority {
        local: local.clone(),
        peer: remote.clone(),
        peer_endpoint: endpoints[1],
    };
    let remote_authority = FairnessAuthority {
        local: remote.clone(),
        peer: local.clone(),
        peer_endpoint: endpoints[0],
    };
    let (dialed, accepted) = tokio::join!(
        dial_voice_link(
            dialer.as_ref(),
            hub_net::endpoint_addr_from_id(endpoints[0]).unwrap(),
            &remote_capacity,
            &remote,
            &remote_authority,
        ),
        async {
            let inbound = capacity
                .admit_inbound(
                    incoming.accept().await.unwrap(),
                    hub_net::PeerStanding::Account,
                )
                .unwrap();
            accept_voice_link(inbound, &local_authority).await
        }
    );
    let remote_link = dialed.unwrap();
    // Fresh isolated evidence profile, retained after the test; never a user's profile.
    let data = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/evidence/neteq-m1")
        .join(format!(
            "session-end-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    std::fs::create_dir_all(&data).unwrap();
    let app = HubApp::open(Some(&data)).unwrap();
    let (handle, media) = live_audio_media_channel();
    let (mut session, links) = start_voice_session(
        &app,
        local.device.device_id(),
        media,
        test_soundboard(Arc::clone(&local.device)),
    )
    .unwrap();
    let (forward_inbox, _forward_receiver) = super::super::forward_control::forward_control_inbox();
    let (ended, mut ended_links) = mpsc::unbounded_channel();
    let link = session
        .core
        .add_space_link(SpaceLinkSetup {
            link: Arc::new(accepted.unwrap()),
            local_device: Arc::clone(&local.device),
            peer_encryption_public_key: remote.device.encryption_key().public_key(),
            peer_heard: Arc::new(AtomicBool::new(true)),
            ended,
            stream_inbox: None,
            forward_inbox,
        })
        .unwrap();
    let running = super::spawn_voice_session_thread(session);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!running.is_finished(), "the session runs until stopped");

    handle.stop();
    let report = tokio::time::timeout(Duration::from_secs(5), running)
        .await
        .expect("a stopped session ends")
        .unwrap()
        .unwrap();
    assert_eq!(report.links.len(), 1);
    assert_eq!(report.links[0].0, link);
    assert_eq!(
        report.links[0].1.as_ref().unwrap().end,
        LiveAudioSessionEnd::LocalStop
    );
    assert_eq!(ended_links.recv().await.map(|ended| ended.link), Some(link));
    drop(links);
    let closed = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match remote_link.recv_control().await {
                Ok(_) => continue,
                Err(error) => break error,
            }
        }
    })
    .await
    .expect("the peer sees the link close");
    assert!(
        matches!(
            closed,
            hub_net::voice_link::VoiceLinkError::ClosedByPeer { reason, .. }
                if reason == hub_core::voice_link::VoiceLinkCloseReason::DONE
        ),
        "the link closed DONE, not {closed}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_soundboard_control_flood_closes_only_the_space_link() {
    use hub_core::{
        ids::{ManifestId, RoomChannelId, RoomId},
        soundboard::{
            SoundPackRef, SoundRef, SoundboardPlay, SoundboardPlayUnsigned, SoundboardRunId,
            SoundboardScope,
        },
        wire::{Ed25519Signature, WireVersion},
    };
    use hub_crypto::{DeviceKeyBundle, IrohEndpointSecret, OsEntropy};
    use hub_net::voice_link::{
        MemoryVoiceNetwork, VoiceLinkCapacity, VoiceLinkParticipant, accept_voice_link,
        dial_voice_link,
    };
    use std::sync::atomic::AtomicBool;

    let room = RoomId::from_bytes([51; 32]);
    let channel = RoomChannelId::from_bytes([52; 32]);
    let participant = |marker: u8| VoiceLinkParticipant {
        room_id: room,
        channel_id: channel,
        account_id: account(marker),
        manifest_id: ManifestId::from_bytes([marker; 32]),
        join_id: VoiceJoinId::from_bytes([marker; 16]),
        device: Arc::new(DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap()),
    };
    let local = participant(1);
    let remote = participant(2);
    let endpoints: Vec<_> = (1..=2u8)
        .map(|marker| IrohEndpointSecret::from_bytes([marker; 32]).endpoint_id())
        .collect();
    let network = MemoryVoiceNetwork::new();
    let incoming = network.listen(endpoints[0]);
    let capacity = VoiceLinkCapacity::new();
    let remote_capacity = VoiceLinkCapacity::new();
    let dialer = network.dialer(endpoints[1]);
    let local_authority = FairnessAuthority {
        local: local.clone(),
        peer: remote.clone(),
        peer_endpoint: endpoints[1],
    };
    let remote_authority = FairnessAuthority {
        local: remote.clone(),
        peer: local.clone(),
        peer_endpoint: endpoints[0],
    };
    let (dialed, accepted) = tokio::join!(
        dial_voice_link(
            dialer.as_ref(),
            hub_net::endpoint_addr_from_id(endpoints[0]).unwrap(),
            &remote_capacity,
            &remote,
            &remote_authority,
        ),
        async {
            let inbound = capacity
                .admit_inbound(
                    incoming.accept().await.unwrap(),
                    hub_net::PeerStanding::Account,
                )
                .unwrap();
            accept_voice_link(inbound, &local_authority).await
        }
    );
    let remote_link = Arc::new(dialed.unwrap());
    let (forward_inbox, _forward_receiver) = super::super::forward_control::forward_control_inbox();
    let (ended, _ended) = mpsc::unbounded_channel();
    // The session takes each admitted play off the reader, as it would.
    let (events, mut taken) = mpsc::channel(8);
    let session = tokio::spawn(async move { while taken.recv().await.is_some() {} });
    let space = SpaceLink::start(
        SpaceLinkSetup {
            link: Arc::new(accepted.unwrap()),
            local_device: Arc::clone(&local.device),
            peer_encryption_public_key: remote.device.encryption_key().public_key(),
            peer_heard: Arc::new(AtomicBool::new(true)),
            ended,
            stream_inbox: None,
            forward_inbox,
        },
        local.device.device_id(),
        VoiceLinkId::new(1),
        events,
    )
    .unwrap();

    let play = SoundboardPlay {
        version: WireVersion::new(),
        unsigned: SoundboardPlayUnsigned {
            version: WireVersion::new(),
            scope: SoundboardScope::space(room, channel),
            sender_account_id: remote.account_id,
            sender_device_id: remote.device.device_id(),
            sender_device_generation: remote.device.generation(),
            run_id: SoundboardRunId::from_bytes([9; 16]),
            sequence: 1,
            created_at_ms: 1_790_000_000_000,
            pack: SoundPackRef::DEFAULT,
            sound: SoundRef::default_pack(1),
            ext: Default::default(),
        },
        device_signature: Ed25519Signature::from_bytes([7; 64]),
    };
    for _ in 0..=crate::audio_runtime::STREAM_CONTROL_BURST {
        remote_link.send_soundboard(play.clone()).await.unwrap();
    }
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            match remote_link.recv_control().await {
                Ok(_) => continue,
                Err(hub_net::voice_link::VoiceLinkError::ClosedByPeer { reason, .. }) => {
                    assert_eq!(reason, hub_core::voice_link::VoiceLinkCloseReason::DONE);
                    break;
                }
                Err(error) => panic!("unexpected error {error}"),
            }
        }
    })
    .await
    .expect("a soundboard flood closes the link");
    drop(space);
    session.abort();
}

/// Each media key grant costs the voice session a signature check and a key
/// decapsulation, so grants share the link's stream-control budget: a flood of
/// them closes only that link.
#[tokio::test(start_paused = true)]
async fn a_media_key_grant_flood_closes_only_the_space_link() {
    use hub_core::ids::{ManifestId, RoomChannelId, RoomId};
    use hub_crypto::{DeviceKeyBundle, IrohEndpointSecret, OsEntropy};
    use hub_net::voice_link::{
        MemoryVoiceNetwork, VoiceLinkCapacity, VoiceLinkParticipant, accept_voice_link,
        dial_voice_link,
    };
    use std::sync::atomic::AtomicBool;

    let room = RoomId::from_bytes([61; 32]);
    let channel = RoomChannelId::from_bytes([62; 32]);
    let participant = |marker: u8| VoiceLinkParticipant {
        room_id: room,
        channel_id: channel,
        account_id: account(marker),
        manifest_id: ManifestId::from_bytes([marker; 32]),
        join_id: VoiceJoinId::from_bytes([marker; 16]),
        device: Arc::new(DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap()),
    };
    let local = participant(1);
    let remote = participant(2);
    let endpoints: Vec<_> = (1..=2u8)
        .map(|marker| IrohEndpointSecret::from_bytes([marker; 32]).endpoint_id())
        .collect();
    let network = MemoryVoiceNetwork::new();
    let incoming = network.listen(endpoints[0]);
    let capacity = VoiceLinkCapacity::new();
    let remote_capacity = VoiceLinkCapacity::new();
    let dialer = network.dialer(endpoints[1]);
    let local_authority = FairnessAuthority {
        local: local.clone(),
        peer: remote.clone(),
        peer_endpoint: endpoints[1],
    };
    let remote_authority = FairnessAuthority {
        local: remote.clone(),
        peer: local.clone(),
        peer_endpoint: endpoints[0],
    };
    let (dialed, accepted) = tokio::join!(
        dial_voice_link(
            dialer.as_ref(),
            hub_net::endpoint_addr_from_id(endpoints[0]).unwrap(),
            &remote_capacity,
            &remote,
            &remote_authority,
        ),
        async {
            let inbound = capacity
                .admit_inbound(
                    incoming.accept().await.unwrap(),
                    hub_net::PeerStanding::Account,
                )
                .unwrap();
            accept_voice_link(inbound, &local_authority).await
        }
    );
    let remote_link = Arc::new(dialed.unwrap());
    let (forward_inbox, _forward_receiver) = super::super::forward_control::forward_control_inbox();
    let (ended, _ended) = mpsc::unbounded_channel();
    // The session takes each admitted grant off the reader, as it would.
    let (events, mut taken) = mpsc::channel(8);
    let session = tokio::spawn(async move { while taken.recv().await.is_some() {} });
    let space = SpaceLink::start(
        SpaceLinkSetup {
            link: Arc::new(accepted.unwrap()),
            local_device: Arc::clone(&local.device),
            peer_encryption_public_key: remote.device.encryption_key().public_key(),
            peer_heard: Arc::new(AtomicBool::new(true)),
            ended,
            stream_inbox: None,
            forward_inbox,
        },
        local.device.device_id(),
        VoiceLinkId::new(1),
        events,
    )
    .unwrap();

    // The peer's genuine grant, replayed at the link again and again.
    let (_cipher, grant) = crate::audio_runtime::AudioMediaCipher::bootstrap_in(
        Arc::clone(&remote.device),
        remote.account_id,
        crate::audio_runtime::MediaPeer {
            account_id: local.account_id,
            device_id: local.device.device_id(),
            device_generation: local.device.generation(),
            signing_public_key: local.device.signing_key().public_key(),
            encryption_public_key: local.device.encryption_key().public_key(),
        },
        crate::audio_runtime::MediaScope {
            session_id: remote_link.media_session_id(),
            room_id: room,
            channel_id: channel,
            codec: hub_core::wire::AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS,
        },
        &mut OsEntropy,
        runtime_time_ms().unwrap(),
    )
    .unwrap();
    for _ in 0..=crate::audio_runtime::STREAM_CONTROL_BURST {
        remote_link
            .send_media_key_grant(grant.clone())
            .await
            .unwrap();
    }
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            match remote_link.recv_control().await {
                Ok(_) => continue,
                Err(hub_net::voice_link::VoiceLinkError::ClosedByPeer { reason, .. }) => {
                    assert_eq!(reason, hub_core::voice_link::VoiceLinkCloseReason::DONE);
                    break;
                }
                Err(error) => panic!("unexpected error {error}"),
            }
        }
    })
    .await
    .expect("a grant flood closes the link");
    drop(space);
    session.abort();
}

#[tokio::test(start_paused = true)]
async fn authenticated_media_and_command_flood_preserves_actual_playout_flush_remove_and_stop() {
    use super::super::{
        live_audio_media_channel,
        media_crypto::{AudioMediaCipher, MediaPeer, MediaScope},
        voice_engine::OwnFrame,
        voice_forwarding::plan::{Directed, LinkRole, LocalSpeech},
    };
    use hub_core::{
        ids::{ManifestId, RoomChannelId, RoomId},
        voice_bundle::{decode_voice_bundle, encode_voice_bundle},
        wire::AudioCodecProfile,
    };
    use hub_crypto::{
        DeviceKeyBundle, IrohEndpointSecret, OsEntropy, verify_voice_frame_signature,
    };
    use hub_net::voice_link::{
        MemoryVoiceNetwork, VoiceLinkCapacity, VoiceLinkControl, VoiceLinkParticipant,
        accept_voice_link, dial_voice_link,
    };
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    let room = RoomId::from_bytes([21; 32]);
    let channel = RoomChannelId::from_bytes([22; 32]);
    let participants: Vec<_> = (1..=3u8)
        .map(|marker| VoiceLinkParticipant {
            room_id: room,
            channel_id: channel,
            account_id: account(marker),
            manifest_id: ManifestId::from_bytes([marker; 32]),
            join_id: VoiceJoinId::from_bytes([marker; 16]),
            device: Arc::new(DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap()),
        })
        .collect();
    let endpoints: Vec<_> = (1..=3u8)
        .map(|marker| IrohEndpointSecret::from_bytes([marker; 32]).endpoint_id())
        .collect();
    let local = participants[0].clone();
    let speaker = participants[1].clone();
    let listener = participants[2].clone();
    let network = MemoryVoiceNetwork::new();
    let incoming = network.listen(endpoints[0]);
    let capacity = VoiceLinkCapacity::new();
    let mut pairs = Vec::new();
    for index in [1usize, 2] {
        let remote_capacity = VoiceLinkCapacity::new();
        let dialer = network.dialer(endpoints[index]);
        let local_authority = FairnessAuthority {
            local: local.clone(),
            peer: participants[index].clone(),
            peer_endpoint: endpoints[index],
        };
        let remote_authority = FairnessAuthority {
            local: participants[index].clone(),
            peer: local.clone(),
            peer_endpoint: endpoints[0],
        };
        let (dialed, accepted) = tokio::join!(
            dial_voice_link(
                dialer.as_ref(),
                hub_net::endpoint_addr_from_id(endpoints[0]).unwrap(),
                &remote_capacity,
                &participants[index],
                &remote_authority
            ),
            async {
                let inbound = capacity
                    .admit_inbound(
                        incoming.accept().await.unwrap(),
                        hub_net::PeerStanding::Account,
                    )
                    .unwrap();
                accept_voice_link(inbound, &local_authority).await
            }
        );
        pairs.push((Arc::new(accepted.unwrap()), Arc::new(dialed.unwrap())));
    }
    // Fresh isolated evidence profile, retained after the test; never a user's profile.
    let data = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/evidence/day-2026-10-07")
        .join(format!(
            "n11-media-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    std::fs::create_dir_all(&data).unwrap();
    let app = HubApp::open(Some(&data)).unwrap();
    let (handle, media) = live_audio_media_channel();
    let handle = Arc::new(handle);
    let (mut session, links) = start_voice_session(
        &app,
        local.device.device_id(),
        media,
        test_soundboard(Arc::clone(&local.device)),
    )
    .unwrap();
    let events = session.core.event_sender.clone();
    let mut ids = Vec::new();
    let mut forward_receivers = Vec::new();
    for (index, (link, _)) in pairs.iter().enumerate() {
        let (forward_inbox, forward_receiver) =
            super::super::forward_control::forward_control_inbox();
        forward_receivers.push(forward_receiver);
        let (ended, _) = mpsc::unbounded_channel();
        ids.push(
            session
                .core
                .add_space_link(SpaceLinkSetup {
                    link: Arc::clone(link),
                    local_device: Arc::clone(&local.device),
                    peer_encryption_public_key: participants[index + 1]
                        .device
                        .encryption_key()
                        .public_key(),
                    peer_heard: Arc::new(AtomicBool::new(true)),
                    ended,
                    stream_inbox: None,
                    forward_inbox,
                })
                .unwrap(),
        );
    }
    let local_speech = LocalSpeech {
        device: Arc::clone(&local.device),
        speaker: VoiceSpeaker {
            account_id: local.account_id,
            device_id: local.device.device_id(),
        },
        room_id: room,
        channel_id: channel,
        join_id: local.join_id,
    };
    let speaker_id = VoiceSpeaker {
        account_id: speaker.account_id,
        device_id: speaker.device.device_id(),
    };
    let listener_id = VoiceSpeaker {
        account_id: listener.account_id,
        device_id: listener.device.device_id(),
    };
    let (forward_events, _) = mpsc::unbounded_channel();
    let plan_local = local_speech.clone();
    let plan_events = forward_events.clone();
    let plan_ids = ids.clone();
    let plan_speaker = speaker.clone();
    let plan_listener = listener.clone();
    let plan = move || ForwardingPlan {
        local: plan_local.clone(),
        forwarding: true,
        roles: BTreeMap::from([
            (plan_ids[0], LinkRole::Passive),
            (
                plan_ids[1],
                LinkRole::Listener {
                    speaker: listener_id,
                    deafened: false,
                },
            ),
        ]),
        directory: BTreeMap::from([
            (
                plan_speaker.join_id,
                Directed {
                    speaker: speaker_id,
                    signing_key: plan_speaker.device.signing_key().public_key(),
                    speaks: true,
                    heard: true,
                },
            ),
            (
                plan_listener.join_id,
                Directed {
                    speaker: listener_id,
                    signing_key: plan_listener.device.signing_key().public_key(),
                    speaks: false,
                    heard: true,
                },
            ),
        ]),
        events: plan_events.clone(),
    };
    session.core.set_forwarding(Some(plan()));
    let peer = MediaPeer {
        account_id: local.account_id,
        device_id: local.device.device_id(),
        device_generation: local.device.generation(),
        signing_public_key: local.device.signing_key().public_key(),
        encryption_public_key: local.device.encryption_key().public_key(),
    };
    let make_cipher = |participant: &VoiceLinkParticipant,
                       link: &Arc<hub_net::voice_link::VoiceLink>| {
        AudioMediaCipher::bootstrap_in(
            Arc::clone(&participant.device),
            participant.account_id,
            peer,
            MediaScope {
                session_id: link.media_session_id(),
                room_id: room,
                channel_id: channel,
                codec: AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS,
            },
            &mut OsEntropy,
            runtime_time_ms().unwrap(),
        )
        .unwrap()
    };
    let (mut speaker_cipher, speaker_grant) = make_cipher(&speaker, &pairs[0].1);
    pairs[0]
        .1
        .send_media_key_grant(speaker_grant)
        .await
        .unwrap();
    let (mut listener_cipher, listener_grant) = make_cipher(&listener, &pairs[1].1);
    pairs[1]
        .1
        .send_media_key_grant(listener_grant)
        .await
        .unwrap();
    let stop = CancellationToken::new();
    let output = Arc::new(Mutex::new(Vec::new()));
    let flushed = Arc::new(Mutex::new(Vec::new()));
    let consumer_handle = Arc::clone(&handle);
    let observed = Arc::clone(&output);
    let consumer = tokio::spawn(async move {
        while let Some(frame) = consumer_handle.next_playout().await {
            observed.lock().unwrap().push((
                Instant::now(),
                frame.sequence(),
                frame.pcm().iter().any(|sample| *sample != 0),
            ));
        }
    });
    let listener_link = Arc::clone(&pairs[1].1);
    let observe_flush = Arc::clone(&flushed);
    let stop_listener = stop.clone();
    let speaker_key = speaker.device.signing_key().public_key();
    let speaker_device = speaker.device.device_id();
    let observer = tokio::spawn(async move {
        loop {
            tokio::select! {
                ()=stop_listener.cancelled()=>break,
                control=listener_link.recv_control()=>match control {
                    Ok(VoiceLinkControl::MediaKeyGrant(grant))=>{
                        if let Some(reply)=listener_cipher.install_peer_grant(&grant,runtime_time_ms().unwrap(),&mut OsEntropy).unwrap()&& listener_link.send_media_key_grant(reply).await.is_err(){break;}
                    },Ok(_)=>{},Err(_)=>break,
                },
                media=listener_link.recv_media()=> {
                    let Ok(media)=media else{break;};
                    if let Ok(plain)=listener_cipher.open_frame(&media,runtime_time_ms().unwrap()) {
                        for entry in decode_voice_bundle(&plain).unwrap() {
                            verify_voice_frame_signature(speaker_key,&entry.origin(room,channel,speaker_device),entry.signature).unwrap();
                            observe_flush.lock().unwrap().push((Instant::now(),entry.sequence));
                        }
                    }
                }
            }
        }
    });
    let speaker_link = Arc::clone(&pairs[0].1);
    let control_link = Arc::clone(&speaker_link);
    let stop_control = stop.clone();
    let speaker_controls = tokio::spawn(async move {
        loop {
            tokio::select! {
                ()=stop_control.cancelled()=>break,
                control=control_link.recv_control()=>if control.is_err(){break;},
            }
        }
    });
    let signed_speech = LocalSpeech {
        device: Arc::clone(&speaker.device),
        speaker: speaker_id,
        room_id: room,
        channel_id: channel,
        join_id: speaker.join_id,
    };
    let (speech_events, _) = mpsc::unbounded_channel();
    let signer = ForwardingState::new(
        ForwardingPlan {
            local: signed_speech,
            forwarding: false,
            roles: BTreeMap::new(),
            directory: BTreeMap::new(),
            events: speech_events,
        },
        0,
    );
    let sent = Arc::new(AtomicU64::new(0));
    let sent_packets = Arc::clone(&sent);
    let stop_media = stop.clone();
    let flood = tokio::spawn(async move {
        let mut source = Remote::new(3);
        let mut sequence = 1;
        while !stop_media.is_cancelled() {
            let packet = source.frame(sequence);
            let entry = signer
                .sign_own(&OwnFrame {
                    sequence,
                    capture_timestamp_us: packet.capture_timestamp_us,
                    flags: packet.flags,
                    level: 20,
                    voiced: true,
                    payload: packet.payload,
                })
                .unwrap();
            let plain = encode_voice_bundle(&[entry]).unwrap();
            let envelope = speaker_cipher
                .seal_frame_as(
                    &plain,
                    AudioCodecProfile::VOICE_BUNDLE_OPUS_20MS,
                    runtime_time_ms().unwrap(),
                )
                .unwrap();
            if speaker_link.send_media(&envelope).is_err() {
                break;
            }
            sent_packets.fetch_add(1, Ordering::Relaxed);
            sequence += 1;
            tokio::task::yield_now().await;
        }
    });
    let stop_commands = stop.clone();
    let commands = links.commands.clone();
    let command_count = Arc::new(AtomicUsize::new(0));
    let generated_commands = Arc::clone(&command_count);
    let command_flood = tokio::spawn(async move {
        while !stop_commands.is_cancelled() {
            if commands
                .send(LinkCommand::Forwarding {
                    plan: Some(Box::new(plan())),
                })
                .await
                .is_err()
            {
                break;
            }
            generated_commands.fetch_add(1, Ordering::Relaxed);
            tokio::task::yield_now().await;
        }
    });
    // The actual transport reader fills the bounded actor queue before its
    // consumer starts. Sampling a running fast actor can miss every admission.
    // This is real encrypted ingress, not a synthetic LinkEvent injection.
    for _ in 0..600 {
        if events.capacity() == 0 {
            break;
        }
        tokio::time::advance(Duration::from_millis(1)).await;
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
    }
    assert_eq!(
        events.capacity(),
        0,
        "real reader must fill the bounded actor queue within 600ms"
    );
    let mut least_capacity = events.capacity();
    let started = Instant::now();
    // The session's future holds NetEq, which is Send but not Sync: the app runs it on its
    // own thread (`spawn_voice_session`); here it runs on this test's paused clock.
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async move {
    let actor = tokio::task::spawn_local(session.run());
    for _ in 0..600 {
        tokio::time::advance(Duration::from_millis(1)).await;
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
        least_capacity = least_capacity.min(events.capacity());
    }
    assert!(sent.load(Ordering::Relaxed) > u64::try_from(LINK_EVENT_CAPACITY).unwrap());
    assert!(command_count.load(Ordering::Relaxed) > LINK_COMMAND_CAPACITY);
    assert!(
        least_capacity < LINK_EVENT_CAPACITY,
        "real encrypted ingress reached the actor queue"
    );
    let played = output.lock().unwrap().clone();
    let bundles = flushed.lock().unwrap().clone();
    assert!(
        played.len() >= 20,
        "silent local capture still receives real remote playout during flood"
    );
    assert!(
        played.iter().any(|(_, _, nonzero)| *nonzero),
        "the mixer played decoded remote media"
    );
    assert!(
        bundles.len() >= 20,
        "actual encrypted, signed forwarding bundles flushed during flood"
    );
    let service_bound = Duration::from_millis(u64::from(hub_audio::FRAME_DURATION_MS) * 2);
    for window in played.windows(2) {
        assert!(
            window[1].0.duration_since(window[0].0) <= service_bound,
            "actual playout consumer gap exceeded two frame ticks"
        );
        assert_eq!(window[1].1, window[0].1 + 1);
    }
    for window in bundles.windows(2) {
        assert!(
            window[1].0.duration_since(window[0].0) <= service_bound,
            "real nonempty bundle flush was starved"
        );
        assert!(window[1].1 > window[0].1);
    }
    assert!(
        played[0].0.duration_since(started) < Duration::from_millis(200),
        "playout began while traffic remained continuously active"
    );
    let remove_links = links.clone();
    let removed = ids[0];
    let removal = tokio::spawn(async move { remove_links.remove(removed).await });
    for _ in 0..100 {
        if removal.is_finished() {
            break;
        }
        tokio::time::advance(Duration::from_millis(1)).await;
        tokio::task::yield_now().await;
    }
    assert!(
        removal.is_finished(),
        "authority-owner removal command remains serviceable under ready network/command lanes"
    );
    removal.await.unwrap().unwrap();
    handle.stop();
    for _ in 0..100 {
        if actor.is_finished() {
            break;
        }
        tokio::time::advance(Duration::from_millis(1)).await;
        tokio::task::yield_now().await;
    }
    assert!(
        actor.is_finished(),
        "dedicated stop retains terminal priority under flood"
    );
    actor.await.unwrap().unwrap();
    stop.cancel();
    for task in [consumer, observer, speaker_controls, flood, command_flood] {
        task.await.unwrap();
    }
        })
        .await;
}

const EPOCH: u32 = 7;
const START_US: u64 = 1_000_000;
const FRAME_US: u64 = 20_000;

fn binding(marker: u8) -> MediaBinding {
    MediaBinding {
        session_id: [marker; 16],
        transport_epoch: EPOCH,
    }
}

pub(super) fn account(marker: u8) -> AccountId {
    AccountId::from_bytes([marker; 32])
}

fn muted() -> PeerVolume {
    PeerVolume {
        gain_percent: 100,
        muted: true,
    }
}

/// A steady tone on a multiple of 50 Hz, a whole number of cycles in a frame.
pub(super) fn tone(frequency_hz: u32) -> Vec<i16> {
    (0..FRAME_SAMPLES_PER_CHANNEL)
        .map(|sample| {
            let phase = std::f32::consts::TAU * frequency_hz as f32 * sample as f32 / 48_000.0;
            (phase.sin() * 8_000.0) as i16
        })
        .collect()
}

pub(super) fn tone_amplitude(pcm: &[i16], frequency_hz: u32) -> f64 {
    let (mut real, mut imaginary) = (0.0_f64, 0.0_f64);
    for (index, sample) in pcm.iter().enumerate() {
        let phase = std::f64::consts::TAU * f64::from(frequency_hz) * index as f64 / 48_000.0;
        real += f64::from(*sample) * phase.cos();
        imaginary -= f64::from(*sample) * phase.sin();
    }
    2.0 * real.hypot(imaginary) / pcm.len() as f64
}

/// The sender at the far end of one link, speaking a steady tone.
pub(super) struct Remote {
    sender: VoiceSender,
    binding: MediaBinding,
    marker: u8,
    speech: Vec<i16>,
}

impl Remote {
    fn new(marker: u8) -> Self {
        let plain = VoiceProcessingConfig {
            echo_cancellation: false,
            noise_suppression: None,
            ai_noise_suppression: false,
            automatic_gain_control: false,
            high_pass_filter: false,
        };
        let mut sender = VoiceSender::new(plain, VoiceBitrate::default()).unwrap();
        sender.add_link(VoiceLinkId::new(0), EPOCH).unwrap();
        Self {
            sender,
            binding: binding(marker),
            marker,
            // A third of `tone`'s level: each receiver's AGC adds 6 dB of makeup, and three
            // speakers must still mix under the limiter for volumes to scale linearly.
            speech: tone(u32::from(marker) * 50 + 300)
                .into_iter()
                .map(|sample| sample / 3)
                .collect(),
        }
    }

    fn frequency_hz(&self) -> u32 {
        u32::from(self.marker) * 50 + 300
    }

    fn frame(&mut self, tick: u64) -> MediaDatagram {
        let frame = self
            .sender
            .encode(&self.speech, START_US + tick * FRAME_US, false)
            .unwrap()
            .expect("a tone is never left to DTX");
        frame.datagram(frame.recipients[0], self.binding)
    }
}

/// A soundboard for a test session of `device`: a DIRECT call's, reading no
/// Space, with no clip.
fn test_soundboard(device: Arc<hub_crypto::DeviceKeyBundle>) -> SoundboardSetup {
    SoundboardSetup::direct(
        hub_core::ids::AudioSessionId::from_bytes([9; 16]),
        hub_core::soundboard::SoundboardRunId::from_bytes([9; 16]),
        account(1),
        device,
        Arc::default(),
    )
}

/// A session core over `settings` with no link yet.
fn core(settings: VoiceMediaSettings) -> SessionCore {
    let device =
        Arc::new(hub_crypto::DeviceKeyBundle::generate(1, &mut hub_crypto::OsEntropy).unwrap());
    let soundboard = Soundboard::new(
        test_soundboard(device),
        Arc::default(),
        broadcast::channel(1).0,
        1,
    );
    core_with(settings, soundboard)
}

/// A session core over `settings` playing `soundboard`, with no link yet.
pub(super) fn core_with(settings: VoiceMediaSettings, soundboard: Soundboard) -> SessionCore {
    let plain = VoiceProcessingConfig {
        echo_cancellation: false,
        noise_suppression: None,
        ai_noise_suppression: false,
        automatic_gain_control: false,
        high_pass_filter: false,
    };
    let (event_sender, _events) = mpsc::channel(1);
    SessionCore {
        engine: VoiceEngine::new(plain, VoiceBitrate::default()).unwrap(),
        bitrate: VoiceBitrate::default(),
        local_device: DeviceId::from_bytes([1; 32]),
        activity: Arc::new(VoiceActivity::default()),
        receive: Arc::new(Mutex::new(super::super::VoiceReceiveTotals::default())),
        settings,
        links: BTreeMap::new(),
        finished: Vec::new(),
        event_sender,
        next_link: 1,
        forwarding: None,
        started: tokio::time::Instant::now(),
        soundboard,
        main: test_runtime(),
    }
}

/// The app runtime a core takes its store work to: the calling test's, or one of its own
/// for a test that runs without one.
fn test_runtime() -> tokio::runtime::Handle {
    static RUNTIME: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    tokio::runtime::Handle::try_current().unwrap_or_else(|_| {
        RUNTIME
            .get_or_init(|| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("a test runtime")
            })
            .handle()
            .clone()
    })
}

/// Brings a link of `account`'s device `link` up in the core the way a
/// session does: in the engine, tied to its account, and at the account
/// volume.
pub(super) fn link_up(
    core: &mut SessionCore,
    link: u64,
    account_id: AccountId,
) -> (VoiceLinkId, Remote) {
    let marker = link as u8;
    let link = VoiceLinkId::new(link);
    let speaker = VoiceSpeaker {
        account_id,
        device_id: DeviceId::from_bytes([marker; 32]),
    };
    core.engine
        .add_link(link, VoiceLinkKind::Peer, binding(marker), speaker)
        .unwrap();
    let volume = core.settings.peer_volume(account_id);
    core.engine.set_account_volume(account_id, volume);
    (link, Remote::new(marker))
}

/// How loud each link tone is in the mix, summed over the frames from
/// `measured_from` of `ticks`, which feed the links their remotes speech.
fn heard(
    core: &mut SessionCore,
    remotes: &mut [(VoiceLinkId, Remote)],
    ticks: std::ops::Range<u64>,
    measured_from: u64,
) -> Vec<f64> {
    let mut amplitudes = vec![0.0; remotes.len()];
    for tick in ticks {
        for (link, remote) in remotes.iter_mut() {
            let frame = remote.frame(tick);
            core.engine
                .ingest(*link, frame, START_US + tick * FRAME_US)
                .unwrap();
        }
        if let Some(mix) = core
            .engine
            .playout(None, &[])
            .unwrap()
            .filter(|_| tick >= measured_from)
        {
            for (amplitude, (_, remote)) in amplitudes.iter_mut().zip(remotes.iter()) {
                *amplitude += tone_amplitude(&mix, remote.frequency_hz());
            }
        }
    }
    amplitudes
}

#[test]
fn a_volume_set_before_a_person_joins_applies_the_moment_their_link_comes_up() {
    let settings = VoiceMediaSettings::new(CancellationToken::new());
    settings.set_peer_volume(account(7), muted());
    let mut core = core(settings);

    let mut remotes = vec![
        link_up(&mut core, 1, account(7)),
        link_up(&mut core, 2, account(8)),
    ];
    let amplitudes = heard(&mut core, &mut remotes, 0..30, 10);
    assert!(
        amplitudes[1] > 10_000.0,
        "everyone else is: {}",
        amplitudes[1]
    );
    // Relative, as the engine's own volume test is: the codec leaves a trace
    // of the other tone in the muted one's band.
    assert!(
        amplitudes[0] < amplitudes[1] / 20.0,
        "the muted person is not heard: {}",
        amplitudes[0]
    );
}

#[test]
fn a_volume_changed_while_linked_reaches_every_link_of_that_person_and_no_other() {
    let settings = VoiceMediaSettings::new(CancellationToken::new());
    let mut core = core(settings.clone());
    // One person on two devices, and another on one.
    let mut remotes = vec![
        link_up(&mut core, 1, account(7)),
        link_up(&mut core, 2, account(7)),
        link_up(&mut core, 3, account(8)),
    ];
    let before = heard(&mut core, &mut remotes, 0..30, 10);
    assert!(before.iter().all(|amplitude| *amplitude > 10_000.0));

    settings.set_peer_volume(
        account(7),
        PeerVolume {
            gain_percent: 50,
            muted: false,
        },
    );
    core.apply_volumes();
    // The frame the change lands in ramps; the second measured is past it.
    let after = heard(&mut core, &mut remotes, 30..60, 40);
    for index in [0, 1] {
        assert!(
            (after[index] / before[index] - 0.5).abs() < 0.1,
            "both devices of the person play at half: {} against {}",
            after[index],
            before[index]
        );
    }
    assert!(
        (after[2] / before[2] - 1.0).abs() < 0.1,
        "the other person is untouched: {} against {}",
        after[2],
        before[2]
    );
}

/// Review N3: an unmute while a recheck runs waits for the recheck that follows it, not the
/// one that started before the unmute.
#[test]
fn an_unmute_waits_for_a_recheck_started_after_it() {
    let mut gate = UnmuteGate::default();
    assert!(!gate.holds());
    // Recheck 1 runs; the unmute asks for the one after it.
    gate.await_recheck(Some(2));
    gate.answered(1, true);
    assert!(
        gate.holds(),
        "the recheck from before the unmute releases nothing"
    );
    gate.answered(2, false);
    assert!(!gate.holds());

    // Started by the unmute itself: its own answer releases.
    gate.await_recheck(Some(3));
    gate.answered(3, false);
    assert!(!gate.holds());

    // The follow-up found nothing to recheck: nothing is left to wait on.
    gate.await_recheck(Some(5));
    gate.answered(4, false);
    assert!(!gate.holds());

    // Nothing to recheck at all.
    gate.await_recheck(None);
    assert!(!gate.holds());
}

/// Code review P5 #7: only a change that may move a DM call's authority wakes a recheck.
#[test]
fn authority_rechecks_wake_on_account_and_route_changes_only() {
    let change = |scope| crate::StateInvalidation {
        sequence: 1,
        account_id: hub_core::ids::AccountId::from_bytes([7; 32]),
        scopes: crate::BoundedInvalidationScopes::try_from_scopes([scope]).unwrap(),
    };
    assert!(moves_authority(&change(
        StateInvalidationScope::AccountProjection
    )));
    assert!(moves_authority(&change(
        StateInvalidationScope::NetworkRoutes
    )));
    assert!(!moves_authority(&change(StateInvalidationScope::Activity)));
    assert!(!moves_authority(&change(StateInvalidationScope::SpaceList)));
}

/// Code review pass 3 D3-02: a speaker heard through a forwarder that rejoins
/// under a new join plays its new join's frames, whose sequence starts over,
/// although the plan named no absence in between.
#[test]
fn a_forwarded_speaker_that_rejoins_plays_its_new_joins_frames() {
    use super::super::voice_forwarding::plan::{Directed, LinkRole, LocalSpeech};
    use hub_core::ids::{RoomChannelId, RoomId};
    use hub_crypto::{DeviceKeyBundle, OsEntropy};

    let mut core = core(VoiceMediaSettings::new(CancellationToken::new()));
    let (forwarder, _) = link_up(&mut core, 9, account(9));
    let device = Arc::new(DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap());
    let speaker = VoiceSpeaker {
        account_id: account(1),
        device_id: DeviceId::from_bytes([1; 32]),
    };
    let (events, _received) = mpsc::unbounded_channel();
    let plan = |join: u8| ForwardingPlan {
        local: LocalSpeech {
            device: Arc::clone(&device),
            speaker: VoiceSpeaker {
                account_id: account(2),
                device_id: device.device_id(),
            },
            room_id: RoomId::from_bytes([1; 32]),
            channel_id: RoomChannelId::from_bytes([2; 32]),
            join_id: VoiceJoinId::from_bytes([2; 16]),
        },
        forwarding: false,
        roles: BTreeMap::from([(forwarder, LinkRole::Forwarder { home: true })]),
        directory: BTreeMap::from([(
            VoiceJoinId::from_bytes([join; 16]),
            Directed {
                speaker,
                signing_key: device.signing_key().public_key(),
                speaks: true,
                heard: true,
            },
        )]),
        events: events.clone(),
    };
    let heard = |core: &mut SessionCore, remote: &mut Remote, ticks: std::ops::Range<u64>| {
        let measured_from = ticks.start + 10;
        let mut amplitude = 0.0;
        for tick in ticks {
            core.engine
                .ingest_forwarded(
                    forwarder,
                    speaker,
                    remote.frame(tick),
                    START_US + tick * FRAME_US,
                )
                .unwrap();
            if let Some(mix) = core
                .engine
                .playout(None, &[])
                .unwrap()
                .filter(|_| tick >= measured_from)
            {
                amplitude += tone_amplitude(&mix, remote.frequency_hz());
            }
        }
        amplitude
    };

    core.set_forwarding(Some(plan(0x11)));
    let first = heard(&mut core, &mut Remote::new(1), 0..40);
    assert!(first > 10_000.0, "the first join plays: {first}");
    // The speaker rejoined: a fresh sender, sequence 1 again, same forwarder.
    core.set_forwarding(Some(plan(0x12)));
    let again = heard(&mut core, &mut Remote::new(1), 40..80);
    assert!(again > 10_000.0, "the new join plays: {again}");
}

#[test]
fn a_muted_person_heard_through_a_forwarder_is_silent() {
    let settings = VoiceMediaSettings::new(CancellationToken::new());
    settings.set_peer_volume(account(7), muted());
    let mut core = core(settings);
    // The only link is the forwarder's (account 8); account 7 is heard through it.
    let (forwarder, _) = link_up(&mut core, 1, account(8));
    let mut far = Remote::new(2);
    let speaker = VoiceSpeaker {
        account_id: account(7),
        device_id: DeviceId::from_bytes([2; 32]),
    };
    let mut heard = 0.0;
    for tick in 0..30_u64 {
        core.engine
            .ingest_forwarded(
                forwarder,
                speaker,
                far.frame(tick),
                START_US + tick * FRAME_US,
            )
            .unwrap();
        if tick == 5 {
            core.apply_volumes();
        }
        if let Some(mix) = core
            .engine
            .playout(None, &[])
            .unwrap()
            .filter(|_| tick >= 10)
        {
            heard += tone_amplitude(&mix, far.frequency_hz());
        }
    }
    assert!(
        heard < 500.0,
        "a locally muted person must not play: {heard}"
    );
}

/// The call's log says how the echo canceller did, in one line of numbers, and leaves out what the
/// call never gave.
#[test]
fn the_echo_report_is_one_line_of_figures() {
    #[derive(Clone, Default)]
    struct Lines(Arc<Mutex<Vec<u8>>>);
    impl std::io::Write for Lines {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let lines = Lines::default();
    let writer = lines.clone();
    let dispatch = |level| {
        let writer = writer.clone();
        tracing::Dispatch::new(
            tracing_subscriber::fmt()
                .with_writer(move || writer.clone())
                .with_max_level(level)
                .with_ansi(false)
                .without_time()
                .finish(),
        )
    };
    // Two dispatches, so no other test's thread settles this line's interest for good.
    let _quiet = dispatch(tracing::Level::WARN);
    tracing::dispatcher::with_default(&dispatch(tracing::Level::INFO), || {
        log_echo_report(None);
        log_echo_report(Some(EchoReport {
            frames: 15_000,
            reference_percent: 62,
            system_percent: 98,
            missing_blocks: 3,
            dropped_blocks: 1,
            canceller: Some(hub_audio::EchoStats {
                return_loss_db: 8.04,
                enhancement_db: 17.26,
                delay_ms: 36,
            }),
            echo_in_dbfs: Some(-31.0),
            echo_out_dbfs: Some(-78.5),
            voice_gain_db: None,
        }));
    });
    let text = String::from_utf8(lines.0.lock().unwrap().clone()).unwrap();
    assert_eq!(text.lines().count(), 1, "{text}");
    for field in [
        "media: echo report",
        "reference_percent=62",
        "system_percent=98",
        "reference_missing=3",
        "reference_dropped=1",
        "erl_db=8.0",
        "erle_db=17.3",
        "delay_ms=36",
        "echo_in_dbfs=-31.0",
        "echo_out_dbfs=-78.5",
    ] {
        assert!(text.contains(field), "{field} in {text}");
    }
    assert!(!text.contains("voice_gain_db"), "{text}");
}
