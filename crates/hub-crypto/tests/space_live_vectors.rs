//! Golden vectors for the signed live states and the Space session handshake (freeze W6).

use ed25519_dalek::Signer;
use hub_core::{
    codec::encode_canonical_body,
    domain::{ProfileDisplayName, ProfileText},
    domains::{SignatureDomain, signature_preimage},
    governance::GovernanceRefs,
    ids::{
        AccountId, IrohEndpointId, ManifestId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId,
    },
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, ManifestIdBody, derive_manifest_id,
    },
    presence_state::{PresenceFlags, PresenceIncarnation, PresenceStateUnsigned},
    profile_card::{ProfileCardExt, ProfileCardUnsigned},
    room_join_link::{
        RoomJoinLinkPossession, RoomJoinLinkRequestStatement, SignedRoomJoinLinkRequest,
    },
    room_member_profile_card::{MemberCardExt, RoomMemberProfileCardUnsigned},
    room_scope::{RoomScopeIdBody, RoomScopeKind},
    room_scoped_poll::{
        PollDefinitionSealHeader, PollDefinitionStateExt, PollEndStateExt, PollVoteSealHeader,
        PollVoteStateExt, RoomScopedPollDefinitionStateUnsigned, RoomScopedPollEndStateUnsigned,
        RoomScopedPollVoteStateUnsigned, SealedPollDefinition, SealedPollVote, definition_seal_aad,
        vote_seal_aad,
    },
    room_scoped_reaction::{ReactionStateExt, RoomScopedReactionStateUnsigned, SealedReactionSet},
    room_scoped_session::{
        RoomScopedFrame, RoomScopedFrameKind, RoomScopedHeadsList, RoomScopedProofUnsigned,
        RoomScopedSessionRole, RoomScopedSessionScopes, RoomScopedWantedCard,
        RoomScopedWantedCards, derive_room_scoped_session_transcript_digest,
    },
    typing_signal::{TypingFlags, TypingSignalUnsigned},
    voice_state::{VoiceJoinId, VoiceStateFlags, VoiceStateUnsigned},
    wire::{
        Ed25519Signature, RoomScopedSessionExporterBinding, RoomScopedSessionNonce, WireVersion,
    },
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, verify_presence_state_signature,
    verify_profile_card, verify_room_member_profile_card, verify_room_scoped_poll_definition_state,
    verify_room_scoped_poll_end_state, verify_room_scoped_poll_vote_state,
    verify_room_scoped_reaction_state, verify_typing_signal_signature,
    verify_voice_state_signature,
};

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

const fn id(marker: u8) -> [u8; 32] {
    [marker; 32]
}

fn time(n: u64) -> u64 {
    1_700_000_000_000 + n
}

fn scope() -> RoomScopeIdBody {
    RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::SPACE_GOVERNANCE,
        room_id: RoomId::from_bytes(id(1)),
        channel_id: None,
        subject_account_id: None,
        authority_grant_id: None,
    }
}

fn manifest(device: &DeviceKeyBundle) -> DeviceManifest {
    let id_body = ManifestIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: AccountId::from_bytes(id(3)),
        generation: 1,
        governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
        active_devices: ActiveDevices::new(vec![ActiveDeviceEntry {
            device_id: device.device_id(),
            device_generation: device.generation(),
            signing_public_key: device.signing_key().public_key(),
            encryption_public_key: device.encryption_key().public_key(),
            iroh_endpoint_id: IrohEndpointId::from_bytes(id(13)),
        }])
        .unwrap(),
    };
    DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&id_body).unwrap(),
        id_body,
    }
}

fn unsigned_at<T>(value: &T, domain: SignatureDomain) -> (Vec<u8>, Vec<u8>)
where
    T: hub_core::codec::CanonicalBody,
{
    let bytes = encode_canonical_body(value).unwrap();
    let preimage = signature_preimage(domain, &bytes).unwrap();
    (bytes, preimage)
}

fn signed_at<T>(
    signing: &ed25519_dalek::SigningKey,
    value: &T,
    domain: SignatureDomain,
) -> (Vec<u8>, Vec<u8>, Vec<u8>)
where
    T: hub_core::codec::CanonicalBody,
{
    let (bytes, preimage) = unsigned_at(value, domain);
    let signature = signing.sign(&preimage).to_bytes().to_vec();
    (bytes, preimage, signature)
}

fn presence(device: &DeviceKeyBundle) -> PresenceStateUnsigned {
    PresenceStateUnsigned {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes(id(1)),
        account_id: AccountId::from_bytes(id(3)),
        device_id: device.device_id(),
        device_generation: device.generation(),
        incarnation: PresenceIncarnation::from_bytes([16; 16]),
        sequence: 1,
        flags: PresenceFlags::NONE,
        created_at_ms: time(1),
        ext: Default::default(),
    }
}

fn voice(device: &DeviceKeyBundle) -> VoiceStateUnsigned {
    VoiceStateUnsigned {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes(id(1)),
        channel_id: RoomChannelId::from_bytes(id(2)),
        account_id: AccountId::from_bytes(id(3)),
        device_id: device.device_id(),
        device_generation: device.generation(),
        join_id: VoiceJoinId::from_bytes([20; 16]),
        sequence: 1,
        flags: VoiceStateFlags::NONE,
        created_at_ms: time(2),
        ext: Default::default(),
    }
}

fn typing(device: &DeviceKeyBundle) -> TypingSignalUnsigned {
    TypingSignalUnsigned {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes(id(1)),
        channel_id: RoomChannelId::from_bytes(id(2)),
        account_id: AccountId::from_bytes(id(3)),
        device_id: device.device_id(),
        device_generation: device.generation(),
        flags: TypingFlags::NONE,
        created_at_ms: time(3),
        ext: Default::default(),
    }
}

fn reaction(device: &DeviceKeyBundle) -> RoomScopedReactionStateUnsigned {
    RoomScopedReactionStateUnsigned {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes(id(1)),
        channel_id: RoomChannelId::from_bytes(id(2)),
        target_create_operation_id: RoomOperationId::from_bytes(id(8)),
        reactor_account_id: AccountId::from_bytes(id(3)),
        membership_operation_id: RoomOperationId::from_bytes(id(4)),
        device_id: device.device_id(),
        device_generation: device.generation(),
        revision: 1,
        sealed: SealedReactionSet {
            nonce: [21; 24],
            ciphertext: hub_core::bounded::BoundedBytes::new(vec![0x5a; 32]).unwrap(),
        },
        ext: ReactionStateExt::default(),
    }
}

const POLL_DEFINITION_HEADER: PollDefinitionSealHeader = PollDefinitionSealHeader {
    room_id: RoomId::from_bytes(id(1)),
    channel_id: RoomChannelId::from_bytes(id(2)),
    target_create_operation_id: RoomOperationId::from_bytes(id(8)),
    author_account_id: AccountId::from_bytes(id(3)),
};

const POLL_VOTE_HEADER: PollVoteSealHeader = PollVoteSealHeader {
    room_id: RoomId::from_bytes(id(1)),
    channel_id: RoomChannelId::from_bytes(id(2)),
    target_create_operation_id: RoomOperationId::from_bytes(id(8)),
    voter_account_id: AccountId::from_bytes(id(3)),
};

fn poll_definition(device: &DeviceKeyBundle) -> RoomScopedPollDefinitionStateUnsigned {
    RoomScopedPollDefinitionStateUnsigned {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes(id(1)),
        channel_id: RoomChannelId::from_bytes(id(2)),
        target_create_operation_id: RoomOperationId::from_bytes(id(8)),
        author_account_id: AccountId::from_bytes(id(3)),
        membership_operation_id: RoomOperationId::from_bytes(id(4)),
        device_id: device.device_id(),
        device_generation: device.generation(),
        sealed: SealedPollDefinition {
            nonce: [22; 24],
            ciphertext: hub_core::bounded::BoundedBytes::new(vec![0x5b; 32]).unwrap(),
        },
        ext: PollDefinitionStateExt::default(),
    }
}

fn poll_vote(device: &DeviceKeyBundle) -> RoomScopedPollVoteStateUnsigned {
    RoomScopedPollVoteStateUnsigned {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes(id(1)),
        channel_id: RoomChannelId::from_bytes(id(2)),
        target_create_operation_id: RoomOperationId::from_bytes(id(8)),
        voter_account_id: AccountId::from_bytes(id(3)),
        membership_operation_id: RoomOperationId::from_bytes(id(4)),
        device_id: device.device_id(),
        device_generation: device.generation(),
        revision: 1,
        voted_at_ms: time(7),
        sealed: SealedPollVote {
            nonce: [23; 24],
            ciphertext: hub_core::bounded::BoundedBytes::new(vec![0x5c; 32]).unwrap(),
        },
        ext: PollVoteStateExt::default(),
    }
}

fn poll_end(device: &DeviceKeyBundle) -> RoomScopedPollEndStateUnsigned {
    RoomScopedPollEndStateUnsigned {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes(id(1)),
        channel_id: RoomChannelId::from_bytes(id(2)),
        target_create_operation_id: RoomOperationId::from_bytes(id(8)),
        author_account_id: AccountId::from_bytes(id(3)),
        membership_operation_id: RoomOperationId::from_bytes(id(4)),
        device_id: device.device_id(),
        device_generation: device.generation(),
        ended_at_ms: time(8),
        ext: PollEndStateExt::default(),
    }
}

fn member_card(
    device: &DeviceKeyBundle,
    manifest: &DeviceManifest,
) -> RoomMemberProfileCardUnsigned {
    RoomMemberProfileCardUnsigned {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes(id(1)),
        account_id: AccountId::from_bytes(id(3)),
        manifest_id: manifest.manifest_id,
        manifest_generation: manifest.id_body.generation,
        signer_device_id: device.device_id(),
        signer_device_generation: device.generation(),
        signer_public_key: device.signing_key().public_key(),
        profile_revision: 7,
        display_name: ProfileDisplayName::new("Ada".to_owned()).unwrap(),
        issued_at_ms: time(4),
        ext: MemberCardExt::default(),
    }
}

fn profile_card(device: &DeviceKeyBundle, manifest: &DeviceManifest) -> ProfileCardUnsigned {
    ProfileCardUnsigned {
        version: WireVersion::new(),
        account_id: AccountId::from_bytes(id(3)),
        manifest_id: manifest.manifest_id,
        manifest_generation: manifest.id_body.generation,
        signer_device_id: device.device_id(),
        signer_device_generation: device.generation(),
        signer_public_key: device.signing_key().public_key(),
        profile_revision: 7,
        display_name: ProfileDisplayName::new("Ada".to_owned()).unwrap(),
        about: Some(ProfileText::new("math and machines".to_owned()).unwrap()),
        status: None,
        issued_at_ms: time(5),
        ext: ProfileCardExt::default(),
    }
}

fn hello(
    device: &DeviceKeyBundle,
    account: u8,
    nonce: [u8; 32],
    issued: u64,
) -> hub_core::room_scoped_session::RoomScopedHello {
    hub_core::room_scoped_session::RoomScopedHello {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes(id(1)),
        account_id: AccountId::from_bytes(id(account)),
        device_id: device.device_id(),
        device_generation: device.generation(),
        manifest_id: ManifestId::from_bytes(id(6)),
        device_signing_public_key: device.signing_key().public_key(),
        requested_scopes: RoomScopedSessionScopes::new(vec![scope()]).unwrap(),
        nonce: RoomScopedSessionNonce::from_bytes(nonce),
        issued_at_ms: issued,
        expires_at_ms: issued + 20_000,
        ext: Default::default(),
    }
}

struct SignedVector {
    name: &'static str,
    domain: SignatureDomain,
    verifying_key: [u8; 32],
    body: Vec<u8>,
    preimage: Vec<u8>,
    signature: Vec<u8>,
}

fn signed_vector<T>(
    name: &'static str,
    signing: &ed25519_dalek::SigningKey,
    value: &T,
    domain: SignatureDomain,
) -> SignedVector
where
    T: hub_core::codec::CanonicalBody,
{
    let (body, preimage, signature) = signed_at(signing, value, domain);
    SignedVector {
        name,
        domain,
        verifying_key: signing.verifying_key().to_bytes(),
        body,
        preimage,
        signature,
    }
}

fn product_signed_vector<T>(
    name: &'static str,
    unsigned: &T,
    signature: Ed25519Signature,
    verifying_key: [u8; 32],
    domain: SignatureDomain,
) -> SignedVector
where
    T: hub_core::codec::CanonicalBody,
{
    let body = encode_canonical_body(unsigned).unwrap();
    let preimage = signature_preimage(domain, &body).unwrap();
    SignedVector {
        name,
        domain,
        verifying_key,
        body,
        preimage,
        signature: signature.as_bytes().to_vec(),
    }
}

struct GoldenVectors {
    signed: Vec<SignedVector>,
    plain: Vec<(&'static str, Vec<u8>)>,
}

fn build_vectors() -> GoldenVectors {
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(5)).unwrap();
    let other = DeviceKeyBundle::generate(1, &mut PatternEntropy(6)).unwrap();
    let link_key = ed25519_dalek::SigningKey::from_bytes(&[0x42; 32]);
    let mut signed = Vec::new();
    let mut plain = Vec::new();

    // Signed live records: body, preimage, signature.
    let manifest = manifest(&device);
    let signed_presence = device.sign_presence_state(presence(&device)).unwrap();
    verify_presence_state_signature(device.signing_key().public_key(), &signed_presence).unwrap();
    let signed_voice = device.sign_voice_state(voice(&device)).unwrap();
    verify_voice_state_signature(device.signing_key().public_key(), &signed_voice).unwrap();
    let signed_typing = device.sign_typing_signal(typing(&device)).unwrap();
    verify_typing_signal_signature(device.signing_key().public_key(), &signed_typing).unwrap();
    let signed_reaction = device
        .sign_room_scoped_reaction_state(reaction(&device))
        .unwrap();
    verify_room_scoped_reaction_state(&signed_reaction, &manifest).unwrap();
    let signed_poll_definition = device
        .sign_room_scoped_poll_definition_state(poll_definition(&device))
        .unwrap();
    verify_room_scoped_poll_definition_state(&signed_poll_definition, &manifest).unwrap();
    let signed_poll_vote = device
        .sign_room_scoped_poll_vote_state(poll_vote(&device))
        .unwrap();
    verify_room_scoped_poll_vote_state(&signed_poll_vote, &manifest).unwrap();
    let signed_poll_end = device
        .sign_room_scoped_poll_end_state(poll_end(&device))
        .unwrap();
    verify_room_scoped_poll_end_state(&signed_poll_end, &manifest).unwrap();
    let signed_member_card = device
        .sign_room_member_profile_card(member_card(&device, &manifest))
        .unwrap();
    verify_room_member_profile_card(&signed_member_card, &manifest).unwrap();
    let signed_profile_card = device
        .sign_profile_card(profile_card(&device, &manifest))
        .unwrap();
    verify_profile_card(&signed_profile_card, &manifest).unwrap();
    let device_key = *device.signing_key().public_key().as_bytes();
    signed.extend([
        product_signed_vector(
            "PRESENCE_STATE",
            &signed_presence.unsigned,
            signed_presence.device_signature,
            device_key,
            SignatureDomain::PresenceState,
        ),
        product_signed_vector(
            "VOICE_STATE",
            &signed_voice.unsigned,
            signed_voice.device_signature,
            device_key,
            SignatureDomain::VoiceState,
        ),
        product_signed_vector(
            "TYPING_SIGNAL",
            &signed_typing.unsigned,
            signed_typing.device_signature,
            device_key,
            SignatureDomain::TypingSignal,
        ),
        product_signed_vector(
            "REACTION_STATE",
            &signed_reaction.unsigned,
            signed_reaction.device_signature,
            device_key,
            SignatureDomain::RoomScopedReactionState,
        ),
        product_signed_vector(
            "POLL_DEFINITION_STATE",
            &signed_poll_definition.unsigned,
            signed_poll_definition.device_signature,
            device_key,
            SignatureDomain::RoomScopedPollDefinitionState,
        ),
        product_signed_vector(
            "POLL_VOTE_STATE",
            &signed_poll_vote.unsigned,
            signed_poll_vote.device_signature,
            device_key,
            SignatureDomain::RoomScopedPollVoteState,
        ),
        product_signed_vector(
            "POLL_END_STATE",
            &signed_poll_end.unsigned,
            signed_poll_end.device_signature,
            device_key,
            SignatureDomain::RoomScopedPollEndState,
        ),
        product_signed_vector(
            "MEMBER_PROFILE_CARD",
            &signed_member_card.unsigned,
            signed_member_card.device_signature,
            device_key,
            SignatureDomain::RoomMemberProfileCard,
        ),
        product_signed_vector(
            "PROFILE_CARD",
            &signed_profile_card.unsigned,
            signed_profile_card.device_signature,
            device_key,
            SignatureDomain::ProfileCard,
        ),
    ]);
    plain.push(("REACTION_SEAL_AAD", reaction(&device).seal_aad()));
    plain.push((
        "POLL_DEFINITION_SEAL_AAD",
        definition_seal_aad(
            &POLL_DEFINITION_HEADER,
            device.device_id(),
            device.generation(),
        ),
    ));
    plain.push((
        "POLL_VOTE_SEAL_AAD",
        vote_seal_aad(
            &POLL_VOTE_HEADER,
            device.device_id(),
            device.generation(),
            1,
            time(7),
        ),
    ));

    // Session handshake: hellos are unsigned, so only their bodies are pinned.
    let initiator = hello(&device, 3, id(10), time(6));
    let responder = hello(&other, 4, id(11), time(7));
    plain.push((
        "ROOM_SCOPED_HELLO_INITIATOR",
        encode_canonical_body(&initiator).unwrap(),
    ));
    plain.push((
        "ROOM_SCOPED_HELLO_RESPONDER",
        encode_canonical_body(&responder).unwrap(),
    ));
    let transcript = hub_core::room_scoped_session::RoomScopedTranscript {
        version: WireVersion::new(),
        initiator: initiator.clone(),
        responder,
    };
    let digest = derive_room_scoped_session_transcript_digest(&transcript).unwrap();
    plain.push(("ROOM_SCOPED_TRANSCRIPT_DIGEST", digest.as_bytes().to_vec()));
    for (name, role, domain) in [
        (
            "ROOM_SCOPED_PROOF_INITIATOR",
            RoomScopedSessionRole::INITIATOR,
            SignatureDomain::RoomScopedSessionInitiatorProof,
        ),
        (
            "ROOM_SCOPED_PROOF_RESPONDER",
            RoomScopedSessionRole::RESPONDER,
            SignatureDomain::RoomScopedSessionResponderProof,
        ),
    ] {
        let proof = RoomScopedProofUnsigned {
            version: WireVersion::new(),
            role,
            transcript_digest: digest,
            exporter_binding: RoomScopedSessionExporterBinding::from_bytes(id(9)),
            ext: Default::default(),
        };
        let body = encode_canonical_body(&proof).unwrap();
        let preimage = signature_preimage(domain, &body).unwrap();
        plain.push((name, body));
        plain.push((
            Box::leak(format!("{name}_PREIMAGE").into_boxed_str()),
            preimage,
        ));
    }
    let heads = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::Heads {
            scope: scope(),
            heads: RoomScopedHeadsList::new(vec![RoomOperationId::from_bytes(id(12))]).unwrap(),
            page: 0,
        },
    };
    plain.push(("HEADS_FRAME", encode_canonical_body(&heads).unwrap()));
    let wanted = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::MemberCardsRequest {
            topic: derive_topic(),
            wanted: RoomScopedWantedCards::new(vec![RoomScopedWantedCard {
                account_id: AccountId::from_bytes(id(3)),
                held_manifest_generation: 1,
                held_revision: 7,
                held_invite_sealed_at_ms: 0,
            }])
            .unwrap(),
        },
    };
    plain.push((
        "MEMBER_CARDS_REQUEST_FRAME",
        encode_canonical_body(&wanted).unwrap(),
    ));

    // Join-link records.
    let possession = RoomJoinLinkPossession {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes(id(1)),
        link_operation_id: RoomOperationId::from_bytes(id(8)),
        transcript_digest: digest,
        ext: Default::default(),
    };
    signed.push(signed_vector(
        "JOIN_LINK_POSSESSION",
        &link_key,
        &possession,
        SignatureDomain::RoomJoinLinkPossession,
    ));
    let root = AccountMnemonic::import(
        "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
    )
    .unwrap()
    .derive_root_signing_key()
    .unwrap();
    let authorization = root
        .authorize_device(
            &device,
            hub_core::ids::IrohEndpointId::from_bytes(id(13)),
            hub_core::governance::GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    let statement = RoomJoinLinkRequestStatement {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes(id(1)),
        requester_account_id: root.account_id(),
        device_id: device.device_id(),
        device_generation: device.generation(),
        link_operation_id: RoomOperationId::from_bytes(id(8)),
        requested_at_ms: time(8),
        display_name: None,
        note: None,
        ext: Default::default(),
    };
    let request: SignedRoomJoinLinkRequest =
        hub_crypto::sign_join_link_request(&device, statement, authorization, None).unwrap();
    let statement_bytes = encode_canonical_body(&request.statement).unwrap();
    signed.push(SignedVector {
        name: "JOIN_LINK_REQUEST",
        domain: SignatureDomain::RoomJoinLinkRequest,
        verifying_key: *device.signing_key().public_key().as_bytes(),
        preimage: signature_preimage(SignatureDomain::RoomJoinLinkRequest, &statement_bytes)
            .unwrap(),
        body: statement_bytes,
        signature: request.device_signature.as_bytes().to_vec(),
    });
    plain.push((
        "JOIN_LINK_REQUEST_ENCODED",
        encode_canonical_body(&request).unwrap(),
    ));

    GoldenVectors { signed, plain }
}

fn vectors() -> Vec<(&'static str, Vec<u8>)> {
    let golden = build_vectors();
    let mut out = Vec::new();
    for entry in golden.signed {
        out.push((entry.name, entry.body));
        out.push((
            Box::leak(format!("{}_PREIMAGE", entry.name).into_boxed_str()),
            entry.preimage,
        ));
        out.push((
            Box::leak(format!("{}_SIGNATURE", entry.name).into_boxed_str()),
            entry.signature,
        ));
    }
    out.extend(golden.plain);
    out
}

fn signed_vectors() -> Vec<SignedVector> {
    build_vectors().signed
}

fn derive_topic() -> RoomScopeId {
    hub_core::room_scope::derive_room_scope_id(&scope()).unwrap()
}

fn parse_vectors(input: &str) -> std::collections::BTreeMap<&str, Vec<u8>> {
    let mut vectors = std::collections::BTreeMap::new();
    for line in input.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (name, hex) = line.split_once('=').expect("golden NAME=HEX line");
        let bytes = (0..hex.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
            .collect();
        assert!(vectors.insert(name, bytes).is_none(), "duplicate {name}");
    }
    vectors
}

const GOLDEN: &str = include_str!("../../../testdata/wire-protocol/space-live-vectors.txt");

#[test]
fn live_vectors_match_the_checked_in_file() {
    let expected = parse_vectors(GOLDEN);
    let actual = vectors();
    assert_eq!(expected.len(), actual.len(), "vector count changed");
    for (name, bytes) in actual {
        assert_eq!(expected.get(name).expect(name), &bytes, "{name}");
    }
}

#[test]
fn each_signature_fails_under_another_domain() {
    let signed = signed_vectors();
    assert_eq!(signed.len(), 11, "signed vector count changed");
    let domains = [
        SignatureDomain::PresenceState,
        SignatureDomain::VoiceState,
        SignatureDomain::TypingSignal,
        SignatureDomain::RoomScopedReactionState,
        SignatureDomain::RoomScopedPollDefinitionState,
        SignatureDomain::RoomScopedPollVoteState,
        SignatureDomain::RoomScopedPollEndState,
        SignatureDomain::RoomMemberProfileCard,
        SignatureDomain::ProfileCard,
        SignatureDomain::RoomJoinLinkPossession,
        SignatureDomain::RoomJoinLinkRequest,
    ];
    assert!(
        domains
            .iter()
            .all(|domain| signed.iter().any(|entry| entry.domain == *domain)),
        "a signed vector stopped using one of the listed domains"
    );
    for entry in &signed {
        let verifying_key = ed25519_dalek::VerifyingKey::from_bytes(&entry.verifying_key).unwrap();
        let signature_bytes: [u8; 64] = entry.signature.as_slice().try_into().unwrap();
        let signature = ed25519_dalek::Signature::from_bytes(&signature_bytes);
        assert_eq!(
            entry.preimage,
            signature_preimage(entry.domain, &entry.body).unwrap(),
            "{} is not signed over its preimage",
            entry.name
        );
        verifying_key
            .verify_strict(&entry.preimage, &signature)
            .unwrap_or_else(|_| panic!("{} does not verify in its own domain", entry.name));
        for &domain in &domains {
            if domain == entry.domain {
                continue;
            }
            let other_preimage = signature_preimage(domain, &entry.body).unwrap();
            assert!(
                verifying_key
                    .verify_strict(&other_preimage, &signature)
                    .is_err(),
                "{} verified under {domain:?}",
                entry.name
            );
        }
    }
}

#[test]
#[ignore = "manual golden fixture regeneration"]
fn print_space_live_vectors() {
    let rendered = vectors()
        .into_iter()
        .map(|(name, bytes)| format!("{name}={}", data_encoding::HEXLOWER.encode(&bytes)))
        .collect::<Vec<_>>()
        .join("\n");
    if let Some(path) = std::env::var_os("HUB_GOLDEN_OUTPUT") {
        std::fs::write(path, rendered + "\n").expect("write requested golden output");
    } else {
        println!("{rendered}");
    }
}
