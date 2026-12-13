use std::{sync::Arc, time::Duration};

use hub_core::{
    audio_media::{
        EncryptedMediaDatagram, MediaKeyGrantAad, MediaKeyGrantUnsigned, SignedMediaKeyGrant,
    },
    bounded::BoundedVec,
    codec::{OpaqueExtensions, decode_canonical_body, encode_canonical_body},
    ids::{
        AccountId, DeviceId, EncryptionKeyId, IrohEndpointId as CoreEndpointId, ManifestId,
        RoomChannelId, RoomId,
    },
    limits::{MEDIA_KEY_GRANT_LIFETIME_MS, STREAM_MAX_UNI_STREAMS, VOICE_LINK_FRAME_BYTES},
    message::MessageType,
    soundboard::{
        SoundPackRef, SoundRef, SoundboardPlay, SoundboardPlayUnsigned, SoundboardRunId,
        SoundboardScope,
    },
    video_media::{
        EncodingInfo, EncryptedVideoFrame, StreamControl, StreamInfo, StreamSubscribe,
        StreamSubscribeExtensions, TrackKind, VideoDecoders, VideoFrameError, VideoFrameFlags,
        VideoFrameHeader,
    },
    voice_link::{
        ForwardControl, ForwardDetachReason, ForwardRefusal, SignedVoiceLinkProof,
        VoiceLinkCloseReason, VoiceLinkFrame, VoiceLinkFrameKind, VoiceLinkHello, VoiceLinkReady,
        VoiceLinkReceiverReport, VoiceLinkRole, VoiceLinkTranscript,
    },
    voice_state::VoiceJoinId,
    wire::{
        AudioCodecProfile, ContentKeyCiphertext, Ed25519Signature, HpkeEncapsulation,
        VoiceLinkNonce, WireVersion,
    },
};
use hub_crypto::{
    DeviceKeyBundle, EntropyError, EntropySource, VOICE_LINK_EXPORTER_LABEL,
    VoiceLinkExporterSecret, sign_voice_link_proof, voice_link_exporter_context,
};
use tokio::{io::AsyncWriteExt, time::Instant};

use super::*;
use crate::{
    AuthenticatedTransportPeer, HubTransportPath, IrohEndpointAddr, endpoint_addr_from_id,
    read_frame_generic,
    scoped_link::{ScopedRecvStream, ScopedSendStream},
    write_frame_generic,
};

const NOW_MS: u64 = 1_790_000_000_000;
const FRAME_DEADLINE: Duration = Duration::from_secs(5);
/// Tag 8 is the retired screen-share key grant: no build assigns it again.
const UNKNOWN_STREAM_CONTROL_TAG: u8 = 8;

struct MarkerEntropy(u8);

impl EntropySource for MarkerEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

fn endpoint(seed: u8) -> (CoreEndpointId, IrohEndpointAddr) {
    let id = iroh::SecretKey::from_bytes(&[seed; 32]).public();
    let endpoint_id = CoreEndpointId::from_bytes(*id.as_bytes());
    (endpoint_id, endpoint_addr_from_id(endpoint_id).unwrap())
}

fn participant(seed: u8, account: u8, join: u8) -> VoiceLinkParticipant {
    VoiceLinkParticipant {
        room_id: RoomId::from_bytes([0x61; 32]),
        channel_id: RoomChannelId::from_bytes([0x62; 32]),
        account_id: AccountId::from_bytes([account; 32]),
        manifest_id: ManifestId::from_bytes([account.wrapping_add(1); 32]),
        join_id: VoiceJoinId::from_bytes([join; 16]),
        device: Arc::new(DeviceKeyBundle::generate(1, &mut MarkerEntropy(seed)).unwrap()),
    }
}

struct TestAuthority {
    local: VoiceLinkParticipant,
    admit: Result<(), VoiceLinkCloseReason>,
}

impl VoiceLinkAuthority for TestAuthority {
    fn now_ms(&self) -> u64 {
        NOW_MS
    }

    async fn local_participant(
        &self,
        _initiator: &VoiceLinkHello,
    ) -> Result<VoiceLinkParticipant, VoiceLinkCloseReason> {
        Ok(self.local.clone())
    }

    async fn admit_peer(
        &self,
        _peer: AuthenticatedTransportPeer,
        _transcript: &VoiceLinkTranscript,
        _local_role: VoiceLinkRole,
    ) -> Result<(), VoiceLinkCloseReason> {
        self.admit
    }
}

/// What Bob's router hands his handshake.
type Inbound = InboundVoiceLink;

/// BE-01: how long a stranger's inbound link may take from its admission to
/// an authorized handshake.
const STRANGER_DEADLINE: Duration = STRANGER_VOICE_LINK_DEADLINE;

/// Alice dials, Bob listens, both in one voice channel of one room.
struct Fixture {
    network: MemoryVoiceNetwork,
    alice_endpoint: CoreEndpointId,
    bob_endpoint: CoreEndpointId,
    bob_addr: IrohEndpointAddr,
    alice: TestAuthority,
    bob: TestAuthority,
    alice_capacity: VoiceLinkCapacity,
    bob_capacity: VoiceLinkCapacity,
    listener: MemoryVoiceLinkListener,
}

impl Fixture {
    fn new() -> Self {
        let network = MemoryVoiceNetwork::new();
        let (alice_endpoint, _) = endpoint(0x41);
        let (bob_endpoint, bob_addr) = endpoint(0x42);
        let listener = network.listen(bob_endpoint);
        Self {
            network,
            alice_endpoint,
            bob_endpoint,
            bob_addr,
            alice: TestAuthority {
                local: participant(10, 0x31, 0x51),
                admit: Ok(()),
            },
            bob: TestAuthority {
                local: participant(20, 0x32, 0x52),
                admit: Ok(()),
            },
            alice_capacity: VoiceLinkCapacity::new(),
            bob_capacity: VoiceLinkCapacity::new(),
            listener,
        }
    }

    async fn dial(&self) -> Result<VoiceLink, VoiceLinkError> {
        let dialer = self.network.dialer(self.alice_endpoint);
        dial_voice_link(
            dialer.as_ref(),
            self.bob_addr.clone(),
            &self.alice_capacity,
            &self.alice.local,
            &self.alice,
        )
        .await
    }

    async fn accept(&self) -> Result<VoiceLink, VoiceLinkError> {
        let transport = self.listener.accept().await?;
        let Some(inbound) = self.admit(transport, true) else {
            return Err(VoiceLinkError::Refused {
                reason: VoiceLinkCloseReason::BUSY,
                detail: "Bob's router refused the link",
            });
        };
        self.answer(inbound).await
    }

    /// BE-01: what Bob's router does with an inbound transport before any
    /// handshake, for a member's endpoint (`known`) or a stranger's.
    fn admit(&self, transport: Arc<dyn VoiceLinkTransport>, known: bool) -> Option<Inbound> {
        let standing = if known {
            crate::PeerStanding::Account
        } else {
            crate::PeerStanding::Stranger
        };
        self.bob_capacity.admit_inbound(transport, standing)
    }

    /// Bob's side of the handshake on a link his router admitted.
    async fn answer(&self, inbound: Inbound) -> Result<VoiceLink, VoiceLinkError> {
        accept_voice_link(inbound, &self.bob).await
    }

    /// Alice's side and Bob's side of one attempt.
    async fn open(
        &self,
    ) -> (
        Result<VoiceLink, VoiceLinkError>,
        Result<VoiceLink, VoiceLinkError>,
    ) {
        tokio::join!(self.dial(), self.accept())
    }

    async fn open_link(&self) -> (VoiceLink, VoiceLink) {
        let (alice, bob) = self.open().await;
        (alice.unwrap(), bob.unwrap())
    }

    fn set_path(&self, path: HubTransportPath) {
        self.network
            .set_path(self.alice_endpoint, self.bob_endpoint, path);
    }
}

/// An initiator speaking the handshake by hand: its hello, then a proof
/// bound to the exporter secret under `exporter_label`. The caller reads
/// Bob's answer from `recv`.
struct RawInitiator {
    transport: Arc<dyn VoiceLinkTransport>,
    send: ScopedSendStream,
    recv: ScopedRecvStream,
}

impl RawInitiator {
    async fn start(fixture: &Fixture, exporter_label: &[u8]) -> Self {
        let local = &fixture.alice.local;
        let transport = fixture
            .network
            .dialer(fixture.alice_endpoint)
            .dial(fixture.bob_addr.clone())
            .await
            .unwrap();
        let (mut send, mut recv) = transport.open_bi().await.unwrap();
        let hello = VoiceLinkHello {
            ext: Default::default(),
            version: WireVersion::new(),
            room_id: local.room_id,
            channel_id: local.channel_id,
            account_id: local.account_id,
            device_id: local.device.device_id(),
            device_generation: local.device.generation(),
            manifest_id: local.manifest_id,
            device_signing_public_key: local.device.signing_key().public_key(),
            join_id: local.join_id,
            nonce: VoiceLinkNonce::from_bytes([0x77; 32]),
            issued_at_ms: NOW_MS,
            expires_at_ms: NOW_MS + 20_000,
        };
        write_body(&mut send, &encode_canonical_body(&hello).unwrap()).await;
        let responder: VoiceLinkHello = decode_canonical_body(&read_body(&mut recv).await).unwrap();
        let transcript = VoiceLinkTranscript {
            version: WireVersion::new(),
            initiator: hello,
            responder,
        };
        let context = voice_link_exporter_context(&transcript).unwrap();
        let exporter = VoiceLinkExporterSecret::try_from_bytes(
            transport.export_secret(exporter_label, &context).unwrap(),
        )
        .unwrap();
        let proof = sign_voice_link_proof(
            &local.device,
            &transcript,
            VoiceLinkRole::INITIATOR,
            &exporter,
        )
        .unwrap();
        write_body(&mut send, &encode_canonical_body(&proof).unwrap()).await;
        Self {
            transport,
            send,
            recv,
        }
    }

    /// Reads Bob's proof and ready: the link is open on Bob's side.
    async fn finish(&mut self) {
        let proof = read_body(&mut self.recv).await;
        decode_canonical_body::<SignedVoiceLinkProof>(&proof).unwrap();
        let ready = read_body(&mut self.recv).await;
        decode_canonical_body::<VoiceLinkReady>(&ready).unwrap();
    }

    async fn write_frame(&mut self, kind: VoiceLinkFrameKind) {
        let frame = VoiceLinkFrame {
            version: WireVersion::new(),
            kind,
        };
        write_body(&mut self.send, &encode_canonical_body(&frame).unwrap()).await;
    }

    /// The close frame Bob answered with.
    async fn read_close(&mut self) -> (VoiceLinkCloseReason, Option<u32>) {
        let body = read_body(&mut self.recv).await;
        match decode_canonical_body::<VoiceLinkFrame>(&body).unwrap().kind {
            VoiceLinkFrameKind::Close {
                reason,
                retry_after_ms,
            } => (reason, retry_after_ms),
            other => panic!("expected a close frame, got {other:?}"),
        }
    }
}

async fn write_body(send: &mut ScopedSendStream, body: &[u8]) {
    write_frame_generic(send, MessageType::LiveAudio, body, FRAME_DEADLINE)
        .await
        .unwrap();
}

async fn read_body(recv: &mut ScopedRecvStream) -> Vec<u8> {
    read_frame_generic(recv, &[MessageType::LiveAudio], FRAME_DEADLINE)
        .await
        .unwrap()
        .body()
        .to_vec()
}

/// A grant keying `link`'s own direction: from its device to its peer's.
fn grant(link: &VoiceLink) -> SignedMediaKeyGrant {
    let from = link.local_hello();
    let to = link.peer_hello();
    SignedMediaKeyGrant {
        version: WireVersion::new(),
        unsigned: MediaKeyGrantUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            aad: MediaKeyGrantAad {
                version: WireVersion::new(),
                room_id: from.room_id,
                channel_id: from.channel_id,
                session_id: link.media_session_id(),
                sender_account_id: from.account_id,
                sender_device_id: from.device_id,
                sender_device_generation: from.device_generation,
                receiver_account_id: to.account_id,
                receiver_device_id: to.device_id,
                receiver_device_generation: to.device_generation,
                receiver_encryption_key_id: EncryptionKeyId::from_bytes([0x19; 32]),
                key_epoch: 1,
                grant_sequence: 1,
                issued_at_ms: NOW_MS,
                expires_at_ms: NOW_MS + MEDIA_KEY_GRANT_LIFETIME_MS,
            },
            hpke_enc: HpkeEncapsulation::from_bytes([0x1a; 32]),
            wrapped_key: ContentKeyCiphertext::from_bytes([0x1b; 48]),
        },
        device_signature: Ed25519Signature::from_bytes([0x1c; 64]),
    }
}

fn report(report_sequence: u64) -> VoiceLinkReceiverReport {
    VoiceLinkReceiverReport {
        report_sequence,
        highest_sequence: 100,
        interval_ms: 500,
        received_frames: 24,
        lost_frames: 1,
        late_frames: 0,
        queue_depth_frames: 3,
        jitter_us: 8_000,
        bitrate_hint_bps: 24_000,
    }
}

/// One media frame a link sends its peer.
fn media(sequence: u64) -> EncryptedMediaDatagram {
    EncryptedMediaDatagram {
        key_epoch: 1,
        sequence,
        codec: AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS,
        ciphertext: vec![0x5a; 48],
    }
}

#[tokio::test(start_paused = true)]
async fn voice_link_handshake_opens_one_link_on_both_sides() {
    let fixture = Fixture::new();
    let (alice, bob) = fixture.open_link().await;

    assert_eq!(alice.transcript(), bob.transcript());
    assert_eq!(alice.local_role(), VoiceLinkRole::INITIATOR);
    assert_eq!(bob.local_role(), VoiceLinkRole::RESPONDER);
    assert_eq!(alice.media_session_id(), bob.media_session_id());
    assert_eq!(alice.peer_hello().join_id, fixture.bob.local.join_id);
    assert_eq!(bob.peer_hello().join_id, fixture.alice.local.join_id);
    assert_eq!(
        alice.peer_hello().device_id,
        fixture.bob.local.device.device_id()
    );
    assert_eq!(bob.peer().endpoint_id(), fixture.alice_endpoint);
    assert_eq!(alice.path(), HubTransportPath::Direct);
    assert_eq!(fixture.alice_capacity.held(), 1);
    assert_eq!(fixture.bob_capacity.held(), 1);

    drop((alice, bob));
    assert_eq!(fixture.alice_capacity.held(), 0);
    assert_eq!(fixture.bob_capacity.held(), 0);
}

#[tokio::test(start_paused = true)]
async fn voice_link_to_another_room_or_channel_is_refused() {
    let elsewhere = [
        VoiceLinkParticipant {
            room_id: RoomId::from_bytes([0x71; 32]),
            ..participant(20, 0x32, 0x52)
        },
        VoiceLinkParticipant {
            channel_id: RoomChannelId::from_bytes([0x72; 32]),
            ..participant(20, 0x32, 0x52)
        },
    ];
    for local in elsewhere {
        let mut fixture = Fixture::new();
        fixture.bob.local = local;
        let (alice, bob) = fixture.open().await;
        assert!(matches!(
            alice,
            Err(VoiceLinkError::ClosedByPeer {
                reason: VoiceLinkCloseReason::UNAUTHORIZED,
                retry_after_ms: None,
            })
        ));
        assert!(matches!(
            bob,
            Err(VoiceLinkError::Refused {
                reason: VoiceLinkCloseReason::UNAUTHORIZED,
                ..
            })
        ));
        assert_eq!(fixture.alice_capacity.held(), 0);
        assert_eq!(fixture.bob_capacity.held(), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn voice_link_with_a_proof_for_another_connection_is_refused() {
    let fixture = Fixture::new();
    let (mut initiator, bob) = tokio::join!(
        RawInitiator::start(&fixture, b"EXPORTER-hub-another-link-v1"),
        fixture.accept()
    );
    assert!(matches!(
        bob,
        Err(VoiceLinkError::Refused {
            reason: VoiceLinkCloseReason::UNAUTHORIZED,
            ..
        })
    ));
    assert_eq!(
        initiator.read_close().await,
        (VoiceLinkCloseReason::UNAUTHORIZED, None)
    );
    assert_eq!(fixture.bob_capacity.held(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_peer_the_application_refuses_is_closed_with_its_reason() {
    // Bob's application refuses Alice while Bob answers.
    let mut fixture = Fixture::new();
    fixture.bob.admit = Err(VoiceLinkCloseReason::UNAUTHORIZED);
    let (alice, bob) = fixture.open().await;
    assert!(matches!(
        alice,
        Err(VoiceLinkError::ClosedByPeer {
            reason: VoiceLinkCloseReason::UNAUTHORIZED,
            ..
        })
    ));
    assert!(matches!(bob, Err(VoiceLinkError::Refused { .. })));

    // Alice's application refuses Bob after Bob has sent ready: Bob's link
    // learns it on its control stream.
    let mut fixture = Fixture::new();
    fixture.alice.admit = Err(VoiceLinkCloseReason::UNAUTHORIZED);
    let (alice, bob) = fixture.open().await;
    assert!(matches!(
        alice,
        Err(VoiceLinkError::Refused {
            reason: VoiceLinkCloseReason::UNAUTHORIZED,
            ..
        })
    ));
    let bob = bob.unwrap();
    assert!(matches!(
        bob.recv_control().await,
        Err(VoiceLinkError::ClosedByPeer {
            reason: VoiceLinkCloseReason::UNAUTHORIZED,
            retry_after_ms: None,
        })
    ));
}

#[tokio::test(start_paused = true)]
async fn voice_link_control_frames_round_trip_in_order() {
    let fixture = Fixture::new();
    let (alice, bob) = fixture.open_link().await;

    alice.send_heartbeat().await.unwrap();
    alice.send_media_key_grant(grant(&alice)).await.unwrap();
    alice.send_receiver_report(report(1)).await.unwrap();
    alice.send_heartbeat().await.unwrap();
    assert_eq!(
        bob.recv_control().await.unwrap(),
        VoiceLinkControl::Heartbeat
    );
    assert_eq!(
        bob.recv_control().await.unwrap(),
        VoiceLinkControl::MediaKeyGrant(grant(&alice))
    );
    assert_eq!(
        bob.recv_control().await.unwrap(),
        VoiceLinkControl::ReceiverReport(report(1))
    );
    assert_eq!(
        bob.recv_control().await.unwrap(),
        VoiceLinkControl::Heartbeat
    );

    bob.send_media_key_grant(grant(&bob)).await.unwrap();
    assert_eq!(
        alice.recv_control().await.unwrap(),
        VoiceLinkControl::MediaKeyGrant(grant(&bob))
    );

    // A side sends only a grant for its own direction, and only a valid
    // report.
    assert!(matches!(
        alice.send_media_key_grant(grant(&bob)).await,
        Err(VoiceLinkError::Shape(_))
    ));
    assert!(alice.send_receiver_report(report(0)).await.is_err());

    let ((), closed) = tokio::join!(alice.close(VoiceLinkCloseReason::DONE), bob.recv_control());
    assert!(matches!(
        closed,
        Err(VoiceLinkError::ClosedByPeer {
            reason: VoiceLinkCloseReason::DONE,
            retry_after_ms: None,
        })
    ));
}

#[tokio::test(start_paused = true)]
async fn malformed_or_out_of_order_control_frames_close_the_link() {
    // An unknown tag, an oversize frame, a grant for the other direction and
    // a heartbeat that does not increase.
    for case in 0..4 {
        let fixture = Fixture::new();
        let (mut initiator, bob) = tokio::join!(
            RawInitiator::start(&fixture, VOICE_LINK_EXPORTER_LABEL),
            fixture.accept()
        );
        initiator.finish().await;
        let bob = bob.unwrap();
        match case {
            0 => write_body(&mut initiator.send, &[0x01, 0x05, 0x01]).await,
            1 => write_body(&mut initiator.send, &vec![0x01; VOICE_LINK_FRAME_BYTES + 1]).await,
            2 => {
                initiator
                    .write_frame(VoiceLinkFrameKind::MediaKeyGrant(grant(&bob)))
                    .await;
            }
            _ => {
                for _ in 0..2 {
                    initiator
                        .write_frame(VoiceLinkFrameKind::Heartbeat { sequence: 7 })
                        .await;
                }
                assert_eq!(
                    bob.recv_control().await.unwrap(),
                    VoiceLinkControl::Heartbeat
                );
            }
        }
        assert!(
            matches!(
                bob.recv_control().await,
                Err(VoiceLinkError::Refused {
                    reason: VoiceLinkCloseReason::PROTOCOL,
                    ..
                })
            ),
            "case {case}"
        );
        assert_eq!(
            initiator.read_close().await,
            (VoiceLinkCloseReason::PROTOCOL, None),
            "case {case}"
        );
        initiator.transport.close(0, b"");
    }
}

#[tokio::test(start_paused = true)]
async fn an_unknown_control_tag_is_answered_unsupported_and_the_link_goes_on() {
    let fixture = Fixture::new();
    let (mut initiator, bob) = tokio::join!(
        RawInitiator::start(&fixture, VOICE_LINK_EXPORTER_LABEL),
        fixture.accept()
    );
    initiator.finish().await;
    let bob = bob.unwrap();
    // Tag 13 with a body this build cannot read, then a heartbeat.
    write_body(&mut initiator.send, &[0x01, 0x0d, 0x2a, 0x07]).await;
    initiator
        .write_frame(VoiceLinkFrameKind::Heartbeat { sequence: 1 })
        .await;
    assert_eq!(
        bob.recv_control().await.unwrap(),
        VoiceLinkControl::Heartbeat
    );
    let answer = read_body(&mut initiator.recv).await;
    assert_eq!(
        decode_canonical_body::<VoiceLinkFrame>(&answer)
            .unwrap()
            .kind,
        VoiceLinkFrameKind::Unsupported { tag: 13 }
    );
    initiator.transport.close(0, b"");
}

#[test]
fn the_unknown_stream_control_tag_is_never_a_known_kind() {
    let mut encoded = encode_canonical_body(&StreamControl::Unsubscribe {
        track: TrackKind::SCREEN,
    })
    .unwrap();
    encoded[0] = UNKNOWN_STREAM_CONTROL_TAG;
    assert!(matches!(
        decode_canonical_body::<StreamControl>(&encoded),
        Err(hub_core::codec::CanonicalWireError::Unknown(
            hub_core::codec::UnknownPart::Kind(tag)
        )) if tag == u16::from(UNKNOWN_STREAM_CONTROL_TAG)
    ));
}

#[tokio::test(start_paused = true)]
async fn a_known_frame_holding_an_unknown_part_is_skipped_and_the_link_goes_on() {
    let fixture = Fixture::new();
    let (mut initiator, bob) = tokio::join!(
        RawInitiator::start(&fixture, VOICE_LINK_EXPORTER_LABEL),
        fixture.accept()
    );
    initiator.finish().await;
    let bob = bob.unwrap();
    let stream = |control: StreamControl| {
        encode_canonical_body(&VoiceLinkFrame {
            version: WireVersion::new(),
            kind: VoiceLinkFrameKind::Stream(control),
        })
        .unwrap()
    };
    // A screen-share control of the retired tag 8 with a body this build
    // cannot read: the unsubscribe's tag replaced, its unit slot being zero
    // bytes. Tag 16 is a known draw request now, so it cannot stand in.
    let mut nested = stream(StreamControl::Unsubscribe {
        track: TrackKind::SCREEN,
    });
    assert_eq!(nested.pop(), Some(TrackKind::SCREEN.code()));
    nested[2] = UNKNOWN_STREAM_CONTROL_TAG;
    nested.push(0x2a);
    write_body(&mut initiator.send, &nested).await;
    // A stream info holding critical field 5.
    let mut critical = stream(StreamControl::Info {
        track: TrackKind::SCREEN,
        info: StreamInfo {
            generation: 1,
            sound: false,
            encodings: BoundedVec::new(vec![EncodingInfo {
                id: 0,
                codec: AudioCodecProfile::VP8,
                width: 640,
                height: 360,
                fps: 15,
                bitrate_kbps: 600,
                temporal_layers: 0,
                ext: Default::default(),
            }])
            .unwrap(),
            ext: Default::default(),
        },
    });
    critical.extend_from_slice(&[3, 5, 1, 0]);
    write_body(&mut initiator.send, &critical).await;
    // A frame tag 13 this build does not know, then a heartbeat.
    write_body(&mut initiator.send, &[0x01, 0x0d]).await;
    initiator
        .write_frame(VoiceLinkFrameKind::Heartbeat { sequence: 1 })
        .await;
    assert_eq!(
        bob.recv_control().await.unwrap(),
        VoiceLinkControl::Heartbeat
    );
    // Only the unknown tag was answered.
    let answer = read_body(&mut initiator.recv).await;
    assert_eq!(
        decode_canonical_body::<VoiceLinkFrame>(&answer)
            .unwrap()
            .kind,
        VoiceLinkFrameKind::Unsupported { tag: 13 }
    );
    initiator.transport.close(0, b"");
}

#[tokio::test(start_paused = true)]
async fn a_soundboard_play_with_an_unknown_scope_is_skipped_and_the_link_goes_on() {
    let fixture = Fixture::new();
    let (mut initiator, bob) = tokio::join!(
        RawInitiator::start(&fixture, VOICE_LINK_EXPORTER_LABEL),
        fixture.accept()
    );
    initiator.finish().await;
    let bob = bob.unwrap();
    let play = SoundboardPlay {
        version: WireVersion::new(),
        unsigned: SoundboardPlayUnsigned {
            version: WireVersion::new(),
            scope: SoundboardScope::space(
                RoomId::from_bytes([1; 32]),
                RoomChannelId::from_bytes([2; 32]),
            ),
            sender_account_id: AccountId::from_bytes([3; 32]),
            sender_device_id: DeviceId::from_bytes([4; 32]),
            sender_device_generation: 1,
            run_id: SoundboardRunId::from_bytes([5; 16]),
            sequence: 1,
            created_at_ms: NOW_MS,
            pack: SoundPackRef::DEFAULT,
            sound: SoundRef::default_pack(1),
            ext: OpaqueExtensions::default(),
        },
        device_signature: Ed25519Signature::from_bytes([7; 64]),
    };
    let frame = VoiceLinkFrame {
        version: WireVersion::new(),
        kind: VoiceLinkFrameKind::Soundboard(play),
    };
    let mut body = encode_canonical_body(&frame).unwrap();
    // frame version, frame tag, play version, unsigned version, scope tag.
    assert_eq!(body[1], 12);
    assert_eq!(body[4], 1);
    body[4] = 3;
    write_body(&mut initiator.send, &body).await;
    initiator
        .write_frame(VoiceLinkFrameKind::Heartbeat { sequence: 1 })
        .await;
    assert_eq!(
        bob.recv_control().await.unwrap(),
        VoiceLinkControl::Heartbeat
    );
    initiator.transport.close(0, b"");
}

#[tokio::test(start_paused = true)]
async fn forward_controls_and_unsupported_answers_reach_the_peer() {
    let fixture = Fixture::new();
    let (alice, bob) = fixture.open_link().await;
    let attach = ForwardControl::Attach {
        generation: 0x5151,
        ext: OpaqueExtensions::default(),
    };
    alice.send_forward_control(attach.clone()).await.unwrap();
    assert_eq!(
        bob.recv_control().await.unwrap(),
        VoiceLinkControl::Forward(attach)
    );
    let refused = ForwardControl::Refused {
        generation: 0x5151,
        reason: ForwardRefusal::FULL,
    };
    bob.send_forward_control(refused.clone()).await.unwrap();
    assert_eq!(
        alice.recv_control().await.unwrap(),
        VoiceLinkControl::Forward(refused)
    );
    // A zero generation is refused before it is sent.
    assert!(matches!(
        alice
            .send_forward_control(ForwardControl::Detach {
                generation: 0,
                reason: ForwardDetachReason::LEAVING,
            })
            .await,
        Err(VoiceLinkError::Canonical(_))
    ));
}

#[tokio::test(start_paused = true)]
async fn a_relayed_link_carries_media_and_reports_its_path() {
    let fixture = Fixture::new();
    let (alice, bob) = fixture.open_link().await;
    assert_eq!(alice.path(), HubTransportPath::Direct);

    let mut changes = alice.path_changes();
    fixture.set_path(HubTransportPath::Relay);
    changes.changed().await.unwrap();
    assert_eq!(*changes.borrow(), HubTransportPath::Relay);
    assert_eq!(alice.path(), HubTransportPath::Relay);
    assert_eq!(bob.path(), HubTransportPath::Relay);

    // Media still crosses a relayed link.
    alice.send_media(&media(1)).unwrap();
    assert_eq!(bob.recv_media().await.unwrap(), media(1));

    // iroh moves the connection back to a direct path, and the link reports
    // the change.
    fixture.set_path(HubTransportPath::Direct);
    changes.changed().await.unwrap();
    assert_eq!(*changes.borrow(), HubTransportPath::Direct);
    alice.send_media(&media(2)).unwrap();
    assert_eq!(bob.recv_media().await.unwrap().sequence, 2);
}

#[tokio::test(start_paused = true)]
async fn a_device_at_its_link_cap_answers_busy() {
    let fixture = Fixture::new();
    let mut held: Vec<VoiceLinkPermit> = (0..MAX_VOICE_LINKS)
        .map(|_| fixture.bob_capacity.try_acquire().unwrap())
        .collect();
    assert!(fixture.bob_capacity.try_acquire().is_none());

    let (alice, bob) = fixture.open().await;
    assert!(matches!(
        alice,
        Err(VoiceLinkError::ClosedByPeer {
            reason: VoiceLinkCloseReason::BUSY,
            retry_after_ms: Some(5_000),
        })
    ));
    assert!(matches!(
        bob,
        Err(VoiceLinkError::Refused {
            reason: VoiceLinkCloseReason::BUSY,
            ..
        })
    ));
    assert_eq!(fixture.alice_capacity.held(), 0);
    assert_eq!(fixture.bob_capacity.held(), MAX_VOICE_LINKS);

    // One place frees, and the next link opens.
    drop(held.pop());
    let (_alice, _bob) = fixture.open_link().await;
    assert_eq!(fixture.bob_capacity.held(), MAX_VOICE_LINKS);

    // A device at its cap dials nothing.
    let _full: Vec<VoiceLinkPermit> = (1..MAX_VOICE_LINKS)
        .map(|_| fixture.alice_capacity.try_acquire().unwrap())
        .collect();
    assert!(matches!(
        fixture.dial().await,
        Err(VoiceLinkError::CapacityReached)
    ));
}

/// BE-01: a device at its link cap closes an inbound connection `BUSY` at
/// once, before the peer opens any stream, instead of waiting for one.
#[tokio::test(start_paused = true)]
async fn a_device_at_its_link_cap_refuses_a_link_before_any_stream() {
    let fixture = Fixture::new();
    let _held: Vec<VoiceLinkPermit> = (0..MAX_VOICE_LINKS)
        .map(|_| fixture.bob_capacity.try_acquire().unwrap())
        .collect();
    let dialed = fixture
        .network
        .dialer(fixture.alice_endpoint)
        .dial(fixture.bob_addr.clone())
        .await
        .unwrap();
    let started = Instant::now();
    let admitted = fixture.admit(fixture.listener.accept().await.unwrap(), true);
    let answering = async {
        if let Some(inbound) = admitted {
            let _ = fixture.answer(inbound).await;
        }
        std::future::pending::<()>().await;
    };
    let closed = tokio::select! {
        closed = dialed.closed() => closed,
        () = answering => unreachable!(),
    };
    assert!(
        started.elapsed() < Duration::from_millis(100),
        "refused only after {:?}",
        started.elapsed()
    );
    assert_eq!(closed.code, u32::from(VoiceLinkCloseReason::BUSY.code()));
    assert_eq!(fixture.bob_capacity.held(), MAX_VOICE_LINKS);
}

/// BE-01: a stranger's link that never opens its stream holds no link place
/// and is closed at the stranger's deadline.
#[tokio::test(start_paused = true)]
async fn a_link_that_never_opens_its_stream_is_dropped_at_its_deadline() {
    let fixture = Fixture::new();
    let dialed = fixture
        .network
        .dialer(fixture.alice_endpoint)
        .dial(fixture.bob_addr.clone())
        .await
        .unwrap();
    let inbound = fixture
        .admit(fixture.listener.accept().await.unwrap(), false)
        .unwrap();
    let started = Instant::now();
    let answering = fixture.answer(inbound);
    tokio::pin!(answering);
    let early = STRANGER_DEADLINE - Duration::from_millis(10);
    assert!(
        tokio::time::timeout(early, &mut answering).await.is_err(),
        "the link ended before its deadline"
    );
    assert_eq!(fixture.bob_capacity.held(), 0);
    assert!(answering.await.is_err());
    assert!(
        started.elapsed() <= STRANGER_DEADLINE + Duration::from_millis(10),
        "dropped only after {:?}",
        started.elapsed()
    );
    tokio::time::timeout(Duration::from_secs(1), dialed.closed())
        .await
        .expect("the stalled link's connection closes");
    assert_eq!(fixture.bob_capacity.held(), 0);
}

/// BE-01: a stranger that opens its stream and sends only part of its hello
/// holds no link place while Bob waits for the rest, and is closed at the
/// stranger's deadline.
#[tokio::test(start_paused = true)]
async fn a_link_that_sends_part_of_its_hello_holds_no_link_place() {
    let fixture = Fixture::new();
    let dialed = fixture
        .network
        .dialer(fixture.alice_endpoint)
        .dial(fixture.bob_addr.clone())
        .await
        .unwrap();
    let (mut send, _recv) = dialed.open_bi().await.unwrap();
    send.write_all(&[0x00, 0x01, 0x02]).await.unwrap();
    let inbound = fixture
        .admit(fixture.listener.accept().await.unwrap(), false)
        .unwrap();
    let started = Instant::now();
    let answering = fixture.answer(inbound);
    tokio::pin!(answering);
    assert!(
        tokio::time::timeout(Duration::from_secs(1), &mut answering)
            .await
            .is_err()
    );
    assert_eq!(
        fixture.bob_capacity.held(),
        0,
        "an unauthenticated peer holds a link place"
    );
    assert!(answering.await.is_err());
    assert!(
        started.elapsed() <= STRANGER_DEADLINE + Duration::from_millis(10),
        "dropped only after {:?}",
        started.elapsed()
    );
    tokio::time::timeout(Duration::from_secs(1), dialed.closed())
        .await
        .expect("the stalled link's connection closes");
}

#[tokio::test(start_paused = true)]
async fn heartbeats_keep_a_link_and_silence_times_it_out() {
    let fixture = Fixture::new();
    let (alice, bob) = fixture.open_link().await;

    // Eight heartbeats span 35 seconds, past the 15-second silence bound.
    let listen = async {
        for _ in 0..8 {
            assert_eq!(
                bob.recv_control().await.unwrap(),
                VoiceLinkControl::Heartbeat
            );
        }
    };
    tokio::select! {
        error = alice.run_heartbeats() => panic!("heartbeats stopped: {error}"),
        () = listen => {}
    }

    let started = Instant::now();
    assert!(matches!(
        bob.recv_control().await,
        Err(VoiceLinkError::HeartbeatTimeout)
    ));
    assert!(started.elapsed() >= Duration::from_secs(15));
    assert!(matches!(
        alice.recv_control().await,
        Err(VoiceLinkError::ClosedByPeer {
            reason: VoiceLinkCloseReason::TIMEOUT,
            ..
        }) | Err(VoiceLinkError::HeartbeatTimeout)
    ));
}

/// T13: a video frame header of share 7; its length is set by the frame.
fn video_header(sequence: u64) -> VideoFrameHeader {
    VideoFrameHeader {
        codec: AudioCodecProfile::H264_ANNEXB,
        flags: VideoFrameFlags::NONE,
        track: TrackKind::CAMERA.code(),
        encoding: 0,
        generation: 7,
        key_epoch: 1,
        sequence,
        capture_timestamp_us: 1,
        ciphertext_len: 0,
    }
}

fn video_frame(sequence: u64, len: usize) -> EncryptedVideoFrame {
    EncryptedVideoFrame::new(video_header(sequence), vec![0x6b; len]).unwrap()
}

/// A grant keying `link`'s own direction of its video session.
fn video_grant(link: &VoiceLink) -> SignedMediaKeyGrant {
    let mut grant = grant(link);
    grant.unsigned.aad.session_id = link.video_session_id();
    grant
}

/// Sends `frame` from `from` and reads it at `to`.
async fn cross(
    from: &VoiceLink,
    to: &VoiceLink,
    frame: &EncryptedVideoFrame,
) -> Result<EncryptedVideoFrame, VideoFrameIoError> {
    let mut stream = from.open_video_stream().await.unwrap();
    let (sent, received) = tokio::join!(write_video_frame(&mut stream, frame), async {
        let mut incoming = to.accept_video_stream().await.unwrap();
        read_video_frame(&mut incoming).await
    });
    sent.unwrap();
    received
}

#[tokio::test(start_paused = true)]
async fn video_frames_cross_a_link_one_stream_each() {
    let fixture = Fixture::new();
    let (alice, bob) = fixture.open_link().await;
    assert_ne!(alice.video_session_id(), alice.media_session_id());
    assert_eq!(alice.video_session_id(), bob.video_session_id());

    for (sequence, len) in [(0, 1), (1, 300_000), (2, 5_000)] {
        let frame = video_frame(sequence, len);
        assert_eq!(cross(&alice, &bob, &frame).await.unwrap(), frame);
    }
    let back = video_frame(9, 64);
    assert_eq!(cross(&bob, &alice, &back).await.unwrap(), back);
}

#[tokio::test(start_paused = true)]
async fn a_reset_cut_or_oversize_video_stream_fails_its_read() {
    let fixture = Fixture::new();
    let (alice, bob) = fixture.open_link().await;
    let frame = video_frame(0, 10_000);
    let header = frame.header.encode().unwrap();

    // Reset after the header: the reader learns the frame is gone.
    let mut stream = alice.open_video_stream().await.unwrap();
    stream.write_all(&header).await.unwrap();
    stream.reset();
    let mut incoming = bob.accept_video_stream().await.unwrap();
    assert!(read_video_frame(&mut incoming).await.is_err());

    // A header declaring more than the cap is refused before its bytes.
    let mut oversize = header;
    oversize[39..43].copy_from_slice(&u32::MAX.to_le_bytes());
    let mut stream = alice.open_video_stream().await.unwrap();
    stream.write_all(&oversize).await.unwrap();
    stream.shutdown().await.unwrap();
    let mut incoming = bob.accept_video_stream().await.unwrap();
    assert!(matches!(
        read_video_frame(&mut incoming).await,
        Err(VideoFrameIoError::Frame(VideoFrameError::CiphertextSize(_)))
    ));

    // Cut short, or with bytes past its frame, it is refused too.
    let mut stream = alice.open_video_stream().await.unwrap();
    stream.write_all(&header).await.unwrap();
    stream.write_all(&[0x6b; 100]).await.unwrap();
    stream.shutdown().await.unwrap();
    let mut incoming = bob.accept_video_stream().await.unwrap();
    assert!(matches!(
        read_video_frame(&mut incoming).await,
        Err(VideoFrameIoError::Truncated)
    ));
    let mut stream = alice.open_video_stream().await.unwrap();
    stream.write_all(&header).await.unwrap();
    stream.write_all(&frame.ciphertext).await.unwrap();
    stream.write_all(&[1]).await.unwrap();
    stream.shutdown().await.unwrap();
    let mut incoming = bob.accept_video_stream().await.unwrap();
    assert!(matches!(
        read_video_frame(&mut incoming).await,
        Err(VideoFrameIoError::Trailing)
    ));

    // A stream whose frame never completes is given up.
    let mut stream = alice.open_video_stream().await.unwrap();
    stream.write_all(&header).await.unwrap();
    let mut incoming = bob.accept_video_stream().await.unwrap();
    assert!(matches!(
        read_video_frame(&mut incoming).await,
        Err(VideoFrameIoError::Timeout)
    ));
    drop(stream);

    // A frame whose header names another length is not written.
    let mut mismatched = video_frame(1, 10);
    mismatched.ciphertext.push(0);
    let mut stream = alice.open_video_stream().await.unwrap();
    assert!(write_video_frame(&mut stream, &mismatched).await.is_err());
}

#[tokio::test(start_paused = true)]
async fn a_peer_holds_at_most_its_stream_limit_of_video_streams_open() {
    let fixture = Fixture::new();
    let (alice, bob) = fixture.open_link().await;
    let limit = usize::try_from(STREAM_MAX_UNI_STREAMS).unwrap();
    let mut open = Vec::with_capacity(limit);
    for _ in 0..limit {
        open.push(alice.open_video_stream().await.unwrap());
    }
    // One more waits until the reader lets one go.
    assert!(
        tokio::time::timeout(Duration::from_secs(1), alice.open_video_stream())
            .await
            .is_err()
    );
    drop(bob.accept_video_stream().await.unwrap());
    tokio::time::timeout(Duration::from_secs(1), alice.open_video_stream())
        .await
        .expect("a place freed")
        .unwrap();
}

#[tokio::test(start_paused = true)]
async fn stream_controls_and_video_key_grants_cross_the_control_stream() {
    let fixture = Fixture::new();
    let (alice, bob) = fixture.open_link().await;

    let watch = StreamControl::Subscribe {
        track: TrackKind::CAMERA,
        request: StreamSubscribe {
            encoding: Some(0),
            max_temporal: 1,
            decoders: VideoDecoders::H264_ANNEXB,
            max_height: 720,
            ext: StreamSubscribeExtensions {
                h264_level: Some(42),
                ..StreamSubscribeExtensions::default()
            },
        },
    };
    alice.send_stream_control(watch.clone()).await.unwrap();
    alice.send_video_key(video_grant(&alice)).await.unwrap();
    assert_eq!(
        bob.recv_control().await.unwrap(),
        VoiceLinkControl::Stream(watch)
    );
    assert_eq!(
        bob.recv_control().await.unwrap(),
        VoiceLinkControl::VideoKey(video_grant(&alice))
    );

    // An audio grant, or the peer's direction, never keys this side's video.
    for wrong in [grant(&alice), video_grant(&bob)] {
        assert!(matches!(
            alice.send_video_key(wrong).await,
            Err(VoiceLinkError::Shape(_))
        ));
    }
    drop((alice, bob));

    // A peer sending a video grant for the other direction is closed.
    let (mut initiator, bob) = tokio::join!(
        RawInitiator::start(&fixture, VOICE_LINK_EXPORTER_LABEL),
        fixture.accept()
    );
    initiator.finish().await;
    let bob = bob.unwrap();
    initiator
        .write_frame(VoiceLinkFrameKind::VideoKey(video_grant(&bob)))
        .await;
    assert!(matches!(
        bob.recv_control().await,
        Err(VoiceLinkError::Refused {
            reason: VoiceLinkCloseReason::PROTOCOL,
            ..
        })
    ));
}

#[tokio::test(start_paused = true)]
async fn link_stats_read_the_path_rtt_and_video_sent() {
    let fixture = Fixture::new();
    fixture.network.set_rtt(
        fixture.alice_endpoint,
        fixture.bob_endpoint,
        Duration::from_millis(40),
    );
    let (alice, bob) = fixture.open_link().await;
    let before = alice.stats();
    assert_eq!(before.path, HubTransportPath::Direct);
    assert_eq!(before.rtt, Some(Duration::from_millis(40)));
    assert_eq!(alice.last_rtt(), before.rtt);
    assert_eq!(before.sent_bytes, 0);

    cross(&alice, &bob, &video_frame(0, 10_000)).await.unwrap();
    assert!(alice.stats().sent_bytes >= 10_000);
    fixture.set_path(HubTransportPath::Relay);
    assert_eq!(bob.stats().path, HubTransportPath::Relay);
    fixture.network.set_rtt(
        fixture.alice_endpoint,
        fixture.bob_endpoint,
        Duration::from_millis(294),
    );
    let _ = alice.stats();
    alice.note_failure(&super::VoiceLinkError::HeartbeatTimeout);
    alice.note_failure(&super::VoiceLinkError::ClosedByPeer {
        reason: VoiceLinkCloseReason::DONE,
        retry_after_ms: None,
    });
    assert_eq!(alice.last_rtt(), Some(Duration::from_millis(294)));
    assert_eq!(
        alice.failure(),
        Some(super::VoiceLinkFailure::HeartbeatTimeout)
    );
}

#[test]
fn peer_heartbeat_expiry_is_recoverable_but_done_and_refusals_are_terminal() {
    let peer = |reason: VoiceLinkCloseReason| VoiceLinkFailure::peer(u64::from(reason.code()));
    assert_eq!(peer(VoiceLinkCloseReason::DONE), VoiceLinkFailure::PeerDone);
    assert!(!peer(VoiceLinkCloseReason::DONE).interrupted());
    assert!(!peer(VoiceLinkCloseReason::UNAUTHORIZED).interrupted());
    assert!(!peer(VoiceLinkCloseReason::PROTOCOL).interrupted());
    assert!(peer(VoiceLinkCloseReason::TIMEOUT).interrupted());
    assert!(VoiceLinkFailure::TransportReset.interrupted());
}

#[tokio::test(start_paused = true)]
async fn a_throttled_upload_paces_video_and_never_voice() {
    let fixture = Fixture::new();
    // 100 KB a second up from Alice.
    fixture
        .network
        .throttle_uploads(fixture.alice_endpoint, 100_000);
    let (alice, bob) = fixture.open_link().await;

    let started = Instant::now();
    let frame = video_frame(0, 300_000);
    let sending = async {
        let mut stream = alice.open_video_stream().await.unwrap();
        write_video_frame(&mut stream, &frame).await.unwrap();
    };
    let receiving = async {
        let mut incoming = bob.accept_video_stream().await.unwrap();
        read_video_frame(&mut incoming).await.unwrap()
    };
    let voice = async {
        // Voice sent while the frame is on its way arrives at once.
        tokio::time::sleep(Duration::from_millis(500)).await;
        let sent_at = Instant::now();
        alice.send_media(&media(1)).unwrap();
        bob.recv_media().await.unwrap();
        sent_at.elapsed()
    };
    let ((), received, voice_delay) = tokio::join!(sending, receiving, voice);
    assert_eq!(received, frame);
    assert!(
        started.elapsed() >= Duration::from_secs(2),
        "300 KB left a 100 KB/s upload in {:?}",
        started.elapsed()
    );
    assert!(voice_delay < Duration::from_millis(10));
}

#[tokio::test(start_paused = true)]
async fn a_frame_is_skipped_while_the_queue_is_stale() {
    let fixture = Fixture::new();
    let (alice, bob) = fixture.open_link().await;

    fixture.network.set_queued_datagram_bytes(
        fixture.alice_endpoint,
        fixture.bob_endpoint,
        6 * 200,
    );
    assert_eq!(
        alice.send_media(&media(1)).unwrap(),
        MediaSend::SkippedStale
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(100), bob.recv_media())
            .await
            .is_err(),
        "a skipped frame reaches the peer"
    );

    fixture
        .network
        .set_queued_datagram_bytes(fixture.alice_endpoint, fixture.bob_endpoint, 0);
    assert_eq!(alice.send_media(&media(2)).unwrap(), MediaSend::Sent);
    assert_eq!(bob.recv_media().await.unwrap().sequence, 2);
}

#[tokio::test(start_paused = true)]
async fn lost_video_streams_fail_their_reads_and_the_rest_arrive() {
    let fixture = Fixture::new();
    fixture
        .network
        .lose_video_streams(fixture.alice_endpoint, fixture.bob_endpoint, 2);
    let (alice, bob) = fixture.open_link().await;
    let mut arrived = 0;
    for sequence in 0..6 {
        let mut stream = alice.open_video_stream().await.unwrap();
        let frame = video_frame(sequence, 100);
        let (_, received) = tokio::join!(write_video_frame(&mut stream, &frame), async {
            let mut incoming = bob.accept_video_stream().await.unwrap();
            read_video_frame(&mut incoming).await
        });
        if received.is_ok() {
            arrived += 1;
        }
    }
    assert_eq!(arrived, 3, "every second stream is lost");
    assert_eq!(alice.stats().lost_packets, 3);
}

/// Note 33, S7r2: one app frame for the stream tests; its signature is only
/// shaped, as the link never verifies it.
fn app_frame(sequence: u64, payload: &[u8]) -> hub_core::app_realtime::AppRealtimeFrame {
    hub_core::app_realtime::AppRealtimeFrame {
        version: WireVersion::new(),
        unsigned: hub_core::app_realtime::AppRealtimeFrameUnsigned {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([1; 32]),
            channel_id: RoomChannelId::from_bytes([2; 32]),
            join_id: VoiceJoinId::from_bytes([3; 16]),
            sender_account_id: AccountId::from_bytes([4; 32]),
            sender_device_id: DeviceId::from_bytes([5; 32]),
            sender_device_generation: 1,
            instance: [6; 16],
            sequence,
            payload: hub_core::bounded::BoundedBytes::new(payload.to_vec()).unwrap(),
            ext: OpaqueExtensions::default(),
        },
        device_signature: Ed25519Signature::from_bytes([7; 64]),
    }
}

/// Note 33, S7r2: app frames and a share's video frames share the link's
/// unidirectional streams; each reader gets only its own, whichever asks
/// first, and a video frame's bytes are unchanged by the routing.
#[tokio::test(start_paused = true)]
async fn app_frames_and_video_frames_each_reach_their_own_reader() {
    let fixture = Fixture::new();
    let (alice, bob) = fixture.open_link().await;
    alice.send_app_frame(&app_frame(1, b"first")).await.unwrap();
    let frame = video_frame(0, 2_000);
    let mut stream = alice.open_video_stream().await.unwrap();
    write_video_frame(&mut stream, &frame).await.unwrap();
    alice
        .send_app_frame(&app_frame(2, b"second"))
        .await
        .unwrap();

    // The video reader asks first: the app frame before it is queued.
    let mut incoming = bob.accept_video_stream().await.unwrap();
    assert_eq!(read_video_frame(&mut incoming).await.unwrap(), frame);
    assert_eq!(bob.recv_app_frame().await.unwrap(), app_frame(1, b"first"));
    assert_eq!(bob.recv_app_frame().await.unwrap(), app_frame(2, b"second"));
}

/// Rule 17 / P-FORWARD-COMPAT: a stream of a type this build does not know
/// goes to the frame reader, which refuses it as it always did; a broken app
/// stream is skipped; the link carries on.
#[tokio::test(start_paused = true)]
async fn an_unknown_stream_type_and_a_broken_app_stream_leave_the_link_up() {
    let fixture = Fixture::new();
    let (alice, bob) = fixture.open_link().await;
    let mut newer = b"HZZ9".to_vec();
    newer.extend_from_slice(&[0x2a; 200]);
    alice.send_app_stream_bytes(&newer).await.unwrap();
    let mut broken = hub_core::app_realtime::APP_REALTIME_STREAM_MAGIC.to_vec();
    broken.extend_from_slice(&u32::MAX.to_be_bytes());
    alice.send_app_stream_bytes(&broken).await.unwrap();
    alice.send_app_frame(&app_frame(3, b"after")).await.unwrap();

    let mut unknown = bob.accept_video_stream().await.unwrap();
    assert!(matches!(
        read_video_frame(&mut unknown).await,
        Err(VideoFrameIoError::Frame(_))
    ));
    assert_eq!(bob.recv_app_frame().await.unwrap(), app_frame(3, b"after"));
    let frame = video_frame(1, 100);
    let mut stream = alice.open_video_stream().await.unwrap();
    write_video_frame(&mut stream, &frame).await.unwrap();
    let mut incoming = bob.accept_video_stream().await.unwrap();
    assert_eq!(read_video_frame(&mut incoming).await.unwrap(), frame);
}
