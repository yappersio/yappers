use data_encoding::HEXLOWER;
use hub_core::{
    audio::{AudioCodecProfile, AudioParticipant, AudioScope, AudioScopeKind, AudioSessionContext},
    audio_session::{
        AudioSessionHello, AudioSessionHelloTranscript, AudioSessionParameters,
        AudioSessionParticipantBinding, AudioSessionRole,
    },
    bounded::BoundedVec,
    governance::GovernanceRefs,
    ids::{AccountId, AudioSessionId, IrohEndpointId, MailboxInboxId, PacketId},
    limits::{
        AUDIO_CHANNELS, AUDIO_FRAME_DURATION_MS, AUDIO_MAX_BITRATE_BPS, AUDIO_MIN_BITRATE_BPS,
        AUDIO_SAMPLE_RATE_HZ,
    },
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, ManifestIdBody, TransportBindingUnsigned,
        derive_manifest_id,
    },
    wire::{
        AudioAdmissionSecret, AudioSessionNonce, Ed25519PublicKey, Ed25519Signature, WireVersion,
        derive_audio_admission_capability_id,
    },
};
use hub_crypto::{
    AudioSessionExporterSecret, CryptoError, DeviceKeyBundle, EntropyError, EntropySource,
    audio_session_exporter_context, bind_audio_session_exporter, create_audio_session_proof,
    verify_audio_session_proof,
};

const ACCEPTED_AT_MS: u64 = 50_000;
const MAX_DURATION_MS: u64 = 120_000;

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
}

impl Fixture {
    fn new() -> Self {
        let offerer = DeviceKeyBundle::generate(3, &mut MarkerEntropy(20)).unwrap();
        let answerer = DeviceKeyBundle::generate(7, &mut MarkerEntropy(40)).unwrap();
        let offerer_manifest = build_manifest(AccountId::from_bytes([1; 32]), 4, &offerer, 11, 12);
        let answerer_manifest =
            build_manifest(AccountId::from_bytes([2; 32]), 8, &answerer, 22, 23);
        Self {
            offerer,
            answerer,
            offerer_manifest,
            answerer_manifest,
        }
    }

    fn parameters(&self) -> AudioSessionParameters {
        let offerer = participant(&self.offerer_manifest);
        let answerer = participant(&self.answerer_manifest);
        AudioSessionParameters {
            context: AudioSessionContext {
                session_id: AudioSessionId::from_bytes([3; 16]),
                offerer: offerer.participant,
                answerer: answerer.participant,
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
                max_duration_ms: MAX_DURATION_MS,
            },
            offer_packet_id: PacketId::from_bytes([4; 32]),
            admission_capability_id: derive_audio_admission_capability_id(&admission_secret()),
            offerer,
            answerer,
            selected_bitrate_bps: 24_000,
            transport_epoch: 2,
            accepted_at_ms: ACCEPTED_AT_MS,
            absolute_deadline_ms: ACCEPTED_AT_MS + MAX_DURATION_MS,
        }
    }

    fn hello_transcript(&self) -> AudioSessionHelloTranscript {
        hello_transcript(self.parameters())
    }
}

#[test]
fn both_roles_bind_exact_manifest_transcript_exporter_and_role() {
    let fixture = Fixture::new();
    let parameters = fixture.parameters();
    let exporter = session_exporter(70);
    let transcript = bind_audio_session_exporter(fixture.hello_transcript(), &exporter).unwrap();

    let initiator = create_audio_session_proof(
        &fixture.offerer,
        &fixture.offerer_manifest,
        parameters,
        &transcript,
        AudioSessionRole::INITIATOR,
        &exporter,
        Some(&admission_secret()),
    )
    .unwrap();
    let responder = create_audio_session_proof(
        &fixture.answerer,
        &fixture.answerer_manifest,
        parameters,
        &transcript,
        AudioSessionRole::RESPONDER,
        &exporter,
        None,
    )
    .unwrap();

    assert_eq!(
        initiator.unsigned.admission_secret,
        Some(admission_secret())
    );
    assert_eq!(responder.unsigned.admission_secret, None);
    verify_audio_session_proof(
        parameters,
        &transcript,
        AudioSessionRole::INITIATOR,
        &exporter,
        &fixture.offerer_manifest,
        &initiator,
    )
    .unwrap();
    verify_audio_session_proof(
        parameters,
        &transcript,
        AudioSessionRole::RESPONDER,
        &exporter,
        &fixture.answerer_manifest,
        &responder,
    )
    .unwrap();

    assert_eq!(
        verify_audio_session_proof(
            parameters,
            &transcript,
            AudioSessionRole::RESPONDER,
            &exporter,
            &fixture.answerer_manifest,
            &initiator,
        )
        .unwrap_err(),
        CryptoError::InvalidProtocolBody
    );
    assert_eq!(
        create_audio_session_proof(
            &fixture.answerer,
            &fixture.answerer_manifest,
            parameters,
            &transcript,
            AudioSessionRole::RESPONDER,
            &exporter,
            Some(&admission_secret()),
        )
        .unwrap_err(),
        CryptoError::InvalidProtocolBody
    );
}

#[test]
fn exporter_and_admission_secrets_are_redacted_and_enforced() {
    assert_eq!(
        AudioSessionExporterSecret::try_from_bytes([0; 32]).unwrap_err(),
        CryptoError::InvalidProtocolBody
    );
    let fixture = Fixture::new();
    let parameters = fixture.parameters();
    let exporter = session_exporter(70);
    assert_eq!(
        format!("{exporter:?}"),
        "AudioSessionExporterSecret([REDACTED])"
    );
    let transcript = bind_audio_session_exporter(fixture.hello_transcript(), &exporter).unwrap();
    let proof = create_audio_session_proof(
        &fixture.offerer,
        &fixture.offerer_manifest,
        parameters,
        &transcript,
        AudioSessionRole::INITIATOR,
        &exporter,
        Some(&admission_secret()),
    )
    .unwrap();

    assert_eq!(
        verify_audio_session_proof(
            parameters,
            &transcript,
            AudioSessionRole::INITIATOR,
            &session_exporter(71),
            &fixture.offerer_manifest,
            &proof,
        )
        .unwrap_err(),
        CryptoError::InvalidProtocolBody
    );
    assert_eq!(
        create_audio_session_proof(
            &fixture.offerer,
            &fixture.offerer_manifest,
            parameters,
            &transcript,
            AudioSessionRole::INITIATOR,
            &exporter,
            Some(&AudioAdmissionSecret::from_bytes([0x99; 32])),
        )
        .unwrap_err(),
        CryptoError::SelectorMismatch
    );

    let mut wrong_secret = proof;
    wrong_secret.unsigned.admission_secret = Some(AudioAdmissionSecret::from_bytes([0x99; 32]));
    assert_eq!(
        verify_audio_session_proof(
            parameters,
            &transcript,
            AudioSessionRole::INITIATOR,
            &exporter,
            &fixture.offerer_manifest,
            &wrong_secret,
        )
        .unwrap_err(),
        CryptoError::InvalidProtocolBody
    );
}

#[test]
fn proof_rejects_wrong_key_signature_device_and_manifest() {
    let fixture = Fixture::new();
    let parameters = fixture.parameters();
    let exporter = session_exporter(70);
    let transcript = bind_audio_session_exporter(fixture.hello_transcript(), &exporter).unwrap();
    let proof = create_audio_session_proof(
        &fixture.offerer,
        &fixture.offerer_manifest,
        parameters,
        &transcript,
        AudioSessionRole::INITIATOR,
        &exporter,
        Some(&admission_secret()),
    )
    .unwrap();

    let mut wrong_key = proof;
    wrong_key.signing_public_key = Ed25519PublicKey::from_bytes([0x77; 32]);
    assert_eq!(
        verify_audio_session_proof(
            parameters,
            &transcript,
            AudioSessionRole::INITIATOR,
            &exporter,
            &fixture.offerer_manifest,
            &wrong_key,
        )
        .unwrap_err(),
        CryptoError::InvalidProtocolBody
    );

    let mut forged = proof;
    forged.device_signature = Ed25519Signature::from_bytes([0xa5; 64]);
    assert_eq!(
        verify_audio_session_proof(
            parameters,
            &transcript,
            AudioSessionRole::INITIATOR,
            &exporter,
            &fixture.offerer_manifest,
            &forged,
        )
        .unwrap_err(),
        CryptoError::InvalidSignature
    );

    let other_device = DeviceKeyBundle::generate(3, &mut MarkerEntropy(80)).unwrap();
    assert_eq!(
        create_audio_session_proof(
            &other_device,
            &fixture.offerer_manifest,
            parameters,
            &transcript,
            AudioSessionRole::INITIATOR,
            &exporter,
            Some(&admission_secret()),
        )
        .unwrap_err(),
        CryptoError::SigningIdentityMismatch
    );

    let wrong_manifest = build_manifest(
        fixture.offerer_manifest.id_body.account_id,
        fixture.offerer_manifest.id_body.generation + 1,
        &fixture.offerer,
        11,
        12,
    );
    assert_eq!(
        verify_audio_session_proof(
            parameters,
            &transcript,
            AudioSessionRole::INITIATOR,
            &exporter,
            &wrong_manifest,
            &proof,
        )
        .unwrap_err(),
        CryptoError::SelectorMismatch
    );
}

#[test]
fn manifest_binding_rejects_wrong_device_generation_endpoint_and_addressing() {
    let fixture = Fixture::new();
    let exporter = session_exporter(70);

    let mut cases = Vec::new();
    let mut wrong_device = fixture.parameters();
    wrong_device.context.offerer.device_id = hub_core::ids::DeviceId::from_bytes([0x61; 32]);
    wrong_device.offerer.participant = wrong_device.context.offerer;
    cases.push(wrong_device);

    let mut wrong_generation = fixture.parameters();
    wrong_generation.context.offerer.device_generation += 1;
    wrong_generation.offerer.participant = wrong_generation.context.offerer;
    cases.push(wrong_generation);

    let mut wrong_endpoint = fixture.parameters();
    wrong_endpoint.offerer.endpoint_id = IrohEndpointId::from_bytes([0x62; 32]);
    cases.push(wrong_endpoint);

    let mut wrong_addressing = fixture.parameters();
    wrong_addressing.offerer.addressing_generation += 1;
    cases.push(wrong_addressing);

    for parameters in cases {
        let transcript =
            bind_audio_session_exporter(hello_transcript(parameters), &exporter).unwrap();
        assert_eq!(
            create_audio_session_proof(
                &fixture.offerer,
                &fixture.offerer_manifest,
                parameters,
                &transcript,
                AudioSessionRole::INITIATOR,
                &exporter,
                Some(&admission_secret()),
            )
            .unwrap_err(),
            CryptoError::SelectorMismatch
        );
    }

    let mut tampered_manifest = build_manifest(
        fixture.offerer_manifest.id_body.account_id,
        fixture.offerer_manifest.id_body.generation,
        &fixture.offerer,
        11,
        12,
    );
    let mut active_devices = tampered_manifest
        .id_body
        .active_devices
        .clone()
        .into_inner();
    active_devices[0].transport_binding.device_signature = Ed25519Signature::from_bytes([0xa5; 64]);
    tampered_manifest.id_body.active_devices = ActiveDevices::new(active_devices).unwrap();
    tampered_manifest.manifest_id = derive_manifest_id(&tampered_manifest.id_body).unwrap();
    let mut parameters = fixture.parameters();
    parameters.context.offerer.manifest_id = tampered_manifest.manifest_id;
    parameters.offerer.participant = parameters.context.offerer;
    let transcript = bind_audio_session_exporter(hello_transcript(parameters), &exporter).unwrap();
    assert_eq!(
        create_audio_session_proof(
            &fixture.offerer,
            &tampered_manifest,
            parameters,
            &transcript,
            AudioSessionRole::INITIATOR,
            &exporter,
            Some(&admission_secret()),
        )
        .unwrap_err(),
        CryptoError::InvalidSignature
    );
}

#[test]
fn exporter_context_transcript_and_signature_golden_are_stable() {
    let fixture = Fixture::new();
    let parameters = fixture.parameters();
    let hello = fixture.hello_transcript();
    let exporter = session_exporter(70);
    let context = audio_session_exporter_context(&hello).unwrap();
    let transcript = bind_audio_session_exporter(hello, &exporter).unwrap();
    let proof = create_audio_session_proof(
        &fixture.offerer,
        &fixture.offerer_manifest,
        parameters,
        &transcript,
        AudioSessionRole::INITIATOR,
        &exporter,
        Some(&admission_secret()),
    )
    .unwrap();

    assert_eq!(
        HEXLOWER.encode(&context),
        "7a75cbee4fd1e16fe12ef83f21a25f56db35127cf08ed94aec7be0e331e4414c"
    );
    assert_eq!(
        HEXLOWER.encode(transcript.tls_exporter_digest.as_bytes()),
        "39860f8fafbde73f109b2d0b4edce545a49db215156ff8b850bb525683806bf7"
    );
    assert_eq!(
        HEXLOWER.encode(transcript.transcript_id().unwrap().as_bytes()),
        "5261e40100f81e5aadc850313ffee4f44250a01e6de383b05697665b1facf962"
    );
    assert_eq!(
        HEXLOWER.encode(proof.device_signature.as_bytes()),
        "57001d2828f14e29a04d503245f8b45fe9368725d024bf3cfe493ce319517ecf24a4ae27e3aaf78939e409221a25fa1244890420c2fce8350f5d0bf4873e5d06"
    );
}

fn hello_transcript(parameters: AudioSessionParameters) -> AudioSessionHelloTranscript {
    let hello = |role, nonce| AudioSessionHello {
        version: WireVersion::new(),
        role,
        parameters,
        connection_nonce: AudioSessionNonce::from_bytes([nonce; 32]),
    };
    AudioSessionHelloTranscript {
        version: WireVersion::new(),
        initiator_hello: hello(AudioSessionRole::INITIATOR, 6),
        responder_hello: hello(AudioSessionRole::RESPONDER, 7),
    }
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
        endpoint_id: device.transport_binding.unsigned.iroh_endpoint_id,
        addressing_generation: device.transport_binding.unsigned.addressing_generation,
    }
}

fn admission_secret() -> AudioAdmissionSecret {
    AudioAdmissionSecret::from_bytes([0x55; 32])
}

fn session_exporter(marker: u8) -> AudioSessionExporterSecret {
    AudioSessionExporterSecret::try_from_bytes([marker; 32]).unwrap()
}

fn build_manifest(
    account_id: AccountId,
    manifest_generation: u32,
    device: &DeviceKeyBundle,
    endpoint_marker: u8,
    addressing_generation: u32,
) -> DeviceManifest {
    let transport_binding = device
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([endpoint_marker; 32]),
            addressing_generation,
            direct_addresses: BoundedVec::new(Vec::new()).unwrap(),
            relay_urls: BoundedVec::new(Vec::new()).unwrap(),
        })
        .unwrap();
    let id_body = ManifestIdBody {
        version: WireVersion::new(),
        account_id,
        generation: manifest_generation,
        governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
        active_devices: ActiveDevices::new(vec![ActiveDeviceEntry {
            device_id: device.device_id(),
            device_generation: device.generation(),
            signing_public_key: device.signing_key().public_key(),
            encryption_public_key: device.encryption_key().public_key(),
            transport_binding,
        }])
        .unwrap(),
        mailbox_inbox_id: MailboxInboxId::from_bytes([9; 32]),
    };
    DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&id_body).unwrap(),
        id_body,
    }
}
