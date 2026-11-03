use super::*;

fn completed(
    cache: &AudioHandshakeReplayCache,
    account: u8,
    device: u8,
    nonce: u16,
    expiry: u64,
) -> Result<(), AudioHandshakeError> {
    let mut bytes = [0; 32];
    bytes[..2].copy_from_slice(&nonce.to_le_bytes());
    let key = (
        AudioSessionId::from_bytes([1; 16]),
        IrohEndpointId::from_bytes([device; 32]),
        AudioSessionNonce::from_bytes(bytes),
    );
    let hello = hello(account, key);
    cache.reserve(hello, key.1, 1)?.commit(expiry, 1)
}

#[test]
fn completed_rings_from_one_multidevice_account_leave_room_for_another_contact() {
    let cache = AudioHandshakeReplayCache::new();
    let mut accepted = 0;
    // Busy/Decline happens after this commit and must not release a valid guard.
    for nonce in 1..=256 {
        for device in 1..=16 {
            match completed(&cache, 1, device, nonce, 300_000) {
                Ok(()) => accepted += 1,
                Err(AudioHandshakeError::ReplayState) => {}
                result => panic!("unexpected commit: {result:?}"),
            }
        }
    }
    assert_eq!(accepted, AUTHENTICATED_REPLAYS_PER_ACCOUNT);
    completed(&cache, 2, 17, 1, 86_400_000).unwrap();
    assert!(matches!(
        completed(&cache, 1, 1, 1, 300_000),
        Err(AudioHandshakeError::Replay)
    ));
    assert!(matches!(
        completed(&cache, 2, 17, 1, 86_400_000),
        Err(AudioHandshakeError::Replay)
    ));
    let mut entries = cache.entries.lock().unwrap();
    assert!(entries.pending.is_empty());
    assert_eq!(entries.authenticated.len(), accepted + 1);
    prune(&mut entries, 300_000);
    assert_eq!(
        entries.authenticated.len(),
        accepted + 1,
        "inclusive admission boundary"
    );
    prune(&mut entries, 300_001);
    assert_eq!(
        entries.authenticated.len(),
        1,
        "ring guards expire, established guard remains"
    );
}

fn hello(account: u8, key: ReplayKey) -> AudioSessionHello {
    use hub_core::{
        audio::{
            AudioCodecProfile, AudioParticipant, AudioScope, AudioScopeKind, AudioSessionContext,
        },
        audio_session::{AudioSessionParameters, AudioSessionParticipantBinding},
        ids::{CapabilityId, DeviceId, ManifestId, PacketId},
    };
    let participant = AudioParticipant {
        account_id: AccountId::from_bytes([account; 32]),
        device_id: DeviceId::from_bytes(key.1.into_bytes()),
        device_generation: 1,
        manifest_id: ManifestId::from_bytes([1; 32]),
    };
    let binding = AudioSessionParticipantBinding {
        participant,
        endpoint_id: key.1,
    };
    let answerer = AudioSessionParticipantBinding {
        participant: AudioParticipant {
            account_id: AccountId::from_bytes([99; 32]),
            ..participant
        },
        endpoint_id: IrohEndpointId::from_bytes([99; 32]),
    };
    AudioSessionHello {
        ext: Default::default(),
        version: WireVersion::new(),
        role: AudioSessionRole::INITIATOR,
        connection_nonce: key.2,
        parameters: AudioSessionParameters {
            context: AudioSessionContext {
                session_id: key.0,
                offerer: participant,
                answerer: answerer.participant,
                scope: AudioScope {
                    kind: AudioScopeKind::DIRECT,
                    room_id: None,
                    room_authority: None,
                },
                codec_profile: AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS,
                channels: 1,
                sample_rate_hz: 48_000,
                frame_duration_ms: 20,
                min_bitrate_bps: 16_000,
                max_bitrate_bps: 64_000,
                max_duration_ms: 86_400_000,
            },
            offer_packet_id: PacketId::from_bytes([1; 32]),
            admission_capability_id: CapabilityId::from_bytes([1; 32]),
            offerer: binding,
            answerer,
            selected_bitrate_bps: 24_000,
            transport_epoch: 1,
            accepted_at_ms: 0,
            absolute_deadline_ms: 86_400_000,
        },
    }
}
