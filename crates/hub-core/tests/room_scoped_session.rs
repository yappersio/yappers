#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    channel_object::{
        ChannelObjectCommitment, ChannelObjectIdentity, ChannelObjectKind, derive_channel_object_id,
    },
    codec::{
        CanonicalWireError, UnknownPart, decode_canonical_body,
        encode_canonical_body_preserving_unknown,
    },
    content::{
        CONTENT_CIPHER_SUITE, CONTENT_CONTAINER_VERSION, ContentDescriptorBinding, ContentKind,
    },
    domain::ProfileDisplayName,
    governance::{
        DeviceAuthorizedPayload, GovernanceEnvelope, GovernanceOpIdBody, GovernanceRefs,
        GovernanceUnsigned, derive_governance_op_id,
    },
    ids::{
        AccountId, CiphertextBlobHash, ContentId, DeviceId, GovernanceOpId, IrohEndpointId,
        ManifestAuthorityEvidenceSetHash, ManifestId, RoomChannelId, RoomId, RoomOperationId,
        RoomScopeId,
    },
    limits::{
        MAX_JS_SAFE_INTEGER, PRESENCE_STATE_EXTENSION_BYTES,
        ROOM_MEMBER_PROFILE_CARD_EXTENSION_BYTES, ROOM_SCOPED_JOIN_LINK_NOTE_BYTES,
        ROOM_SCOPED_JOIN_LINK_NOTE_CHARS, ROOM_SCOPED_SESSION_ADMITTED_OPERATIONS,
        ROOM_SCOPED_SESSION_FRAME_BYTES, ROOM_SCOPED_SESSION_GOSSIP_ANNOUNCEMENTS,
        ROOM_SCOPED_SESSION_GOSSIP_GRAFT_FRAME_BYTES, ROOM_SCOPED_SESSION_GOSSIP_IHAVE_FRAME_BYTES,
        ROOM_SCOPED_SESSION_GOSSIP_MAX_ROUND, ROOM_SCOPED_SESSION_GOSSIP_PRUNE_FRAME_BYTES,
        ROOM_SCOPED_SESSION_GOSSIP_PUSH_BYTES, ROOM_SCOPED_SESSION_HEADS_DIGEST_FRAME_BYTES,
        ROOM_SCOPED_SESSION_MEMBER_CARDS_REQUEST_FRAME_BYTES,
        ROOM_SCOPED_SESSION_MEMBER_CARDS_WANTED, ROOM_SCOPED_SESSION_MEMBER_PROFILE_CARDS,
        ROOM_SCOPED_SESSION_MEMBER_PROFILES_FRAME_BYTES,
        ROOM_SCOPED_SESSION_MENTION_NOTICE_FRAME_BYTES,
        ROOM_SCOPED_SESSION_OBJECT_CIPHERTEXT_BYTES, ROOM_SCOPED_SESSION_OBJECTS_PER_BATCH,
        ROOM_SCOPED_SESSION_OPS_ADMITTED_FRAME_BYTES, ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS,
        ROOM_SCOPED_SESSION_PRESENCE_PUSH_FRAME_BYTES, ROOM_SCOPED_SESSION_PRESENCE_QUERY_ACCOUNTS,
        ROOM_SCOPED_SESSION_PRESENCE_QUERY_ANSWER_FRAME_BYTES,
        ROOM_SCOPED_SESSION_PRESENCE_QUERY_FRAME_BYTES,
        ROOM_SCOPED_SESSION_PRESENCE_REQUEST_END_FRAME_BYTES,
        ROOM_SCOPED_SESSION_PRESENCE_REQUEST_FRAME_BYTES,
        ROOM_SCOPED_SESSION_PRESENCE_STATE_FRAME_BYTES, ROOM_SCOPED_SESSION_PRESENCE_STATES,
        ROOM_SCOPED_SESSION_TOPIC_PULL_END_FRAME_BYTES, ROOM_SCOPED_SESSION_TOPIC_PULL_FRAME_BYTES,
        ROOM_SCOPED_SESSION_TOPIC_PULL_TIPS, ROOM_SCOPED_SESSION_TOPIC_PULL_WINDOW,
        ROOM_SCOPED_SESSION_TYPING_FRAME_BYTES, ROOM_SCOPED_SESSION_VIEWERS,
        ROOM_SCOPED_SESSION_VIEWERS_FRAME_BYTES, ROOM_SCOPED_SESSION_VIEWERS_QUERY_FRAME_BYTES,
        ROOM_SCOPED_SESSION_VIEWING_FRAME_BYTES, ROOM_SCOPED_SESSION_VOICE_STATE_FRAME_BYTES,
        ROOM_SCOPED_SESSION_VOICE_STATE_REQUEST_FRAME_BYTES, ROOM_SCOPED_SESSION_VOICE_STATES,
        VOICE_STATE_EXTENSION_BYTES,
    },
    manifest_authority::ManifestAuthorityCommitment,
    presence_state::{
        PresenceFlags, PresenceIncarnation, PresenceStateExt, PresenceStateUnsigned,
        SignedPresenceState,
    },
    room_member_profile_card::{
        MemberCardExt, MemberPhoto, RoomMemberProfileCard, RoomMemberProfileCardUnsigned,
    },
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    room_scoped_operation::{RoomScopedOperationUnsigned, SignedRoomScopedOperation},
    room_scoped_session::*,
    room_target_join::{RoomTargetJoinRequestUnsigned, SignedRoomTargetJoinRequest},
    space_blob_get::{SpaceBlobChunkRange, SpaceBlobChunkRanges},
    typing_signal::{SignedTypingSignal, TypingFlags, TypingSignalUnsigned},
    voice_state::{
        SignedVoiceState, VoiceJoinId, VoiceStateExt, VoiceStateFlags, VoiceStateUnsigned,
    },
    wire::{
        Ed25519PublicKey, Ed25519Signature, GovernanceActionKind, KeyWrapSuite,
        RoomScopedAttachmentPermitNonce, RoomScopedSessionExporterBinding, RoomScopedSessionNonce,
        WireVersion, X25519PublicKey,
    },
};

fn bytes(source: &str, name: &str) -> Vec<u8> {
    let hex = source
        .lines()
        .find_map(|line| {
            line.strip_prefix(name)
                .and_then(|rest| rest.strip_prefix('='))
        })
        .unwrap();
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

// ---- A validly-shaped, independently vectored signed scoped operation,
// reused verbatim from `room_scoped_recovery.rs`'s own fixture: this module
// only checks integrity/shape, never the signature, so the placeholder
// signature there is fine here too. ----
fn anchor() -> SignedRoomScopedOperation {
    SignedRoomScopedOperation {
        version: WireVersion::new(),
        unsigned: decode_canonical_body(&bytes(
            include_str!("../../../testdata/wire-v1/channel-publication-vectors.txt"),
            "create.unsigned",
        ))
        .unwrap(),
        device_signature: Ed25519Signature::from_bytes([1; 64]),
    }
}

fn writer_scope() -> RoomScopeIdBody {
    RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::WRITER_LANE,
        room_id: RoomId::from_bytes([1; 32]),
        channel_id: Some(RoomChannelId::from_bytes([2; 32])),
        subject_account_id: Some(AccountId::from_bytes([3; 32])),
        authority_grant_id: Some(RoomOperationId::from_bytes([4; 32])),
    }
}

fn object_identity() -> ChannelObjectIdentity {
    ChannelObjectIdentity {
        version: WireVersion::new(),
        scope: writer_scope(),
        kind: ChannelObjectKind::ATTACHMENT,
        author_account_id: AccountId::from_bytes([3; 32]),
        author_device_id: DeviceId::from_bytes([5; 32]),
        author_device_generation: 1,
        object_nonce: [6; 32],
        message: None,
    }
}

fn object_commitment(ciphertext_bytes: u64) -> ChannelObjectCommitment {
    let identity = object_identity();
    ChannelObjectCommitment {
        version: WireVersion::new(),
        identity,
        binding: ContentDescriptorBinding {
            version: WireVersion::new(),
            content_id: derive_channel_object_id(&identity).unwrap(),
            content_kind: ContentKind::FILE,
            container_version: CONTENT_CONTAINER_VERSION,
            cipher_suite: CONTENT_CIPHER_SUITE,
            key_wrap_suite: KeyWrapSuite::new(),
            revision: 1,
            ciphertext_blob_hash: CiphertextBlobHash::from_bytes([13; 32]),
            ciphertext_bytes,
            expires_at_ms: None,
        },
    }
}

fn object_push(len: usize) -> RoomScopedObjectPush {
    RoomScopedObjectPush {
        commitment: object_commitment(len as u64),
        ciphertext: BoundedBytes::new(vec![9_u8; len]).unwrap(),
    }
}

fn join_request() -> SignedRoomTargetJoinRequest {
    SignedRoomTargetJoinRequest {
        version: WireVersion::new(),
        unsigned: RoomTargetJoinRequestUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([1; 32]),
            invite_operation_id: RoomOperationId::from_bytes([2; 32]),
            requester_account_id: AccountId::from_bytes([3; 32]),
            requester_device_id: DeviceId::from_bytes([5; 32]),
            requester_device_generation: 1,
            requester_manifest_id: ManifestId::from_bytes([4; 32]),
            request_nonce: [6; 32],
            requested_at_ms: 1_000,
        },
        device_signature: Ed25519Signature::from_bytes([7; 64]),
    }
}

fn scopes() -> RoomScopedSessionScopes {
    let space = RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::SPACE_GOVERNANCE,
        room_id: RoomId::from_bytes([1; 32]),
        channel_id: None,
        subject_account_id: None,
        authority_grant_id: None,
    };
    BoundedVec::new(vec![space]).unwrap()
}

fn hello(account: u8, device: u8, nonce: u8) -> RoomScopedHello {
    RoomScopedHello {
        ext: Default::default(),
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([1; 32]),
        account_id: AccountId::from_bytes([account; 32]),
        device_id: DeviceId::from_bytes([device; 32]),
        device_generation: 1,
        manifest_id: ManifestId::from_bytes([20; 32]),
        device_signing_public_key: Ed25519PublicKey::from_bytes([21; 32]),
        requested_scopes: scopes(),
        nonce: RoomScopedSessionNonce::from_bytes([nonce; 32]),
        issued_at_ms: 1_000,
        expires_at_ms: 1_000 + hub_core::limits::ROOM_SCOPED_SESSION_CONTROL_TTL_MS,
    }
}

fn transcript() -> RoomScopedTranscript {
    RoomScopedTranscript {
        version: WireVersion::new(),
        initiator: hello(30, 31, 40),
        responder: hello(32, 33, 41),
    }
}

fn proof_unsigned(role: RoomScopedSessionRole) -> RoomScopedProofUnsigned {
    RoomScopedProofUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        role,
        transcript_digest: derive_room_scoped_session_transcript_digest(&transcript()).unwrap(),
        exporter_binding: RoomScopedSessionExporterBinding::from_bytes([50; 32]),
    }
}

fn frame(kind: RoomScopedFrameKind) -> RoomScopedFrame {
    RoomScopedFrame {
        version: WireVersion::new(),
        kind,
    }
}

fn heads_kind() -> RoomScopedFrameKind {
    let scope = RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::SPACE_GOVERNANCE,
        room_id: RoomId::from_bytes([9; 32]),
        channel_id: None,
        subject_account_id: None,
        authority_grant_id: None,
    };
    RoomScopedFrameKind::Heads {
        scope,
        heads: RoomScopedHeadsList::new(vec![
            RoomOperationId::from_bytes([1; 32]),
            RoomOperationId::from_bytes([2; 32]),
        ])
        .unwrap(),
        page: 0,
    }
}

fn ops_push_kind() -> RoomScopedFrameKind {
    ops_push_kind_naming(OpsPushExt::default())
}

fn ops_push_kind_naming(ext: OpsPushExt) -> RoomScopedFrameKind {
    RoomScopedFrameKind::OpsPush {
        ops: RoomScopedOpsList::new(vec![anchor()]).unwrap(),
        objects: RoomScopedObjectBatch::new(vec![object_push(2000)]).unwrap(),
        ext,
    }
}

/// A region naming `chains` not held below their floors.
fn not_held(chains: Vec<RoomScopedNotHeld>) -> OpsPushExt {
    OpsPushExt {
        not_held_below: Some(RoomScopedNotHeldChains::new(chains).unwrap()),
        ..OpsPushExt::default()
    }
}

fn not_held_chain(byte: u8, held_from: u64) -> RoomScopedNotHeld {
    RoomScopedNotHeld {
        lane_scope: RoomScopeId::from_bytes([byte; 32]),
        device_id: DeviceId::from_bytes([byte.wrapping_add(1); 32]),
        device_generation: 1,
        held_from,
    }
}

/// P-RANGED-HISTORY D3: an `OpsPush` answering a `WantOps` names the asked
/// chains its responder holds only from a floor in its extension region,
/// field 2, after everything else: the frame without it is byte for byte
/// the frame of before, and the region's bytes are assembled here by hand.
#[test]
fn ops_push_names_chains_not_held_below_a_floor_in_its_region() {
    let plain = encode_canonical_body(&frame(ops_push_kind())).unwrap();
    let named = frame(ops_push_kind_naming(not_held(vec![not_held_chain(7, 300)])));
    let encoded = encode_canonical_body(&named).unwrap();

    // The entry: lane scope, device, generation 1 and position 300.
    let mut entry = vec![7_u8; 32];
    entry.extend([8_u8; 32]);
    entry.extend([0x01, 0xac, 0x02]);
    // The list of one, field 2 with its value's length, the region's length.
    let mut value = vec![0x01];
    value.extend(&entry);
    let mut fields = vec![0x02, u8::try_from(value.len()).unwrap()];
    fields.extend(&value);
    let mut expected = plain.clone();
    expected.push(u8::try_from(fields.len()).unwrap());
    expected.extend(&fields);
    assert_eq!(encoded, expected);
    assert_eq!(
        decode_canonical_body::<RoomScopedFrame>(&encoded).unwrap(),
        named
    );
    assert_eq!(
        decode_canonical_body::<RoomScopedFrame>(&plain).unwrap(),
        frame(ops_push_kind()),
        "an empty region is left off"
    );

    // Chains at or below position 1, zero, or out of order are refused.
    for invalid in [
        vec![not_held_chain(7, 1)],
        vec![not_held_chain(0, 300)],
        vec![not_held_chain(9, 300), not_held_chain(7, 300)],
        vec![not_held_chain(7, 300), not_held_chain(7, 300)],
    ] {
        let kind = ops_push_kind_naming(not_held(invalid));
        assert!(matches!(
            kind.validate_shape(),
            Err(RoomScopedSessionShapeError::InvalidNotHeld)
        ));
        assert!(encode_canonical_body(&frame(kind)).is_err());
    }
    let full = (1..=8).map(|byte| not_held_chain(byte * 10, 2)).collect();
    ops_push_kind_naming(not_held(full))
        .validate_shape()
        .unwrap();
    assert!(
        RoomScopedNotHeldChains::new((1..=9).map(|byte| not_held_chain(byte, 2)).collect())
            .is_err()
    );
}

fn want_ops_kind() -> RoomScopedFrameKind {
    RoomScopedFrameKind::WantOps {
        operation_ids: RoomScopedWantOpsList::new(vec![
            RoomOperationId::from_bytes([1; 32]),
            RoomOperationId::from_bytes([2; 32]),
        ])
        .unwrap(),
    }
}

fn join_request_kind() -> RoomScopedFrameKind {
    let request = join_request();
    RoomScopedFrameKind::JoinRequest(request.clone(), request.unsigned.invite_operation_id)
}

fn join_accepted_kind() -> RoomScopedFrameKind {
    RoomScopedFrameKind::JoinAccepted(anchor())
}

// ---- ADR 0055 plan slice S25b2 join-link fixtures. ----

fn join_link_display_name(byte: u8) -> RoomScopedJoinLinkDisplayName {
    RoomScopedJoinLinkDisplayName::new(String::from_utf8(vec![byte; 4]).unwrap()).unwrap()
}

fn join_link_request_kind() -> RoomScopedFrameKind {
    RoomScopedFrameKind::JoinLinkRequest {
        display_name: Some(join_link_display_name(b'A')),
        ext: JoinLinkRequestExt::default(),
    }
}

fn join_link_request_anonymous_kind() -> RoomScopedFrameKind {
    RoomScopedFrameKind::JoinLinkRequest {
        display_name: None,
        ext: JoinLinkRequestExt::default(),
    }
}

const JOIN_LINK_NOTE: &str = "Hi, Ada sent me.\nSee you there";

fn join_link_note(text: &str) -> RoomScopedJoinLinkNote {
    RoomScopedJoinLinkNote::new(text.to_owned()).unwrap()
}

fn join_link_request_with_note_kind(display_name: bool) -> RoomScopedFrameKind {
    RoomScopedFrameKind::JoinLinkRequest {
        display_name: display_name.then(|| join_link_display_name(b'A')),
        ext: JoinLinkRequestExt {
            note: Some(join_link_note(JOIN_LINK_NOTE)),
            ..JoinLinkRequestExt::default()
        },
    }
}

fn join_link_response_invited_kind() -> RoomScopedFrameKind {
    RoomScopedFrameKind::JoinLinkResponse {
        result: RoomScopedJoinLinkResult::InviteIssued(anchor()),
    }
}

fn join_link_response_stored_kind() -> RoomScopedFrameKind {
    RoomScopedFrameKind::JoinLinkResponse {
        result: RoomScopedJoinLinkResult::RequestStored,
    }
}

fn join_link_response_refused_kind() -> RoomScopedFrameKind {
    RoomScopedFrameKind::JoinLinkResponse {
        result: RoomScopedJoinLinkResult::Refused(RoomScopedJoinLinkRefusal::POLICY_CLOSED),
    }
}

// ---- G11 peer account-authority exchange fixtures. ----

fn root_envelope(account_id: AccountId, device_id: DeviceId, nonce: u8) -> GovernanceEnvelope {
    let authorized = DeviceAuthorizedPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        device_id,
        device_generation: 1,
        signing_public_key: Ed25519PublicKey::from_bytes([nonce; 32]),
        encryption_public_key: X25519PublicKey::from_bytes([nonce; 32]),
        iroh_endpoint_id: IrohEndpointId::from_bytes([nonce; 32]),
    };
    let id_body = GovernanceOpIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id,
        parents: BoundedVec::new(Vec::new()).unwrap(),
        logical_height: 0,
        action_kind: GovernanceActionKind::AUTHORIZE,
        action_schema_version: 1,
        action_payload: BoundedBytes::new(encode_canonical_body(&authorized).unwrap()).unwrap(),
    };
    GovernanceEnvelope {
        signer: hub_core::governance::GovernanceSigner::Root,
        unsigned: GovernanceUnsigned {
            version: WireVersion::new(),
            governance_op_id: derive_governance_op_id(&id_body).unwrap(),
            id_body,
        },
        signature: Ed25519Signature::from_bytes([nonce; 64]),
    }
}

/// A structurally valid commitment. This module checks only per-page shape
/// (see `RoomScopedFrameKind::AuthorityPage`'s own doc comment); it never
/// checks that a page's envelopes are the commitment's exact closure --
/// that full-closure check (`ManifestAuthorityCommitment::validate_envelopes`)
/// is the receiving app layer's job once every page has been accumulated.
fn authority_commitment(account_id: AccountId) -> ManifestAuthorityCommitment {
    ManifestAuthorityCommitment {
        version: WireVersion::new(),
        account_id,
        target_manifest_id: ManifestId::from_bytes([70; 32]),
        target_manifest_generation: 1,
        target_governance_heads: GovernanceRefs::new(vec![GovernanceOpId::from_bytes([80; 32])])
            .unwrap(),
        evidence_set_hash: ManifestAuthorityEvidenceSetHash::from_bytes([81; 32]),
        operation_count: 1,
        aggregate_closure_byte_count: 100,
    }
}

fn authority_page_kind() -> RoomScopedFrameKind {
    let account_id = AccountId::from_bytes([35; 32]);
    RoomScopedFrameKind::AuthorityPage {
        commitment: authority_commitment(account_id),
        envelopes: RoomScopedAuthorityEnvelopes::new(vec![root_envelope(
            account_id,
            DeviceId::from_bytes([36; 32]),
            37,
        )])
        .unwrap(),
        page_index: 0,
        last: true,
    }
}

// ---- ADR 0055 plan slice S27a account-authority relay fixtures. ----

fn authority_request_nonce(byte: u8) -> RoomScopedAuthorityRequestNonce {
    RoomScopedAuthorityRequestNonce::from_bytes([byte; 32])
}

fn authority_request_kind() -> RoomScopedFrameKind {
    RoomScopedFrameKind::AuthorityRequest {
        account_id: AccountId::from_bytes([90; 32]),
        nonce: authority_request_nonce(91),
    }
}

fn authority_response_page_kind() -> RoomScopedFrameKind {
    let account_id = AccountId::from_bytes([90; 32]);
    RoomScopedFrameKind::AuthorityResponsePage {
        account_id,
        nonce: authority_request_nonce(91),
        page: RoomScopedAuthorityResponsePage {
            commitment: authority_commitment(account_id),
            envelopes: RoomScopedAuthorityEnvelopes::new(vec![root_envelope(
                account_id,
                DeviceId::from_bytes([92; 32]),
                93,
            )])
            .unwrap(),
            page_index: 0,
            last: true,
        },
    }
}

fn authority_unavailable_kind() -> RoomScopedFrameKind {
    RoomScopedFrameKind::AuthorityUnavailable {
        account_id: AccountId::from_bytes([90; 32]),
        nonce: authority_request_nonce(91),
    }
}

// ---- ADR 0055 plan slice S23c1 attachment permit fixtures. ----

fn chunk_ranges(ranges: &[(u64, Option<u64>)]) -> SpaceBlobChunkRanges {
    SpaceBlobChunkRanges::new(
        ranges
            .iter()
            .map(|(start, end)| SpaceBlobChunkRange::new(*start, *end).unwrap())
            .collect(),
    )
    .unwrap()
}

fn attachment_permit_request_kind() -> RoomScopedFrameKind {
    RoomScopedFrameKind::AttachmentPermitRequest {
        origin_operation_id: RoomOperationId::from_bytes([40; 32]),
        nonce: RoomScopedAttachmentPermitNonce::from_bytes([41; 32]),
        chunk_ranges: chunk_ranges(&[(3, Some(5)), (9, None)]),
    }
}

fn attachment_permit_grant() -> RoomScopedAttachmentPermitGrant {
    RoomScopedAttachmentPermitGrant {
        content_id: ContentId::from_bytes([42; 32]),
        ciphertext_blob_hash: CiphertextBlobHash::from_bytes([43; 32]),
        ciphertext_bytes: 2_000,
    }
}

fn attachment_permit_response_granted_kind() -> RoomScopedFrameKind {
    RoomScopedFrameKind::AttachmentPermitResponse {
        origin_operation_id: RoomOperationId::from_bytes([40; 32]),
        nonce: RoomScopedAttachmentPermitNonce::from_bytes([41; 32]),
        result: RoomScopedAttachmentPermitResult::Granted(attachment_permit_grant()),
    }
}

fn attachment_permit_response_refused_kind() -> RoomScopedFrameKind {
    RoomScopedFrameKind::AttachmentPermitResponse {
        origin_operation_id: RoomOperationId::from_bytes([40; 32]),
        nonce: RoomScopedAttachmentPermitNonce::from_bytes([41; 32]),
        result: RoomScopedAttachmentPermitResult::Refused(
            RoomScopedAttachmentPermitRefusal::NOT_LIVE,
        ),
    }
}

// ---- ADR 0055 plan slice M11b live fan-out and digest fixtures. ----

fn session_vector(name: &str) -> Vec<u8> {
    bytes(
        include_str!("../../../testdata/wire-v1/room-scoped-session-vectors.txt"),
        name,
    )
}

fn space_scope() -> RoomScopeIdBody {
    RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::SPACE_GOVERNANCE,
        room_id: RoomId::from_bytes([1; 32]),
        channel_id: None,
        subject_account_id: None,
        authority_grant_id: None,
    }
}

fn channel_authority_scope() -> RoomScopeIdBody {
    RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::CHANNEL_AUTHORITY,
        room_id: RoomId::from_bytes([1; 32]),
        channel_id: Some(RoomChannelId::from_bytes([2; 32])),
        subject_account_id: None,
        authority_grant_id: None,
    }
}

/// The topic `anchor()` and `writer_scope()` belong to: channel [2; 32] of
/// room [1; 32].
fn channel_topic() -> RoomScopeId {
    derive_room_scope_id(&channel_authority_scope()).unwrap()
}

fn space_topic() -> RoomScopeId {
    derive_room_scope_id(&space_scope()).unwrap()
}

/// The push vector's operation: the committed Space-scope `role_define`
/// control operation, which belongs to the Space topic and to no channel.
fn space_operation() -> SignedRoomScopedOperation {
    decode_canonical_body(&session_vector("push.operation")).unwrap()
}

#[test]
#[ignore = "manual golden fixture regeneration"]
fn print_gossip_push_vectors() {
    let control = |name: &str| -> Vec<u8> {
        let value = include_str!("../../../testdata/wire-v1/room-scoped-control-vectors.txt")
            .lines()
            .find_map(|line| {
                line.strip_prefix(name)
                    .and_then(|rest| rest.strip_prefix('='))
            })
            .unwrap();
        (0..value.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&value[index..index + 2], 16).unwrap())
            .collect()
    };
    let unsigned: RoomScopedOperationUnsigned =
        decode_canonical_body(&control("role_define.unsigned")).unwrap();
    let operation = SignedRoomScopedOperation {
        version: WireVersion::new(),
        unsigned,
        device_signature: Ed25519Signature::from_bytes(
            control("role_define.signature").try_into().unwrap(),
        ),
    };
    let push = RoomScopedFrameKind::GossipPush {
        topic: space_topic(),
        entries: push_entries(operation.clone(), 300),
        objects: RoomScopedObjectBatch::new(Vec::new()).unwrap(),
    };
    let hex = |bytes: &[u8]| {
        bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    println!(
        "push.operation={}",
        hex(&encode_canonical_body(&operation).unwrap())
    );
    println!(
        "push.frame={}",
        hex(&encode_canonical_body(&frame(push)).unwrap())
    );
}

fn push_entries(operation: SignedRoomScopedOperation, round: u16) -> RoomScopedGossipPushEntries {
    let entry = RoomScopedGossipPushEntry { round, operation };
    RoomScopedGossipPushEntries::new(vec![entry]).unwrap()
}

fn announcement(byte: u8, round: u16) -> RoomScopedGossipAnnouncement {
    RoomScopedGossipAnnouncement {
        operation_id: RoomOperationId::from_bytes([byte; 32]),
        round,
    }
}

/// `count` announcements of distinct, nonzero, ascending ids, all at `round`.
fn ascending_announcements(count: usize, round: u16) -> Vec<RoomScopedGossipAnnouncement> {
    (1..=count)
        .map(|index| {
            let index = u64::try_from(index).unwrap();
            let mut id = [0_u8; 32];
            id[24..].copy_from_slice(&index.to_be_bytes());
            RoomScopedGossipAnnouncement {
                operation_id: RoomOperationId::from_bytes(id),
                round,
            }
        })
        .collect()
}

fn gossip_ihave(announcements: Vec<RoomScopedGossipAnnouncement>) -> RoomScopedFrameKind {
    RoomScopedFrameKind::GossipIHave {
        topic: channel_topic(),
        announcements: RoomScopedGossipAnnouncements::new(announcements).unwrap(),
    }
}

fn gossip_push_kind() -> RoomScopedFrameKind {
    RoomScopedFrameKind::GossipPush {
        topic: channel_topic(),
        entries: push_entries(anchor(), 3),
        objects: RoomScopedObjectBatch::new(vec![object_push(2000)]).unwrap(),
    }
}

fn gossip_ihave_kind() -> RoomScopedFrameKind {
    gossip_ihave(vec![announcement(10, 0), announcement(11, 1_024)])
}

fn gossip_graft_kind() -> RoomScopedFrameKind {
    RoomScopedFrameKind::GossipGraft {
        topic: channel_topic(),
        operation_id: Some(RoomOperationId::from_bytes([12; 32])),
        round: 1_024,
    }
}

fn gossip_prune_kind() -> RoomScopedFrameKind {
    RoomScopedFrameKind::GossipPrune {
        topic: channel_topic(),
    }
}

fn scope_id(byte: u8) -> RoomScopeId {
    RoomScopeId::from_bytes([byte; 32])
}

fn head(byte: u8) -> RoomOperationId {
    RoomOperationId::from_bytes([byte; 32])
}

/// Deliberately out of order and with a scope that has no heads; the vector
/// file assembles the digest of exactly this input.
fn heads_digest_input() -> Vec<(RoomScopeId, Vec<RoomOperationId>)> {
    vec![
        (scope_id(0x31), vec![head(0x42), head(0x41)]),
        (scope_id(0x30), vec![head(0x43)]),
        (scope_id(0x32), Vec::new()),
    ]
}

fn heads_digest_of(
    topic: RoomScopeId,
    scope_heads: &[(RoomScopeId, Vec<RoomOperationId>)],
) -> RoomScopedHeadsDigest {
    let scope_heads = scope_heads
        .iter()
        .map(|(scope, heads)| (*scope, heads.as_slice()));
    derive_room_scoped_heads_digest(topic, scope_heads)
}

fn heads_digest_kind() -> RoomScopedFrameKind {
    RoomScopedFrameKind::HeadsDigest {
        topic: channel_topic(),
        digest: heads_digest_of(channel_topic(), &heads_digest_input()),
        request: true,
    }
}

/// One frame of each new kind, in tag order: 19 to 23.
fn gossip_kinds() -> [RoomScopedFrameKind; 5] {
    [
        gossip_push_kind(),
        gossip_ihave_kind(),
        gossip_graft_kind(),
        gossip_prune_kind(),
        heads_digest_kind(),
    ]
}

/// A push, an announcement and a graft, each carrying `round`.
fn gossip_kinds_at_round(round: u16) -> [RoomScopedFrameKind; 3] {
    [
        RoomScopedFrameKind::GossipPush {
            topic: channel_topic(),
            entries: push_entries(anchor(), round),
            objects: RoomScopedObjectBatch::new(Vec::new()).unwrap(),
        },
        gossip_ihave(vec![announcement(10, 0), announcement(11, round)]),
        RoomScopedFrameKind::GossipGraft {
            topic: channel_topic(),
            operation_id: None,
            round,
        },
    ]
}

/// `kind`, a live fan-out or digest frame, moved to `new_topic`.
fn with_topic(mut kind: RoomScopedFrameKind, new_topic: RoomScopeId) -> RoomScopedFrameKind {
    match &mut kind {
        RoomScopedFrameKind::GossipPush { topic, .. }
        | RoomScopedFrameKind::GossipIHave { topic, .. }
        | RoomScopedFrameKind::GossipGraft { topic, .. }
        | RoomScopedFrameKind::GossipPrune { topic }
        | RoomScopedFrameKind::HeadsDigest { topic, .. } => *topic = new_topic,
        _ => unreachable!("only live fan-out and digest frames carry a topic"),
    }
    kind
}

// ---- Plan milestone M12 voice presence fixtures. ----

fn voice_vector(name: &str) -> Vec<u8> {
    bytes(
        include_str!("../../../testdata/wire-v1/voice-state-vectors.txt"),
        name,
    )
}

/// A well-formed state of `account`'s `device` in channel [2; 32] of room
/// [1; 32], whose topic is `channel_topic()`.
fn voice_state_unsigned(account: u8, device: u8) -> VoiceStateUnsigned {
    VoiceStateUnsigned {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([1; 32]),
        channel_id: RoomChannelId::from_bytes([2; 32]),
        account_id: AccountId::from_bytes([account; 32]),
        device_id: DeviceId::from_bytes([device; 32]),
        device_generation: 1,
        join_id: VoiceJoinId::from_bytes([device; 16]),
        sequence: 1,
        flags: VoiceStateFlags::NONE,
        created_at_ms: 1_790_000_000_000,
        ext: VoiceStateExt::default(),
    }
}

fn signed_voice_state(unsigned: VoiceStateUnsigned) -> SignedVoiceState {
    SignedVoiceState {
        version: WireVersion::new(),
        unsigned,
        device_signature: Ed25519Signature::from_bytes([9; 64]),
    }
}

fn voice_state(account: u8, device: u8) -> SignedVoiceState {
    signed_voice_state(voice_state_unsigned(account, device))
}

fn voice_states_kind(states: Vec<SignedVoiceState>) -> RoomScopedFrameKind {
    RoomScopedFrameKind::VoiceState {
        topic: channel_topic(),
        states: RoomScopedVoiceStates::new(states).unwrap(),
    }
}

fn voice_state_kind() -> RoomScopedFrameKind {
    voice_states_kind(vec![voice_state(3, 5), voice_state(4, 5)])
}

fn voice_state_request_kind() -> RoomScopedFrameKind {
    RoomScopedFrameKind::VoiceStateRequest {
        topic: channel_topic(),
    }
}

// ---- Plan slice S44a presence and typing fixtures. ----

fn presence_vector(name: &str) -> Vec<u8> {
    bytes(
        include_str!("../../../testdata/wire-v1/presence-state-vectors.txt"),
        name,
    )
}

fn typing_vector(name: &str) -> Vec<u8> {
    bytes(
        include_str!("../../../testdata/wire-v1/typing-signal-vectors.txt"),
        name,
    )
}

/// A well-formed state of `account`'s `device` in room [1; 32], whose topic
/// is `space_topic()`.
fn presence_state_unsigned(account: u8, device: u8) -> PresenceStateUnsigned {
    PresenceStateUnsigned {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([1; 32]),
        account_id: AccountId::from_bytes([account; 32]),
        device_id: DeviceId::from_bytes([device; 32]),
        device_generation: 1,
        incarnation: PresenceIncarnation::from_bytes([device; 16]),
        sequence: 1,
        flags: PresenceFlags::NONE,
        created_at_ms: 1_790_000_000_000,
        ext: PresenceStateExt::default(),
    }
}

fn signed_presence_state(unsigned: PresenceStateUnsigned) -> SignedPresenceState {
    SignedPresenceState {
        version: WireVersion::new(),
        unsigned,
        device_signature: Ed25519Signature::from_bytes([9; 64]),
    }
}

fn presence_state(account: u8, device: u8) -> SignedPresenceState {
    signed_presence_state(presence_state_unsigned(account, device))
}

fn presence_states_kind(states: Vec<SignedPresenceState>) -> RoomScopedFrameKind {
    RoomScopedFrameKind::PresenceState {
        topic: space_topic(),
        states: RoomScopedPresenceStates::new(states).unwrap(),
    }
}

fn presence_state_kind() -> RoomScopedFrameKind {
    presence_states_kind(vec![presence_state(3, 5), presence_state(4, 5)])
}

fn presence_request_kind(with_last_seen: bool) -> RoomScopedFrameKind {
    RoomScopedFrameKind::PresenceRequest {
        topic: space_topic(),
        with_last_seen,
        after: None,
    }
}

// ---- P-PRESENCE-SCALE fixtures. ----

fn presence_gossip_vector(name: &str) -> Vec<u8> {
    bytes(
        include_str!("../../../testdata/wire-v1/presence-gossip-session-vectors.txt"),
        name,
    )
}

/// Prints every presence gossip frame vector, and the pinned kind digest of
/// the wanted-card frame whose #150 field changed its shape.
#[test]
#[ignore = "manual golden fixture regeneration"]
fn print_presence_gossip_vectors() {
    let hex = |bytes: &[u8]| {
        bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    for (kind, name) in presence_gossip_kinds() {
        println!(
            "{name}={}",
            hex(&encode_canonical_body(&frame(kind)).unwrap())
        );
    }
    let wanted = member_cards_request_kind(vec![wanted_card(11, 3), wanted_card(12, 4)]);
    let bytes = postcard::to_allocvec(&wanted).unwrap();
    println!(
        "frame_kind.{}={}, \"{}\"",
        postcard::take_from_bytes::<u16>(&bytes).unwrap().0,
        bytes.len(),
        blake3::hash(&bytes).to_hex()
    );
}

fn account(byte: u8) -> AccountId {
    AccountId::from_bytes([byte; 32])
}

fn presence_push_kind() -> RoomScopedFrameKind {
    RoomScopedFrameKind::PresencePush {
        topic: space_topic(),
        entries: RoomScopedPresencePushEntries::new(vec![RoomScopedPresencePushEntry {
            round: 3,
            state: decode_canonical_body(&presence_vector("state.signed")).unwrap(),
        }])
        .unwrap(),
    }
}

fn presence_ihave_kind() -> RoomScopedFrameKind {
    RoomScopedFrameKind::PresenceIHave {
        topic: space_topic(),
        announcements: RoomScopedGossipAnnouncements::new(vec![RoomScopedGossipAnnouncement {
            operation_id: RoomOperationId::from_bytes([0x11; 32]),
            round: 2,
        }])
        .unwrap(),
    }
}

fn presence_graft_kind() -> RoomScopedFrameKind {
    RoomScopedFrameKind::PresenceGraft {
        topic: space_topic(),
        state_id: Some(RoomOperationId::from_bytes([0x11; 32])),
        round: 2,
    }
}

fn presence_prune_kind() -> RoomScopedFrameKind {
    RoomScopedFrameKind::PresencePrune {
        topic: space_topic(),
    }
}

fn presence_request_end_kind() -> RoomScopedFrameKind {
    RoomScopedFrameKind::PresenceRequestEnd {
        topic: space_topic(),
        next: Some(account(4)),
    }
}

fn presence_query_kind(accounts: Vec<AccountId>) -> RoomScopedFrameKind {
    RoomScopedFrameKind::PresenceQuery {
        topic: space_topic(),
        accounts: RoomScopedPresenceQueryAccounts::new(accounts).unwrap(),
    }
}

fn presence_query_answer_kind(online_count: u32, online: Vec<AccountId>) -> RoomScopedFrameKind {
    RoomScopedFrameKind::PresenceQueryAnswer {
        topic: space_topic(),
        online_count,
        online: RoomScopedPresenceQueryAccounts::new(online).unwrap(),
    }
}

fn viewing_kind(channel: Option<RoomChannelId>) -> RoomScopedFrameKind {
    RoomScopedFrameKind::Viewing {
        topic: space_topic(),
        channel,
    }
}

fn viewers_kind(viewers: Vec<AccountId>) -> RoomScopedFrameKind {
    RoomScopedFrameKind::Viewers {
        topic: channel_topic(),
        viewers: RoomScopedViewers::new(viewers).unwrap(),
    }
}

fn wanted_card(account_byte: u8, held_revision: u64) -> RoomScopedWantedCard {
    RoomScopedWantedCard {
        account_id: account(account_byte),
        held_manifest_generation: 0,
        held_revision,
        held_invite_sealed_at_ms: 0,
    }
}

fn member_cards_request_kind(wanted: Vec<RoomScopedWantedCard>) -> RoomScopedFrameKind {
    RoomScopedFrameKind::MemberCardsRequest {
        topic: space_topic(),
        wanted: RoomScopedWantedCards::new(wanted).unwrap(),
    }
}

#[test]
fn a_wanted_card_names_the_invite_it_holds() {
    let wanted = RoomScopedWantedCard {
        account_id: account(7),
        held_manifest_generation: 9,
        held_revision: 11,
        held_invite_sealed_at_ms: 1_790_000_100_000,
    };
    let kind = member_cards_request_kind(vec![wanted]);
    let bytes = encode_canonical_body(&frame(kind.clone())).unwrap();
    let decoded = decode_canonical_body::<RoomScopedFrame>(&bytes).unwrap();
    assert_eq!(decoded.kind, kind);
    let RoomScopedFrameKind::MemberCardsRequest { wanted, .. } = decoded.kind else {
        unreachable!("member_cards_request_kind builds a MemberCardsRequest")
    };
    assert_eq!(wanted.as_slice().len(), 1);
    assert_eq!(wanted.as_slice()[0].held_manifest_generation, 9);
    assert_eq!(wanted.as_slice()[0].held_revision, 11);
    assert_eq!(
        wanted.as_slice()[0].held_invite_sealed_at_ms,
        1_790_000_100_000
    );

    let full = (1..=ROOM_SCOPED_SESSION_MEMBER_CARDS_WANTED)
        .map(|byte| RoomScopedWantedCard {
            account_id: account(u8::try_from(byte).unwrap()),
            held_manifest_generation: u32::MAX,
            held_revision: u64::MAX,
            held_invite_sealed_at_ms: u64::MAX,
        })
        .collect();
    assert_eq!(
        encode_canonical_body(&frame(member_cards_request_kind(full)))
            .unwrap()
            .len(),
        ROOM_SCOPED_SESSION_MEMBER_CARDS_REQUEST_FRAME_BYTES
    );
}

fn mention_notice_kind() -> RoomScopedFrameKind {
    RoomScopedFrameKind::MentionNotice {
        topic: channel_topic(),
        operation_id: RoomOperationId::from_bytes([0x0f; 32]),
    }
}

/// Every P-PRESENCE-SCALE frame kind with its vector's name.
fn presence_gossip_kinds() -> Vec<(RoomScopedFrameKind, &'static str)> {
    vec![
        (presence_push_kind(), "presence_push"),
        (presence_ihave_kind(), "presence_ihave"),
        (presence_graft_kind(), "presence_graft"),
        (presence_prune_kind(), "presence_prune"),
        (presence_request_end_kind(), "presence_request_end"),
        (
            presence_query_kind(vec![account(3), account(4)]),
            "presence_query",
        ),
        (
            presence_query_answer_kind(1_000, vec![account(3)]),
            "presence_query_answer",
        ),
        (
            viewing_kind(Some(RoomChannelId::from_bytes([2; 32]))),
            "viewing",
        ),
        (viewing_kind(None), "viewing_none"),
        (
            RoomScopedFrameKind::ViewersQuery {
                topic: channel_topic(),
            },
            "viewers_query",
        ),
        (viewers_kind(vec![account(3), account(4)]), "viewers"),
        (
            member_cards_request_kind(vec![wanted_card(3, 0), wanted_card(4, 7)]),
            "member_cards_request",
        ),
        (mention_notice_kind(), "mention_notice"),
    ]
}

/// A well-formed signal of `account`'s device [5; 32] in channel [2; 32] of
/// room [1; 32], whose topic is `channel_topic()`.
fn typing_signal_unsigned(account: u8) -> TypingSignalUnsigned {
    TypingSignalUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([1; 32]),
        channel_id: RoomChannelId::from_bytes([2; 32]),
        account_id: AccountId::from_bytes([account; 32]),
        device_id: DeviceId::from_bytes([5; 32]),
        device_generation: 1,
        flags: TypingFlags::NONE,
        created_at_ms: 1_790_000_000_000,
    }
}

fn typing_kind_of(topic: RoomScopeId, unsigned: TypingSignalUnsigned) -> RoomScopedFrameKind {
    RoomScopedFrameKind::Typing {
        topic,
        signal: SignedTypingSignal {
            version: WireVersion::new(),
            unsigned,
            device_signature: Ed25519Signature::from_bytes([9; 64]),
        },
    }
}

fn typing_kind() -> RoomScopedFrameKind {
    typing_kind_of(channel_topic(), typing_signal_unsigned(3))
}

// ---- Plan slice M07e1 delivery evidence fixtures. ----

// ---- Plan slice S47b member profile fixtures. ----

fn member_profile_vector(name: &str) -> Vec<u8> {
    bytes(
        include_str!("../../../testdata/wire-v1/room-member-profile-card-vectors.txt"),
        name,
    )
}

/// A well-formed card of `account` in room [1; 32], whose topic is
/// `space_topic()`.
fn member_profile_unsigned(account: u8) -> RoomMemberProfileCardUnsigned {
    RoomMemberProfileCardUnsigned {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([1; 32]),
        account_id: AccountId::from_bytes([account; 32]),
        manifest_id: ManifestId::from_bytes([4; 32]),
        manifest_generation: 1,
        signer_device_id: DeviceId::from_bytes([5; 32]),
        signer_device_generation: 1,
        signer_public_key: Ed25519PublicKey::from_bytes([6; 32]),
        profile_revision: 1,
        display_name: ProfileDisplayName::new("Ada".to_owned()).unwrap(),
        issued_at_ms: 1_790_000_000_000,
        ext: MemberCardExt::default(),
    }
}

fn member_profile_card_of(unsigned: RoomMemberProfileCardUnsigned) -> RoomMemberProfileCard {
    RoomMemberProfileCard {
        version: WireVersion::new(),
        unsigned,
        device_signature: Ed25519Signature::from_bytes([9; 64]),
    }
}

fn member_profile_card(account: u8) -> RoomMemberProfileCard {
    member_profile_card_of(member_profile_unsigned(account))
}

fn member_profiles_kind_of(
    topic: RoomScopeId,
    cards: Vec<RoomMemberProfileCard>,
) -> RoomScopedFrameKind {
    RoomScopedFrameKind::MemberProfiles {
        topic,
        cards: RoomScopedMemberProfileCards::new(cards).unwrap(),
    }
}

fn member_profiles_kind() -> RoomScopedFrameKind {
    member_profiles_kind_of(
        space_topic(),
        vec![member_profile_card(3), member_profile_card(4)],
    )
}

/// `count` distinct, nonzero, ascending operation ids.
fn ascending_operation_ids(count: usize) -> Vec<RoomOperationId> {
    (1..=count)
        .map(|index| {
            let index = u64::try_from(index).unwrap();
            let mut id = [0_u8; 32];
            id[24..].copy_from_slice(&index.to_be_bytes());
            RoomOperationId::from_bytes(id)
        })
        .collect()
}

fn ops_admitted(scope: RoomScopeIdBody, ids: Vec<RoomOperationId>) -> RoomScopedFrameKind {
    RoomScopedFrameKind::OpsAdmitted {
        scope,
        operation_ids: RoomScopedAdmittedOpsList::new(ids).unwrap(),
    }
}

fn ops_admitted_kind() -> RoomScopedFrameKind {
    ops_admitted(writer_scope(), ascending_operation_ids(2))
}

// ---------------------------------------------------------------------------
// Round trips.
// ---------------------------------------------------------------------------

#[test]
fn a_hello_without_features_encodes_as_before() {
    let plain = hello(30, 31, 40);
    assert_eq!(plain.session_features(), RoomScopedSessionFeatures::NONE);
    let encoded = encode_canonical_body(&plain).unwrap();
    assert_eq!(
        encoded.len(),
        237,
        "the empty-region hello is {} bytes",
        encoded.len()
    );

    let mut featured = plain;
    featured.ext.session_features = Some(RoomScopedSessionFeatures::SESSIONS_PER_CONNECTION);
    let featured = encode_canonical_body(&featured).unwrap();
    assert!(featured.len() > encoded.len());
}

#[test]
fn a_hello_states_its_session_features() {
    let mut hello = hello(30, 31, 40);
    hello.ext.session_features = Some(RoomScopedSessionFeatures::SESSIONS_PER_CONNECTION);
    let encoded = encode_canonical_body(&hello).unwrap();
    let decoded = decode_canonical_body::<RoomScopedHello>(&encoded).unwrap();
    assert_eq!(
        decoded.session_features(),
        RoomScopedSessionFeatures::SESSIONS_PER_CONNECTION
    );
    assert!(
        decoded
            .session_features()
            .contains(RoomScopedSessionFeatures::SESSIONS_PER_CONNECTION)
    );

    hello.ext.session_features = Some(RoomScopedSessionFeatures::from_bits(0xFFFF));
    let encoded = encode_canonical_body(&hello).unwrap();
    let decoded = decode_canonical_body::<RoomScopedHello>(&encoded).unwrap();
    assert_eq!(decoded.session_features().bits(), 0xFFFF);
}

/// FC-04: a hello naming a scope kind this build does not know still opens the session for the
/// scopes it does know; a `Heads` for that scope alone is unknown, so the sync loop answers
/// `Unsupported` and keeps going.
#[test]
fn an_unknown_scope_kind_opens_the_session_and_only_that_scope_is_unsupported() {
    let known = scopes().into_inner().pop().expect("one known scope");
    let unknown_scope = RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::from_code(6).expect("a future scope kind"),
        room_id: known.room_id,
        channel_id: Some(RoomChannelId::from_bytes([2; 32])),
        subject_account_id: None,
        authority_grant_id: None,
    };
    let mut opening = hello(30, 31, 40);
    opening.requested_scopes = BoundedVec::new(vec![known, unknown_scope]).expect("two scopes");
    opening
        .validate_shape()
        .expect("the known scope opens the session");
    let encoded = encode_canonical_body(&opening).expect("a hello keeps the unknown scope bytes");
    assert_eq!(
        decode_canonical_body::<RoomScopedHello>(&encoded).unwrap(),
        opening
    );

    let transcript = RoomScopedTranscript {
        version: WireVersion::new(),
        initiator: opening,
        responder: hello(32, 33, 41),
    };
    transcript.validate_shape().expect("the transcript opens");

    let unsupported = frame(RoomScopedFrameKind::Heads {
        scope: unknown_scope,
        heads: RoomScopedHeadsList::new(Vec::new()).unwrap(),
        page: 0,
    });
    let bytes = encode_canonical_body_preserving_unknown(&unsupported).unwrap();
    assert!(matches!(
        decode_canonical_body::<RoomScopedFrame>(&bytes),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(6)))
    ));
    let unsupported = frame(RoomScopedFrameKind::OpsAdmitted {
        scope: unknown_scope,
        operation_ids: RoomScopedAdmittedOpsList::new(vec![RoomOperationId::from_bytes([1; 32])])
            .unwrap(),
    });
    let bytes = encode_canonical_body_preserving_unknown(&unsupported).unwrap();
    assert!(matches!(
        decode_canonical_body::<RoomScopedFrame>(&bytes),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(6)))
    ));
    // A known scope's Heads on the same session still reads.
    let known_bytes = encode_canonical_body(&frame(heads_kind())).unwrap();
    assert!(decode_canonical_body::<RoomScopedFrame>(&known_bytes).is_ok());
}

#[test]
fn the_transcript_covers_the_hello_features() {
    let plain = transcript();
    let mut featured = plain.clone();
    featured.initiator.ext.session_features =
        Some(RoomScopedSessionFeatures::SESSIONS_PER_CONNECTION);
    assert_ne!(
        encode_canonical_body(&plain).unwrap(),
        encode_canonical_body(&featured).unwrap()
    );
}

#[test]
fn handshake_carriers_round_trip() {
    let initiator = hello(30, 31, 40);
    initiator.validate_shape().unwrap();
    let encoded = encode_canonical_body(&initiator).unwrap();
    assert_eq!(
        decode_canonical_body::<RoomScopedHello>(&encoded).unwrap(),
        initiator
    );

    let transcript = transcript();
    transcript.validate_shape().unwrap();
    let encoded = encode_canonical_body(&transcript).unwrap();
    assert_eq!(
        decode_canonical_body::<RoomScopedTranscript>(&encoded).unwrap(),
        transcript
    );

    for role in [
        RoomScopedSessionRole::INITIATOR,
        RoomScopedSessionRole::RESPONDER,
    ] {
        let unsigned = proof_unsigned(role);
        unsigned.validate_shape().unwrap();
        let encoded = encode_canonical_body(&unsigned).unwrap();
        assert_eq!(
            decode_canonical_body::<RoomScopedProofUnsigned>(&encoded).unwrap(),
            unsigned
        );

        let signed = SignedRoomScopedProof {
            version: WireVersion::new(),
            unsigned: unsigned.clone(),
            device_signature: Ed25519Signature::from_bytes([60; 64]),
        };
        signed.validate_shape().unwrap();
        let encoded = encode_canonical_body(&signed).unwrap();
        assert_eq!(
            decode_canonical_body::<SignedRoomScopedProof>(&encoded).unwrap(),
            signed
        );
    }

    let ready = RoomScopedReady {
        ext: Default::default(),
        version: WireVersion::new(),
        transcript_digest: derive_room_scoped_session_transcript_digest(&transcript).unwrap(),
    };
    ready.validate_shape().unwrap();
    let encoded = encode_canonical_body(&ready).unwrap();
    assert_eq!(
        decode_canonical_body::<RoomScopedReady>(&encoded).unwrap(),
        ready
    );
}

#[test]
fn frame_round_trips_every_tag() {
    let kinds = vec![
        heads_kind(),
        ops_push_kind(),
        want_ops_kind(),
        join_request_kind(),
        join_accepted_kind(),
        authority_page_kind(),
        RoomScopedFrameKind::Close {
            code: RoomScopedCloseCode::DONE,
            retry_after_ms: None,
        },
        RoomScopedFrameKind::Close {
            code: RoomScopedCloseCode::BUSY,
            retry_after_ms: Some(1_000),
        },
        attachment_permit_request_kind(),
        attachment_permit_response_granted_kind(),
        attachment_permit_response_refused_kind(),
        join_link_request_kind(),
        join_link_request_anonymous_kind(),
        join_link_request_with_note_kind(true),
        join_link_request_with_note_kind(false),
        join_link_response_invited_kind(),
        join_link_response_stored_kind(),
        join_link_response_refused_kind(),
        authority_request_kind(),
        authority_response_page_kind(),
        authority_unavailable_kind(),
        gossip_push_kind(),
        gossip_ihave_kind(),
        gossip_graft_kind(),
        gossip_prune_kind(),
        heads_digest_kind(),
        voice_state_kind(),
        voice_state_request_kind(),
        ops_admitted_kind(),
        presence_state_kind(),
        presence_request_kind(true),
        presence_request_kind(false),
        typing_kind(),
        RoomScopedFrameKind::JoinAlreadyMember,
        member_profiles_kind(),
        topic_pull_kind(),
        RoomScopedFrameKind::TopicPull(topic_pull_continuation()),
        RoomScopedFrameKind::TopicPull(topic_pull_objects()),
        topic_pull_end_kind(),
        RoomScopedFrameKind::Unsupported { kind: 99 },
        RoomScopedFrameKind::MemberInviteRequest { nonce: [43; 16] },
        member_invite_response_kind(Some(vec![7; 300])),
        member_invite_response_kind(None),
    ];
    let kinds = kinds
        .into_iter()
        .chain(presence_gossip_kinds().into_iter().map(|(kind, _)| kind));
    for kind in kinds {
        let value = frame(kind);
        value.validate_shape().unwrap();
        let encoded = encode_canonical_body(&value).unwrap();
        assert!(encoded.len() <= ROOM_SCOPED_SESSION_FRAME_BYTES);
        assert_eq!(
            decode_canonical_body::<RoomScopedFrame>(&encoded).unwrap(),
            value
        );
    }
}

// ---------------------------------------------------------------------------
// Shape rejections.
// ---------------------------------------------------------------------------

#[test]
fn frame_reports_an_unknown_tag_and_rejects_trailing_bytes() {
    let value = frame(RoomScopedFrameKind::Close {
        code: RoomScopedCloseCode::DONE,
        retry_after_ms: None,
    });
    let encoded = encode_canonical_body(&value).unwrap();

    // `version` is the first byte; the frame-kind tag is the next one. A tag
    // this build does not know is unknown, never malformed, whatever follows
    // it (P-FORWARD-COMPAT D3).
    let mut unknown_tag = encoded.clone();
    unknown_tag[1] = 99;
    assert!(matches!(
        decode_canonical_body::<RoomScopedFrame>(&unknown_tag),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(99)))
    ));
    // No build writes a frame of a tag it does not know.
    assert!(encode_canonical_body(&frame(RoomScopedFrameKind::Unknown { tag: 99 })).is_err());
    // An `Unsupported` answer names the kind it does not serve.
    assert!(encode_canonical_body(&frame(RoomScopedFrameKind::Unsupported { kind: 0 })).is_err());

    let mut trailing = encoded;
    trailing.push(0);
    assert!(decode_canonical_body::<RoomScopedFrame>(&trailing).is_err());
}

#[test]
fn a_later_close_code_decodes_and_reads_as_protocol() {
    let future = RoomScopedCloseCode::from_code(9).unwrap();
    assert!(!future.is_known());
    let value = frame(RoomScopedFrameKind::Close {
        code: future,
        retry_after_ms: None,
    });
    value.validate_shape().unwrap();
    let encoded = encode_canonical_body(&value).unwrap();
    let decoded = decode_canonical_body::<RoomScopedFrame>(&encoded).unwrap();
    let RoomScopedFrameKind::Close { code, .. } = decoded.kind else {
        panic!("expected a close frame");
    };
    assert_eq!(code.code(), 9);
    assert_eq!(code.reader_code(), RoomScopedCloseCode::PROTOCOL);
}

#[test]
fn frame_rejects_version_mismatch() {
    let value = frame(RoomScopedFrameKind::Close {
        code: RoomScopedCloseCode::DONE,
        retry_after_ms: None,
    });
    let mut encoded = encode_canonical_body(&value).unwrap();
    encoded[0] = 2;
    assert!(decode_canonical_body::<RoomScopedFrame>(&encoded).is_err());
}

#[test]
fn close_busy_requires_bounded_retry_after() {
    for value in [250_u32, 5_000] {
        RoomScopedFrameKind::Close {
            code: RoomScopedCloseCode::BUSY,
            retry_after_ms: Some(value),
        }
        .validate_shape()
        .unwrap();
    }
    for value in [0_u32, 249, 5_001, u32::MAX] {
        assert!(matches!(
            RoomScopedFrameKind::Close {
                code: RoomScopedCloseCode::BUSY,
                retry_after_ms: Some(value),
            }
            .validate_shape(),
            Err(RoomScopedSessionShapeError::InvalidCloseRetryAfter)
        ));
    }
    assert!(matches!(
        RoomScopedFrameKind::Close {
            code: RoomScopedCloseCode::BUSY,
            retry_after_ms: None,
        }
        .validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidCloseRetryAfter)
    ));
}

#[test]
fn close_non_busy_forbids_retry_after() {
    for code in [
        RoomScopedCloseCode::DONE,
        RoomScopedCloseCode::UNAUTHORIZED,
        RoomScopedCloseCode::LIMIT,
        RoomScopedCloseCode::PROTOCOL,
        RoomScopedCloseCode::VERSION,
    ] {
        RoomScopedFrameKind::Close {
            code,
            retry_after_ms: None,
        }
        .validate_shape()
        .unwrap();
        assert!(matches!(
            RoomScopedFrameKind::Close {
                code,
                retry_after_ms: Some(1_000),
            }
            .validate_shape(),
            Err(RoomScopedSessionShapeError::InvalidCloseRetryAfter)
        ));
    }
}

#[test]
fn heads_must_be_sorted_unique_nonzero_and_bounded() {
    let ok = heads_kind();
    ok.validate_shape().unwrap();
    let RoomScopedFrameKind::Heads { scope, .. } = ok else {
        unreachable!("heads_kind always builds a Heads variant")
    };

    let zero = RoomScopedFrameKind::Heads {
        scope,
        heads: RoomScopedHeadsList::new(vec![RoomOperationId::from_bytes([0; 32])]).unwrap(),
        page: 0,
    };
    assert!(matches!(
        zero.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidHeads)
    ));

    let unsorted = RoomScopedFrameKind::Heads {
        scope,
        heads: RoomScopedHeadsList::new(vec![
            RoomOperationId::from_bytes([2; 32]),
            RoomOperationId::from_bytes([1; 32]),
        ])
        .unwrap(),
        page: 0,
    };
    assert!(matches!(
        unsorted.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidHeads)
    ));

    let duplicate = RoomScopedFrameKind::Heads {
        scope,
        heads: RoomScopedHeadsList::new(vec![
            RoomOperationId::from_bytes([1; 32]),
            RoomOperationId::from_bytes([1; 32]),
        ])
        .unwrap(),
        page: 0,
    };
    assert!(matches!(
        duplicate.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidHeads)
    ));

    // Bound: 128 heads succeed; 129 fail at construction.
    RoomScopedHeadsList::new(vec![RoomOperationId::from_bytes([1; 32]); 128]).unwrap();
    assert!(RoomScopedHeadsList::new(vec![RoomOperationId::from_bytes([1; 32]); 129]).is_err());
}

#[test]
fn a_heads_frame_carries_scope_heads_and_page_only() {
    let kind = heads_kind();
    let bytes = encode_canonical_body(&frame(kind.clone())).unwrap();
    let decoded = decode_canonical_body::<RoomScopedFrame>(&bytes).unwrap();
    assert_eq!(decoded.kind, kind);
    let RoomScopedFrameKind::Heads {
        scope, heads, page, ..
    } = decoded.kind
    else {
        unreachable!("heads_kind always builds a Heads variant")
    };
    assert_eq!(scope.kind, RoomScopeKind::SPACE_GOVERNANCE);
    assert_eq!(heads.as_slice().len(), 2);
    assert_eq!(page, 0);
}

#[test]
fn ops_push_and_want_respect_bounds() {
    let op = anchor();
    RoomScopedOpsList::new(vec![op.clone(); 32]).unwrap();
    assert!(RoomScopedOpsList::new(vec![op.clone(); 33]).is_err());

    let ok = RoomScopedFrameKind::OpsPush {
        ops: RoomScopedOpsList::new(vec![op; 32]).unwrap(),
        objects: RoomScopedObjectBatch::new(vec![object_push(2000)]).unwrap(),
        ext: OpsPushExt::default(),
    };
    ok.validate_shape().unwrap();

    RoomScopedWantOpsList::new(vec![RoomOperationId::from_bytes([1; 32]); 64]).unwrap();
    assert!(RoomScopedWantOpsList::new(vec![RoomOperationId::from_bytes([1; 32]); 65]).is_err());

    let empty = RoomScopedFrameKind::WantOps {
        operation_ids: RoomScopedWantOpsList::new(vec![]).unwrap(),
    };
    assert!(matches!(
        empty.validate_shape(),
        Err(RoomScopedSessionShapeError::EmptySelector)
    ));

    let unsorted = RoomScopedFrameKind::WantOps {
        operation_ids: RoomScopedWantOpsList::new(vec![
            RoomOperationId::from_bytes([2; 32]),
            RoomOperationId::from_bytes([1; 32]),
        ])
        .unwrap(),
    };
    assert!(matches!(
        unsorted.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidSelector)
    ));

    let zero = RoomScopedFrameKind::WantOps {
        operation_ids: RoomScopedWantOpsList::new(vec![RoomOperationId::from_bytes([0; 32])])
            .unwrap(),
    };
    assert!(matches!(
        zero.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidSelector)
    ));
}

#[test]
fn objects_reject_oversized_ciphertext() {
    let ok = object_push(2000);
    ok.validate_shape().unwrap();

    // Oversized ciphertext is rejected at construction, before any shape check.
    let oversized_len = ROOM_SCOPED_SESSION_OBJECT_CIPHERTEXT_BYTES + 1;
    let oversized = vec![9_u8; oversized_len];
    assert!(BoundedBytes::<ROOM_SCOPED_SESSION_OBJECT_CIPHERTEXT_BYTES>::new(oversized).is_err());

    // A ciphertext whose length disagrees with the commitment's own declared
    // length is rejected, even though it fits the 16 KiB bound.
    let mismatched = RoomScopedObjectPush {
        commitment: object_commitment(2000),
        ciphertext: BoundedBytes::new(vec![9_u8; 2001]).unwrap(),
    };
    assert!(matches!(
        mismatched.validate_shape(),
        Err(RoomScopedSessionShapeError::ObjectCiphertextLengthMismatch)
    ));
}

#[test]
fn authority_page_round_trips_and_rejects_malformed_pages() {
    let ok = authority_page_kind();
    ok.validate_shape().unwrap();
    let RoomScopedFrameKind::AuthorityPage { commitment, .. } = ok.clone() else {
        unreachable!("authority_page_kind always builds an AuthorityPage variant")
    };

    // Empty page.
    let empty = RoomScopedFrameKind::AuthorityPage {
        commitment: commitment.clone(),
        envelopes: RoomScopedAuthorityEnvelopes::new(vec![]).unwrap(),
        page_index: 0,
        last: true,
    };
    assert!(matches!(
        empty.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidAuthorityEnvelopes)
    ));

    // Envelopes not strictly sorted by governance_op_id.
    let device_id = DeviceId::from_bytes([36; 32]);
    let first = root_envelope(commitment.account_id, device_id, 37);
    let second = root_envelope(commitment.account_id, device_id, 38);
    let mut envelopes = vec![first.clone(), second.clone()];
    envelopes.sort_by_key(|value| std::cmp::Reverse(value.unsigned.governance_op_id));
    let unsorted = RoomScopedFrameKind::AuthorityPage {
        commitment: commitment.clone(),
        envelopes: RoomScopedAuthorityEnvelopes::new(envelopes).unwrap(),
        page_index: 0,
        last: true,
    };
    assert!(matches!(
        unsorted.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidAuthorityEnvelopes)
    ));

    // An envelope authored by another account than the commitment names.
    let other_account = root_envelope(AccountId::from_bytes([99; 32]), device_id, 39);
    let wrong_account = RoomScopedFrameKind::AuthorityPage {
        commitment: commitment.clone(),
        envelopes: RoomScopedAuthorityEnvelopes::new(vec![other_account]).unwrap(),
        page_index: 0,
        last: true,
    };
    assert!(matches!(
        wrong_account.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidAuthorityEnvelopes)
    ));

    // A structurally invalid commitment (zero account id) fails independently
    // of its envelopes.
    let mut invalid_commitment = commitment;
    invalid_commitment.account_id = AccountId::from_bytes([0; 32]);
    let bad_commitment = RoomScopedFrameKind::AuthorityPage {
        commitment: invalid_commitment,
        envelopes: RoomScopedAuthorityEnvelopes::new(vec![first]).unwrap(),
        page_index: 0,
        last: true,
    };
    assert!(matches!(
        bad_commitment.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidAuthorityCommitment)
    ));
}

// ---------------------------------------------------------------------------
// ADR 0055 plan slice S23c1: attachment permit request/response.
// ---------------------------------------------------------------------------

#[test]
fn attachment_permit_request_rejects_zero_origin_or_nonce() {
    attachment_permit_request_kind().validate_shape().unwrap();

    let zero_origin = RoomScopedFrameKind::AttachmentPermitRequest {
        origin_operation_id: RoomOperationId::from_bytes([0; 32]),
        nonce: RoomScopedAttachmentPermitNonce::from_bytes([41; 32]),
        chunk_ranges: chunk_ranges(&[(0, None)]),
    };
    assert!(matches!(
        zero_origin.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidAttachmentPermitRequest)
    ));

    let zero_nonce = RoomScopedFrameKind::AttachmentPermitRequest {
        origin_operation_id: RoomOperationId::from_bytes([40; 32]),
        nonce: RoomScopedAttachmentPermitNonce::from_bytes([0; 32]),
        chunk_ranges: chunk_ranges(&[(0, None)]),
    };
    assert!(matches!(
        zero_nonce.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidAttachmentPermitRequest)
    ));
}

#[test]
fn attachment_permit_request_rejects_empty_or_noncanonical_chunk_ranges() {
    let request = |ranges| RoomScopedFrameKind::AttachmentPermitRequest {
        origin_operation_id: RoomOperationId::from_bytes([40; 32]),
        nonce: RoomScopedAttachmentPermitNonce::from_bytes([41; 32]),
        chunk_ranges: ranges,
    };
    request(chunk_ranges(&[(0, None)]))
        .validate_shape()
        .unwrap();

    // Each list below is buildable (`BoundedVec` bounds only the count) yet
    // is not the canonical shape a Blob GET intent can ever take, so no
    // permit could be reserved for it.
    for malformed in [
        chunk_ranges(&[]),
        chunk_ranges(&[(2, Some(4)), (4, Some(6))]),
        chunk_ranges(&[(6, Some(8)), (2, Some(4))]),
        chunk_ranges(&[(0, None), (5, Some(6))]),
    ] {
        assert!(matches!(
            request(malformed).validate_shape(),
            Err(RoomScopedSessionShapeError::InvalidAttachmentPermitRequest)
        ));
    }
}

#[test]
fn attachment_permit_response_rejects_zero_selectors_and_malformed_grant() {
    attachment_permit_response_granted_kind()
        .validate_shape()
        .unwrap();
    attachment_permit_response_refused_kind()
        .validate_shape()
        .unwrap();

    let zero_origin = RoomScopedFrameKind::AttachmentPermitResponse {
        origin_operation_id: RoomOperationId::from_bytes([0; 32]),
        nonce: RoomScopedAttachmentPermitNonce::from_bytes([41; 32]),
        result: RoomScopedAttachmentPermitResult::Granted(attachment_permit_grant()),
    };
    assert!(matches!(
        zero_origin.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidAttachmentPermitResponse)
    ));

    let zero_nonce = RoomScopedFrameKind::AttachmentPermitResponse {
        origin_operation_id: RoomOperationId::from_bytes([40; 32]),
        nonce: RoomScopedAttachmentPermitNonce::from_bytes([0; 32]),
        result: RoomScopedAttachmentPermitResult::Refused(
            RoomScopedAttachmentPermitRefusal::NOT_AN_ATTACHMENT,
        ),
    };
    assert!(matches!(
        zero_nonce.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidAttachmentPermitResponse)
    ));

    // A zero content id, a zero hash, and an out-of-bounds ciphertext byte
    // count each independently invalidate a grant.
    let mut zero_content = attachment_permit_grant();
    zero_content.content_id = ContentId::from_bytes([0; 32]);
    assert!(matches!(
        zero_content.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidAttachmentPermitGrant)
    ));

    let mut zero_hash = attachment_permit_grant();
    zero_hash.ciphertext_blob_hash = CiphertextBlobHash::from_bytes([0; 32]);
    assert!(matches!(
        zero_hash.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidAttachmentPermitGrant)
    ));

    let mut zero_bytes = attachment_permit_grant();
    zero_bytes.ciphertext_bytes = 0;
    assert!(matches!(
        zero_bytes.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidAttachmentPermitGrant)
    ));
}

#[test]
fn attachment_permit_refusal_code_is_open() {
    for code in [1_u16, 2, 3, 4, 5] {
        assert!(
            RoomScopedAttachmentPermitRefusal::from_code(code)
                .unwrap()
                .is_known()
        );
    }
    for code in [0_u16, 6, u16::MAX] {
        let future = RoomScopedAttachmentPermitRefusal::from_code(code).unwrap();
        assert!(!future.is_known());
        assert_eq!(future.code(), code);
    }
}

#[test]
fn attachment_permit_response_correlates_by_nonce_not_origin_alone() {
    // Two responses for the *same* origin (a retried or duplicate request)
    // are only distinguishable by their own nonce -- exactly the scenario
    // `RoomScopedAttachmentPermitNonce`'s own doc comment names.
    let first = attachment_permit_response_granted_kind();
    let RoomScopedFrameKind::AttachmentPermitResponse {
        origin_operation_id,
        result,
        ..
    } = first.clone()
    else {
        unreachable!("attachment_permit_response_granted_kind always builds this variant")
    };
    let second = RoomScopedFrameKind::AttachmentPermitResponse {
        origin_operation_id,
        nonce: RoomScopedAttachmentPermitNonce::from_bytes([99; 32]),
        result,
    };
    assert_ne!(first, second);
    second.validate_shape().unwrap();
}

/// R-FRIEND-1: a member invite answer, to the request of nonce `[43; 16]`,
/// carrying `invite` as the HubCard's bytes.
fn member_invite_response_kind(invite: Option<Vec<u8>>) -> RoomScopedFrameKind {
    RoomScopedFrameKind::MemberInviteResponse {
        nonce: [43; 16],
        invite: invite.map(|bytes| RoomScopedMemberInviteCard::new(bytes).unwrap()),
    }
}

/// R-FRIEND-1: a member invite request and its answer keep their tags, 57
/// and 58, and need a nonce; a present invite is not empty.
#[test]
fn member_invite_frames_keep_their_tags_and_need_a_nonce() {
    let kind = RoomScopedFrameKind::MemberInviteRequest { nonce: [43; 16] };
    let request = encode_canonical_body(&frame(kind)).unwrap();
    assert_eq!(request.len(), 1 + 1 + 16);
    assert_eq!(request[1], 57);
    let refused = encode_canonical_body(&frame(member_invite_response_kind(None))).unwrap();
    assert_eq!(refused.len(), 1 + 1 + 16 + 1);
    assert_eq!(refused[1], 58);

    assert!(matches!(
        RoomScopedFrameKind::MemberInviteRequest { nonce: [0; 16] }.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidMemberInvite)
    ));
    let zero_nonce = RoomScopedFrameKind::MemberInviteResponse {
        nonce: [0; 16],
        invite: None,
    };
    assert!(matches!(
        zero_nonce.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidMemberInvite)
    ));
    assert!(matches!(
        member_invite_response_kind(Some(Vec::new())).validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidMemberInvite)
    ));
}

/// R-FRIEND-1: an answer carries at most a friend invite's HubCard, and the
/// largest one is exactly its frame bound; one byte more does not decode.
#[test]
fn member_invite_response_meets_its_exact_bound() {
    use hub_core::limits::{
        QR_HUB_CARD_PAYLOAD_BYTES, ROOM_SCOPED_SESSION_MEMBER_INVITE_RESPONSE_FRAME_BYTES,
    };
    let card = vec![7; QR_HUB_CARD_PAYLOAD_BYTES];
    let largest = frame(member_invite_response_kind(Some(card)));
    let encoded = encode_canonical_body(&largest).unwrap();
    assert_eq!(
        encoded.len(),
        ROOM_SCOPED_SESSION_MEMBER_INVITE_RESPONSE_FRAME_BYTES
    );
    assert_eq!(
        decode_canonical_body::<RoomScopedFrame>(&encoded).unwrap(),
        largest
    );
    assert!(RoomScopedMemberInviteCard::new(vec![7; QR_HUB_CARD_PAYLOAD_BYTES + 1]).is_err());

    // The same frame with the length prefix and one more byte: 2,049 is
    // 0x81 0x10 as a Postcard varint, where 2,048 is 0x80 0x10.
    let prefix_at = 1 + 1 + 16 + 1;
    assert_eq!(encoded[prefix_at..prefix_at + 2], [0x80, 0x10]);
    let mut longer = encoded;
    longer[prefix_at] = 0x81;
    longer.push(7);
    assert!(decode_canonical_body::<RoomScopedFrame>(&longer).is_err());
}

// ---------------------------------------------------------------------------
// ADR 0055 plan slice S25b2: join-link request/response.
// ---------------------------------------------------------------------------

#[test]
fn join_link_display_name_rejects_empty_long_and_control_characters() {
    join_link_request_kind().validate_shape().unwrap();
    join_link_request_anonymous_kind().validate_shape().unwrap();

    let empty = RoomScopedFrameKind::JoinLinkRequest {
        display_name: Some(RoomScopedJoinLinkDisplayName::new(String::new()).unwrap()),
        ext: JoinLinkRequestExt::default(),
    };
    assert!(matches!(
        empty.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidJoinLinkDisplayName)
    ));

    let control_character = RoomScopedFrameKind::JoinLinkRequest {
        display_name: Some(RoomScopedJoinLinkDisplayName::new("a\u{0007}b".to_owned()).unwrap()),
        ext: JoinLinkRequestExt::default(),
    };
    assert!(matches!(
        control_character.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidJoinLinkDisplayName)
    ));

    // The byte bound itself is enforced at construction, before shape
    // validation ever runs.
    let oversized = "a".repeat(hub_core::limits::ROOM_SCOPED_JOIN_LINK_DISPLAY_NAME_BYTES + 1);
    assert!(RoomScopedJoinLinkDisplayName::new(oversized).is_err());

    // Exactly at the bound is accepted.
    let exact = "a".repeat(hub_core::limits::ROOM_SCOPED_JOIN_LINK_DISPLAY_NAME_BYTES);
    RoomScopedFrameKind::JoinLinkRequest {
        display_name: Some(RoomScopedJoinLinkDisplayName::new(exact).unwrap()),
        ext: JoinLinkRequestExt::default(),
    }
    .validate_shape()
    .unwrap();
}

/// A request without a note: version 1, tag 14, then the optional display
/// name, and no extension region.
const JOIN_LINK_REQUEST_ANONYMOUS_GOLDEN: [u8; 3] = [0x01, 0x0e, 0x00];
const JOIN_LINK_REQUEST_NAMED_GOLDEN: [u8; 8] = [0x01, 0x0e, 0x01, 0x04, b'A', b'A', b'A', b'A'];

#[test]
fn join_link_request_without_a_note_keeps_its_golden_bytes() {
    for (kind, golden) in [
        (
            join_link_request_anonymous_kind(),
            JOIN_LINK_REQUEST_ANONYMOUS_GOLDEN.as_slice(),
        ),
        (
            join_link_request_kind(),
            JOIN_LINK_REQUEST_NAMED_GOLDEN.as_slice(),
        ),
    ] {
        let value = frame(kind);
        assert_eq!(encode_canonical_body(&value).unwrap(), golden);
        assert_eq!(
            decode_canonical_body::<RoomScopedFrame>(golden).unwrap(),
            value
        );
        // An empty region written out is a second encoding, refused.
        let mut full = golden.to_vec();
        full.push(0);
        assert!(matches!(
            decode_canonical_body::<RoomScopedFrame>(&full),
            Err(CanonicalWireError::NonCanonical)
        ));
    }
}

#[test]
fn join_link_request_with_a_note_round_trips_at_the_body_end() {
    for display_name in [true, false] {
        let value = frame(join_link_request_with_note_kind(display_name));
        let encoded = encode_canonical_body(&value).unwrap();
        // The region ends the body: its length, field 2, the value's length,
        // then the note as a string -- its own length and bytes.
        let note = JOIN_LINK_NOTE.as_bytes();
        let len = note.len() as u8;
        assert!(encoded.ends_with(note));
        assert_eq!(
            encoded[encoded.len() - note.len() - 4..encoded.len() - note.len()],
            [len + 3, 2, len + 1, len]
        );
        assert_eq!(
            decode_canonical_body::<RoomScopedFrame>(&encoded).unwrap(),
            value
        );
    }
}

#[test]
fn join_link_note_bounds_and_shape() {
    let accepts = |text: &str| {
        RoomScopedFrameKind::JoinLinkRequest {
            display_name: None,
            ext: JoinLinkRequestExt {
                note: Some(join_link_note(text)),
                ..JoinLinkRequestExt::default()
            },
        }
        .validate_shape()
        .is_ok()
    };
    assert!(accepts("x"));
    assert!(accepts("two\nlines"));
    assert!(accepts(&"a".repeat(ROOM_SCOPED_JOIN_LINK_NOTE_CHARS)));
    // 256 four-byte characters are exactly the byte bound; 280 are over it.
    assert!(accepts(
        &"\u{1F600}".repeat(ROOM_SCOPED_JOIN_LINK_NOTE_BYTES / 4)
    ));
    let wide = "\u{1F600}".repeat(ROOM_SCOPED_JOIN_LINK_NOTE_CHARS);
    assert!(RoomScopedJoinLinkNote::new(wide).is_err());

    for refused in [
        " padded".to_owned(),
        "padded\n".to_owned(),
        "a\u{0007}b".to_owned(),
        "a\tb".to_owned(),
        "a".repeat(ROOM_SCOPED_JOIN_LINK_NOTE_CHARS + 1),
    ] {
        assert!(!accepts(&refused), "{refused:?}");
        assert!(!is_join_link_note(&refused));
    }
    assert!(!is_join_link_note(""));
    let empty = RoomScopedFrameKind::JoinLinkRequest {
        display_name: None,
        ext: JoinLinkRequestExt {
            note: Some(join_link_note("")),
            ..JoinLinkRequestExt::default()
        },
    };
    assert!(matches!(
        empty.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidJoinLinkNote)
    ));
}

#[test]
fn join_link_response_invite_issued_requires_operation_integrity() {
    join_link_response_invited_kind().validate_shape().unwrap();
    join_link_response_stored_kind().validate_shape().unwrap();
    join_link_response_refused_kind().validate_shape().unwrap();

    let mut broken = anchor();
    broken.unsigned.operation_id = RoomOperationId::from_bytes([0; 32]);
    let invalid = RoomScopedFrameKind::JoinLinkResponse {
        result: RoomScopedJoinLinkResult::InviteIssued(broken),
    };
    assert!(matches!(
        invalid.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidJoinLinkInvite)
    ));
}

#[test]
fn join_link_refusal_code_is_open() {
    for code in [1_u16, 2, 3, 4, 5] {
        assert!(
            RoomScopedJoinLinkRefusal::from_code(code)
                .unwrap()
                .is_known()
        );
    }
    for code in [0_u16, 6, u16::MAX] {
        let future = RoomScopedJoinLinkRefusal::from_code(code).unwrap();
        assert!(!future.is_known());
        assert_eq!(future.code(), code);
    }
}

// ---------------------------------------------------------------------------
// ADR 0055 plan slice S27a: account-authority relay request/response.
// ---------------------------------------------------------------------------

#[test]
fn authority_request_rejects_zero_account_or_nonce() {
    authority_request_kind().validate_shape().unwrap();

    let zero_account = RoomScopedFrameKind::AuthorityRequest {
        account_id: AccountId::from_bytes([0; 32]),
        nonce: authority_request_nonce(91),
    };
    assert!(matches!(
        zero_account.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidAuthorityRequest)
    ));

    let zero_nonce = RoomScopedFrameKind::AuthorityRequest {
        account_id: AccountId::from_bytes([90; 32]),
        nonce: authority_request_nonce(0),
    };
    assert!(matches!(
        zero_nonce.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidAuthorityRequest)
    ));
}

#[test]
fn authority_unavailable_rejects_zero_account_or_nonce() {
    authority_unavailable_kind().validate_shape().unwrap();

    let zero_account = RoomScopedFrameKind::AuthorityUnavailable {
        account_id: AccountId::from_bytes([0; 32]),
        nonce: authority_request_nonce(91),
    };
    assert!(matches!(
        zero_account.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidAuthorityRequest)
    ));

    let zero_nonce = RoomScopedFrameKind::AuthorityUnavailable {
        account_id: AccountId::from_bytes([90; 32]),
        nonce: authority_request_nonce(0),
    };
    assert!(matches!(
        zero_nonce.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidAuthorityRequest)
    ));
}

#[test]
fn authority_response_page_rejects_malformed_pages_and_account_mismatch() {
    let ok = authority_response_page_kind();
    ok.validate_shape().unwrap();
    let RoomScopedFrameKind::AuthorityResponsePage {
        account_id, page, ..
    } = ok.clone()
    else {
        unreachable!("authority_response_page_kind always builds this variant")
    };

    // Zero account id or nonce on the response frame itself.
    let zero_account = RoomScopedFrameKind::AuthorityResponsePage {
        account_id: AccountId::from_bytes([0; 32]),
        nonce: authority_request_nonce(91),
        page: page.clone(),
    };
    assert!(matches!(
        zero_account.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidAuthorityRequest)
    ));
    let zero_nonce = RoomScopedFrameKind::AuthorityResponsePage {
        account_id,
        nonce: authority_request_nonce(0),
        page: page.clone(),
    };
    assert!(matches!(
        zero_nonce.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidAuthorityRequest)
    ));

    // The page's own commitment names a different account than the frame's
    // requested `account_id` -- a forged relay must be caught here, on
    // every page, independent of any app-level correlation.
    let other_account = AccountId::from_bytes([99; 32]);
    let mut wrong_account_page = page.clone();
    wrong_account_page.commitment = authority_commitment(other_account);
    wrong_account_page.envelopes = RoomScopedAuthorityEnvelopes::new(vec![root_envelope(
        other_account,
        DeviceId::from_bytes([92; 32]),
        93,
    )])
    .unwrap();
    let wrong_account = RoomScopedFrameKind::AuthorityResponsePage {
        account_id,
        nonce: authority_request_nonce(91),
        page: wrong_account_page,
    };
    assert!(matches!(
        wrong_account.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidAuthorityCommitment)
    ));

    // Empty envelope page.
    let mut empty_page = page.clone();
    empty_page.envelopes = RoomScopedAuthorityEnvelopes::new(vec![]).unwrap();
    let empty = RoomScopedFrameKind::AuthorityResponsePage {
        account_id,
        nonce: authority_request_nonce(91),
        page: empty_page,
    };
    assert!(matches!(
        empty.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidAuthorityEnvelopes)
    ));

    // Envelopes not strictly sorted by governance_op_id. The ids are hashes,
    // so order the pair by id explicitly rather than by fixture nonce.
    let device_id = DeviceId::from_bytes([92; 32]);
    let first = root_envelope(account_id, device_id, 93);
    let second = root_envelope(account_id, device_id, 94);
    let (lower, higher) = if first.unsigned.governance_op_id < second.unsigned.governance_op_id {
        (first.clone(), second)
    } else {
        (second, first.clone())
    };
    let mut unsorted_page = page.clone();
    unsorted_page.envelopes = RoomScopedAuthorityEnvelopes::new(vec![higher, lower]).unwrap();
    let unsorted = RoomScopedFrameKind::AuthorityResponsePage {
        account_id,
        nonce: authority_request_nonce(91),
        page: unsorted_page,
    };
    assert!(matches!(
        unsorted.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidAuthorityEnvelopes)
    ));

    // An envelope authored by another account than `account_id`, even
    // though the page's own commitment still (correctly) names `account_id`.
    let foreign_envelope = root_envelope(other_account, device_id, 95);
    let mut foreign_page = page;
    foreign_page.envelopes = RoomScopedAuthorityEnvelopes::new(vec![foreign_envelope]).unwrap();
    let foreign = RoomScopedFrameKind::AuthorityResponsePage {
        account_id,
        nonce: authority_request_nonce(91),
        page: foreign_page,
    };
    assert!(matches!(
        foreign.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidAuthorityEnvelopes)
    ));

    // A structurally invalid commitment (zero account id) fails
    // independently of its envelopes.
    let mut invalid_commitment_page = RoomScopedAuthorityResponsePage {
        commitment: authority_commitment(account_id),
        envelopes: RoomScopedAuthorityEnvelopes::new(vec![first]).unwrap(),
        page_index: 0,
        last: true,
    };
    invalid_commitment_page.commitment.account_id = AccountId::from_bytes([0; 32]);
    let bad_commitment = RoomScopedFrameKind::AuthorityResponsePage {
        account_id,
        nonce: authority_request_nonce(91),
        page: invalid_commitment_page,
    };
    assert!(matches!(
        bad_commitment.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidAuthorityCommitment)
    ));
}

// ---------------------------------------------------------------------------
// ADR 0055 plan slice M11b: live fan-out and digest frames.
// ---------------------------------------------------------------------------

#[test]
fn gossip_frames_match_independent_vectors() {
    for (name, topic) in [
        ("space_topic", space_topic()),
        ("channel_topic", channel_topic()),
    ] {
        assert_eq!(topic.as_bytes().to_vec(), session_vector(name), "{name}");
    }
    // The pushed vector operation is a Space operation, so it travels on the
    // Space topic; every other frame uses the channel topic.
    let push = RoomScopedFrameKind::GossipPush {
        topic: space_topic(),
        entries: push_entries(space_operation(), 300),
        objects: RoomScopedObjectBatch::new(Vec::new()).unwrap(),
    };
    let graft_without_operation = RoomScopedFrameKind::GossipGraft {
        topic: channel_topic(),
        operation_id: None,
        round: 5,
    };
    for (name, kind) in [
        ("push.frame", push),
        ("ihave.frame", gossip_ihave_kind()),
        ("graft.frame", gossip_graft_kind()),
        ("graft_without_operation.frame", graft_without_operation),
        ("prune.frame", gossip_prune_kind()),
        ("heads_digest.frame", heads_digest_kind()),
    ] {
        let value = frame(kind);
        let encoded = encode_canonical_body(&value).unwrap();
        assert_eq!(encoded, session_vector(name), "{name}");
        assert_eq!(
            decode_canonical_body::<RoomScopedFrame>(&encoded).unwrap(),
            value,
            "{name}"
        );
    }
}

#[test]
fn gossip_frame_tags_are_nineteen_to_twenty_three() {
    for (kind, tag) in gossip_kinds().into_iter().zip(19_u8..) {
        let encoded = encode_canonical_body(&frame(kind)).unwrap();
        // `version` is the first byte; the frame-kind tag is the next one.
        assert_eq!(encoded[1], tag);
        let mut unknown = encoded;
        unknown[1] = 99;
        assert!(decode_canonical_body::<RoomScopedFrame>(&unknown).is_err());
    }
}

#[test]
fn gossip_frames_meet_their_exact_bounds() {
    let highest = ROOM_SCOPED_SESSION_GOSSIP_MAX_ROUND;
    let full = ascending_announcements(ROOM_SCOPED_SESSION_GOSSIP_ANNOUNCEMENTS, highest);
    let ihave = gossip_ihave(full.clone());
    let graft = gossip_graft_kind();
    let prune = gossip_prune_kind();
    let digest = heads_digest_kind();
    for (kind, exact) in [
        (ihave, ROOM_SCOPED_SESSION_GOSSIP_IHAVE_FRAME_BYTES),
        (graft, ROOM_SCOPED_SESSION_GOSSIP_GRAFT_FRAME_BYTES),
        (prune, ROOM_SCOPED_SESSION_GOSSIP_PRUNE_FRAME_BYTES),
        (digest, ROOM_SCOPED_SESSION_HEADS_DIGEST_FRAME_BYTES),
    ] {
        assert_eq!(encode_canonical_body(&frame(kind)).unwrap().len(), exact);
    }

    // One announcement more fails at construction, and at decode: the length
    // prefix 256 (0x80 0x02) becomes 257, followed by one more pair.
    let over = ascending_announcements(ROOM_SCOPED_SESSION_GOSSIP_ANNOUNCEMENTS + 1, highest);
    assert!(RoomScopedGossipAnnouncements::new(over).is_err());
    let mut encoded = encode_canonical_body(&frame(gossip_ihave(full))).unwrap();
    assert_eq!(encoded[34..36], [0x80, 0x02]);
    encoded[34] = 0x81;
    encoded.extend_from_slice(&[0xff; 32]);
    encoded.push(0);
    assert!(decode_canonical_body::<RoomScopedFrame>(&encoded).is_err());

    // The largest push, 32 operations at the highest round with 32 of the
    // largest objects, stays inside its ceiling; one operation more fails.
    let entry = RoomScopedGossipPushEntry {
        round: highest,
        operation: anchor(),
    };
    let mut entries = vec![entry; ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS];
    let largest = object_push(ROOM_SCOPED_SESSION_OBJECT_CIPHERTEXT_BYTES);
    let objects = vec![largest; ROOM_SCOPED_SESSION_OBJECTS_PER_BATCH];
    let push = RoomScopedFrameKind::GossipPush {
        topic: channel_topic(),
        entries: RoomScopedGossipPushEntries::new(entries.clone()).unwrap(),
        objects: RoomScopedObjectBatch::new(objects).unwrap(),
    };
    let encoded = encode_canonical_body(&frame(push)).unwrap();
    assert!(encoded.len() <= ROOM_SCOPED_SESSION_GOSSIP_PUSH_BYTES);
    entries.push(entries[0].clone());
    assert!(RoomScopedGossipPushEntries::new(entries).is_err());
}

#[test]
fn gossip_push_requires_every_operation_in_its_topic() {
    // A writer-lane operation travels on its channel's topic, built here
    // rather than taken from a vector.
    gossip_push_kind().validate_shape().unwrap();

    // The Space's topic, another channel's, and the writer lane's own scope
    // id are all the wrong topic for an operation in that lane.
    let other_channel = RoomScopeIdBody {
        channel_id: Some(RoomChannelId::from_bytes([7; 32])),
        ..channel_authority_scope()
    };
    for topic in [
        space_topic(),
        derive_room_scope_id(&other_channel).unwrap(),
        derive_room_scope_id(&writer_scope()).unwrap(),
    ] {
        assert!(matches!(
            with_topic(gossip_push_kind(), topic).validate_shape(),
            Err(RoomScopedSessionShapeError::GossipTopicMismatch)
        ));
    }

    // A Space operation travels on the Space topic, never a channel's.
    let space_push = RoomScopedFrameKind::GossipPush {
        topic: space_topic(),
        entries: push_entries(space_operation(), 0),
        objects: RoomScopedObjectBatch::new(Vec::new()).unwrap(),
    };
    space_push.validate_shape().unwrap();
    assert!(matches!(
        with_topic(space_push, channel_topic()).validate_shape(),
        Err(RoomScopedSessionShapeError::GossipTopicMismatch)
    ));

    // An operation failing integrity, an empty push, and an object whose
    // ciphertext disagrees with its commitment, exactly as in `OpsPush`.
    let mut broken = anchor();
    broken.unsigned.operation_id = RoomOperationId::from_bytes([0; 32]);
    let invalid = RoomScopedFrameKind::GossipPush {
        topic: channel_topic(),
        entries: push_entries(broken, 0),
        objects: RoomScopedObjectBatch::new(Vec::new()).unwrap(),
    };
    assert!(matches!(
        invalid.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidOperation)
    ));
    let empty = RoomScopedFrameKind::GossipPush {
        topic: channel_topic(),
        entries: RoomScopedGossipPushEntries::new(Vec::new()).unwrap(),
        objects: RoomScopedObjectBatch::new(Vec::new()).unwrap(),
    };
    assert!(matches!(
        empty.validate_shape(),
        Err(RoomScopedSessionShapeError::EmptyGossipPush)
    ));
    let mismatched_object = RoomScopedObjectPush {
        commitment: object_commitment(2000),
        ciphertext: BoundedBytes::new(vec![9_u8; 2001]).unwrap(),
    };
    let bad_object = RoomScopedFrameKind::GossipPush {
        topic: channel_topic(),
        entries: push_entries(anchor(), 0),
        objects: RoomScopedObjectBatch::new(vec![mismatched_object]).unwrap(),
    };
    assert!(matches!(
        bad_object.validate_shape(),
        Err(RoomScopedSessionShapeError::ObjectCiphertextLengthMismatch)
    ));
}

#[test]
fn gossip_rounds_stop_at_the_highest_delivery_round() {
    for round in [0, ROOM_SCOPED_SESSION_GOSSIP_MAX_ROUND] {
        for kind in gossip_kinds_at_round(round) {
            kind.validate_shape().unwrap();
        }
    }
    for round in [ROOM_SCOPED_SESSION_GOSSIP_MAX_ROUND + 1, u16::MAX] {
        for kind in gossip_kinds_at_round(round) {
            assert!(matches!(
                kind.validate_shape(),
                Err(RoomScopedSessionShapeError::InvalidGossipRound)
            ));
        }
    }

    // The vector graft's round is 1,024 (0x80 0x08); one more fails to decode.
    let mut encoded = session_vector("graft.frame");
    let round_at = encoded.len() - 2;
    assert_eq!(encoded[round_at..], [0x80, 0x08]);
    encoded[round_at] = 0x81;
    assert!(decode_canonical_body::<RoomScopedFrame>(&encoded).is_err());
}

#[test]
fn gossip_ihave_needs_sorted_unique_nonzero_ids() {
    gossip_ihave_kind().validate_shape().unwrap();
    assert!(matches!(
        gossip_ihave(Vec::new()).validate_shape(),
        Err(RoomScopedSessionShapeError::EmptySelector)
    ));
    for announcements in [
        vec![announcement(11, 0), announcement(10, 0)],
        vec![announcement(10, 0), announcement(10, 1)],
        vec![announcement(0, 0), announcement(10, 0)],
    ] {
        assert!(matches!(
            gossip_ihave(announcements).validate_shape(),
            Err(RoomScopedSessionShapeError::InvalidSelector)
        ));
    }
}

#[test]
fn gossip_frames_reject_zero_topics_ids_and_digests() {
    let zero_topic = RoomScopeId::from_bytes([0; 32]);
    for kind in gossip_kinds() {
        assert!(matches!(
            with_topic(kind, zero_topic).validate_shape(),
            Err(RoomScopedSessionShapeError::InvalidGossipTopic)
        ));
    }
    let zero_graft = RoomScopedFrameKind::GossipGraft {
        topic: channel_topic(),
        operation_id: Some(RoomOperationId::from_bytes([0; 32])),
        round: 0,
    };
    assert!(matches!(
        zero_graft.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidSelector)
    ));
    let zero_digest = RoomScopedFrameKind::HeadsDigest {
        topic: channel_topic(),
        digest: RoomScopedHeadsDigest::from_bytes([0; 32]),
        request: false,
    };
    assert!(matches!(
        zero_digest.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidHeadsDigest)
    ));

    // The request flag is the digest frame's last byte; only 0 and 1 decode.
    let mut encoded = session_vector("heads_digest.frame");
    assert_eq!(encoded.last(), Some(&1));
    *encoded.last_mut().unwrap() = 0;
    decode_canonical_body::<RoomScopedFrame>(&encoded).unwrap();
    *encoded.last_mut().unwrap() = 2;
    assert!(decode_canonical_body::<RoomScopedFrame>(&encoded).is_err());
}

#[test]
fn gossip_topic_is_the_space_or_the_channel_authority_scope() {
    // The Space governance scope, and every operation in it, is one topic.
    let space = space_scope();
    for scope in [space, space_operation().unsigned.id_body.scope] {
        assert_eq!(
            derive_room_scoped_gossip_topic(&scope).unwrap(),
            Some(space_topic())
        );
    }
    // A channel's authority scope and every writer lane in the channel share
    // the channel authority scope's id.
    for scope in [
        channel_authority_scope(),
        writer_scope(),
        anchor().unsigned.id_body.scope,
    ] {
        assert_eq!(
            derive_room_scoped_gossip_topic(&scope).unwrap(),
            Some(channel_topic())
        );
    }
    // Admin control and account catalog scopes belong to no topic.
    let admin = RoomScopeIdBody {
        kind: RoomScopeKind::ADMIN_CONTROL,
        ..space
    };
    let catalog = RoomScopeIdBody {
        kind: RoomScopeKind::ACCOUNT_CATALOG,
        subject_account_id: Some(AccountId::from_bytes([3; 32])),
        ..space
    };
    for scope in [admin, catalog] {
        assert_eq!(derive_room_scoped_gossip_topic(&scope).unwrap(), None);
    }
}

#[test]
fn heads_digest_matches_independent_vectors() {
    let topic = channel_topic();
    let empty = heads_digest_of(topic, &[]);
    assert_eq!(
        empty.as_bytes().to_vec(),
        session_vector("heads_digest.empty")
    );
    let digest = heads_digest_of(topic, &heads_digest_input());
    assert_eq!(
        digest.as_bytes().to_vec(),
        session_vector("heads_digest.digest")
    );
}

#[test]
fn heads_digest_is_canonical_and_binds_topic_scopes_and_heads() {
    let topic = channel_topic();
    let input = heads_digest_input();
    let digest = heads_digest_of(topic, &input);

    // Delivery order, a head repeated in a second entry for its scope, and
    // scopes without heads change nothing.
    let mut shuffled: Vec<_> = input.iter().rev().cloned().collect();
    shuffled[2].1.reverse();
    shuffled.push((scope_id(0x31), vec![head(0x41)]));
    shuffled.push((scope_id(0x33), Vec::new()));
    assert_eq!(heads_digest_of(topic, &shuffled), digest);

    // Another topic, a head under another scope, or a missing head change it.
    assert_ne!(heads_digest_of(space_topic(), &input), digest);
    let mut moved = input.clone();
    moved[1].0 = scope_id(0x32);
    assert_ne!(heads_digest_of(topic, &moved), digest);
    let mut missing = input;
    missing[0].1.truncate(1);
    assert_ne!(heads_digest_of(topic, &missing), digest);
}

// ---------------------------------------------------------------------------
// Plan milestone M12: voice presence frames.
// ---------------------------------------------------------------------------

#[test]
fn voice_frames_match_independent_vectors() {
    let state: SignedVoiceState = decode_canonical_body(&voice_vector("state.signed")).unwrap();
    for (name, kind) in [
        ("frame", voice_states_kind(vec![state])),
        ("request_frame", voice_state_request_kind()),
    ] {
        let value = frame(kind);
        let encoded = encode_canonical_body(&value).unwrap();
        assert_eq!(encoded, voice_vector(name), "{name}");
        assert_eq!(
            decode_canonical_body::<RoomScopedFrame>(&encoded).unwrap(),
            value,
            "{name}"
        );
    }
}

#[test]
fn voice_frame_tags_are_twenty_four_and_twenty_five() {
    for (kind, tag) in [voice_state_kind(), voice_state_request_kind()]
        .into_iter()
        .zip(24_u8..)
    {
        let encoded = encode_canonical_body(&frame(kind)).unwrap();
        // `version` is the first byte; the frame-kind tag is the next one.
        assert_eq!(encoded[1], tag);
        let mut unknown = encoded;
        unknown[1] = 99;
        assert!(decode_canonical_body::<RoomScopedFrame>(&unknown).is_err());
    }
}

#[test]
fn voice_frames_meet_their_exact_bounds() {
    // Sixteen states with every core varint at its widest fill the frame
    // exactly, but for each state's region: one zero length byte of the
    // 256 its bound allows.
    let maximal = |account: u8| {
        signed_voice_state(VoiceStateUnsigned {
            device_generation: u32::MAX,
            sequence: u64::MAX,
            created_at_ms: u64::MAX,
            ..voice_state_unsigned(account, 5)
        })
    };
    let count = u8::try_from(ROOM_SCOPED_SESSION_VOICE_STATES).unwrap();
    let full: Vec<_> = (1..=count).map(maximal).collect();
    let mut encoded = encode_canonical_body(&frame(voice_states_kind(full.clone()))).unwrap();
    assert_eq!(
        encoded.len(),
        ROOM_SCOPED_SESSION_VOICE_STATE_FRAME_BYTES
            - ROOM_SCOPED_SESSION_VOICE_STATES * (VOICE_STATE_EXTENSION_BYTES - 1)
    );
    assert_eq!(
        encode_canonical_body(&frame(voice_state_request_kind()))
            .unwrap()
            .len(),
        ROOM_SCOPED_SESSION_VOICE_STATE_REQUEST_FRAME_BYTES
    );

    // One state more fails at construction, and at decode: the length
    // prefix 16 becomes 17, followed by one more maximal state.
    let mut over = full;
    over.push(maximal(count + 1));
    assert!(RoomScopedVoiceStates::new(over).is_err());
    assert_eq!(encoded[34], 16);
    encoded[34] = 17;
    encoded.extend_from_slice(&encode_canonical_body(&maximal(count + 1)).unwrap());
    assert!(decode_canonical_body::<RoomScopedFrame>(&encoded).is_err());
}

#[test]
fn voice_state_frame_carries_only_valid_states_of_its_topic() {
    voice_state_kind().validate_shape().unwrap();
    assert!(matches!(
        voice_states_kind(Vec::new()).validate_shape(),
        Err(RoomScopedSessionShapeError::EmptyVoiceStates)
    ));

    // A state of another channel or another Space, or the right state on the
    // Space's topic, belongs to another topic.
    let other_channel = VoiceStateUnsigned {
        channel_id: RoomChannelId::from_bytes([7; 32]),
        ..voice_state_unsigned(3, 5)
    };
    let other_room = VoiceStateUnsigned {
        room_id: RoomId::from_bytes([8; 32]),
        ..voice_state_unsigned(3, 5)
    };
    for state in [other_channel, other_room] {
        assert!(matches!(
            voice_states_kind(vec![signed_voice_state(state)]).validate_shape(),
            Err(RoomScopedSessionShapeError::VoiceStateTopicMismatch)
        ));
    }
    let on_space_topic = RoomScopedFrameKind::VoiceState {
        topic: space_topic(),
        states: RoomScopedVoiceStates::new(vec![voice_state(3, 5)]).unwrap(),
    };
    assert!(matches!(
        on_space_topic.validate_shape(),
        Err(RoomScopedSessionShapeError::VoiceStateTopicMismatch)
    ));

    // A malformed state: a leaving state still muted, or a zero signature.
    let muted_leaving = VoiceStateUnsigned {
        flags: VoiceStateFlags::LEAVING | VoiceStateFlags::SELF_MUTED,
        ..voice_state_unsigned(4, 5)
    };
    let mut unsigned_state = voice_state(4, 5);
    unsigned_state.device_signature = Ed25519Signature::from_bytes([0; 64]);
    for invalid in [signed_voice_state(muted_leaving), unsigned_state] {
        assert!(matches!(
            voice_states_kind(vec![voice_state(3, 5), invalid]).validate_shape(),
            Err(RoomScopedSessionShapeError::InvalidVoiceState)
        ));
    }

    // The same on decode: the vector frame with its state's signature zeroed.
    let mut encoded = voice_vector("frame");
    let signature_at = encoded.len() - 64;
    encoded[signature_at..].fill(0);
    assert!(decode_canonical_body::<RoomScopedFrame>(&encoded).is_err());
}

#[test]
fn voice_state_frame_orders_states_by_account_then_device() {
    voice_states_kind(vec![
        voice_state(3, 5),
        voice_state(3, 6),
        voice_state(4, 1),
    ])
    .validate_shape()
    .unwrap();

    // A later join of the same device is still the same device.
    let rejoined = signed_voice_state(VoiceStateUnsigned {
        join_id: VoiceJoinId::from_bytes([0x70; 16]),
        ..voice_state_unsigned(3, 5)
    });
    for states in [
        vec![voice_state(4, 5), voice_state(3, 5)],
        vec![voice_state(3, 6), voice_state(3, 5)],
        vec![voice_state(3, 5), voice_state(3, 5)],
        vec![voice_state(3, 5), rejoined],
    ] {
        assert!(matches!(
            voice_states_kind(states).validate_shape(),
            Err(RoomScopedSessionShapeError::InvalidVoiceStateOrder)
        ));
    }
}

#[test]
fn voice_frames_reject_zero_topics() {
    let zero_topic = RoomScopeId::from_bytes([0; 32]);
    let states = RoomScopedFrameKind::VoiceState {
        topic: zero_topic,
        states: RoomScopedVoiceStates::new(vec![voice_state(3, 5)]).unwrap(),
    };
    let request = RoomScopedFrameKind::VoiceStateRequest { topic: zero_topic };
    for kind in [states, request] {
        assert!(matches!(
            kind.validate_shape(),
            Err(RoomScopedSessionShapeError::InvalidGossipTopic)
        ));
    }
}

// ---------------------------------------------------------------------------
// Plan slice M07e1 (ADR 0055 owner decision 57): delivery evidence.
// ---------------------------------------------------------------------------

#[test]
fn ops_admitted_frame_tag_is_twenty_six() {
    let value = frame(ops_admitted_kind());
    let encoded = encode_canonical_body(&value).unwrap();
    // `version` is the first byte; the frame-kind tag is the next one.
    assert_eq!(encoded[1], 26);
    assert_eq!(
        decode_canonical_body::<RoomScopedFrame>(&encoded).unwrap(),
        value
    );
    let mut unknown = encoded;
    unknown[1] = 99;
    assert!(decode_canonical_body::<RoomScopedFrame>(&unknown).is_err());
}

#[test]
fn ops_admitted_frame_meets_its_exact_bound() {
    // Sixty-four ids fill the frame exactly.
    let full = ascending_operation_ids(ROOM_SCOPED_SESSION_ADMITTED_OPERATIONS);
    let mut encoded = encode_canonical_body(&frame(ops_admitted(writer_scope(), full))).unwrap();
    assert_eq!(encoded.len(), ROOM_SCOPED_SESSION_OPS_ADMITTED_FRAME_BYTES);

    // One id more fails at construction, and at decode: the length prefix
    // after the V1 byte, the tag and the 133-byte writer lane, 64, becomes
    // 65, followed by one more id.
    let over = ascending_operation_ids(ROOM_SCOPED_SESSION_ADMITTED_OPERATIONS + 1);
    let extra = *over.last().unwrap();
    assert!(RoomScopedAdmittedOpsList::new(over).is_err());
    let prefix_at = 1 + 1 + 133;
    assert_eq!(
        usize::from(encoded[prefix_at]),
        ROOM_SCOPED_SESSION_ADMITTED_OPERATIONS
    );
    encoded[prefix_at] += 1;
    encoded.extend_from_slice(extra.as_bytes());
    assert!(decode_canonical_body::<RoomScopedFrame>(&encoded).is_err());
}

#[test]
fn ops_admitted_needs_a_writer_lane_and_sorted_unique_nonzero_ids() {
    ops_admitted_kind().validate_shape().unwrap();
    assert!(matches!(
        ops_admitted(writer_scope(), Vec::new()).validate_shape(),
        Err(RoomScopedSessionShapeError::EmptySelector)
    ));
    let ids = ascending_operation_ids(2);
    let (first, second) = (ids[0], ids[1]);
    let zero = RoomOperationId::from_bytes([0; 32]);
    for ids in [vec![second, first], vec![first, first], vec![zero, first]] {
        assert!(matches!(
            ops_admitted(writer_scope(), ids).validate_shape(),
            Err(RoomScopedSessionShapeError::InvalidSelector)
        ));
    }

    // Another kind of scope, or a writer lane without its membership
    // incarnation, is no writer lane.
    let mut without_incarnation = writer_scope();
    without_incarnation.authority_grant_id = None;
    for scope in [
        space_scope(),
        channel_authority_scope(),
        without_incarnation,
    ] {
        assert!(matches!(
            ops_admitted(scope, vec![first]).validate_shape(),
            Err(RoomScopedSessionShapeError::InvalidOpsAdmittedScope)
        ));
    }

    // The same on decode: the fixture frame with its last id zeroed.
    let mut encoded = encode_canonical_body(&frame(ops_admitted_kind())).unwrap();
    let last_id_at = encoded.len() - 32;
    encoded[last_id_at..].fill(0);
    assert!(decode_canonical_body::<RoomScopedFrame>(&encoded).is_err());
}

// ---------------------------------------------------------------------------
// Plan slice S44a (ADR 0055 owner decisions 77, 78 and 82): presence and
// typing frames.
// ---------------------------------------------------------------------------

#[test]
fn presence_and_typing_frames_match_independent_vectors() {
    let assert_vector = |kind: RoomScopedFrameKind, expected: Vec<u8>| {
        let value = frame(kind);
        let encoded = encode_canonical_body(&value).unwrap();
        assert_eq!(encoded, expected);
        assert_eq!(
            decode_canonical_body::<RoomScopedFrame>(&encoded).unwrap(),
            value
        );
    };
    let state = decode_canonical_body(&presence_vector("state.signed")).unwrap();
    let states = presence_states_kind(vec![state]);
    assert_vector(states, presence_vector("frame"));
    let request = presence_request_kind(true);
    assert_vector(request, presence_vector("request_frame"));
    let signal = decode_canonical_body(&typing_vector("typing.signed")).unwrap();
    let typing = RoomScopedFrameKind::Typing {
        topic: channel_topic(),
        signal,
    };
    assert_vector(typing, typing_vector("frame"));
}

#[test]
fn presence_and_typing_frame_tags_are_twenty_seven_to_twenty_nine() {
    let kinds = [
        presence_state_kind(),
        presence_request_kind(false),
        typing_kind(),
    ];
    for (kind, tag) in kinds.into_iter().zip(27_u8..) {
        let encoded = encode_canonical_body(&frame(kind)).unwrap();
        // `version` is the first byte; the frame-kind tag is the next one.
        assert_eq!(encoded[1], tag);
        let mut unknown = encoded;
        unknown[1] = 99;
        assert!(decode_canonical_body::<RoomScopedFrame>(&unknown).is_err());
    }
}

// ---------------------------------------------------------------------------
// Plan slice S37f (ADR 0055 owner decision 68): JoinAlreadyMember.
// ---------------------------------------------------------------------------

#[test]
fn join_already_member_frame_is_tag_thirty_with_no_body() {
    let value = frame(RoomScopedFrameKind::JoinAlreadyMember);
    value.validate_shape().unwrap();
    let encoded = encode_canonical_body(&value).unwrap();
    assert_eq!(encoded, session_vector("join_already_member.frame"));
    assert_eq!(
        decode_canonical_body::<RoomScopedFrame>(&encoded).unwrap(),
        value
    );

    // A byte after the empty body is refused, and so is the next tag.
    let mut trailing = encoded.clone();
    trailing.push(0);
    assert!(decode_canonical_body::<RoomScopedFrame>(&trailing).is_err());
    let mut unknown = encoded;
    unknown[1] = 99;
    assert!(decode_canonical_body::<RoomScopedFrame>(&unknown).is_err());
}

#[test]
fn presence_and_typing_frames_meet_their_exact_bounds() {
    // Thirty-two states with every varint at its widest fill the frame
    // exactly.
    let maximal = |account: u8| {
        signed_presence_state(PresenceStateUnsigned {
            device_generation: u32::MAX,
            sequence: u64::MAX,
            created_at_ms: u64::MAX,
            ..presence_state_unsigned(account, 5)
        })
    };
    let count = u8::try_from(ROOM_SCOPED_SESSION_PRESENCE_STATES).unwrap();
    let full: Vec<_> = (1..=count).map(maximal).collect();
    let mut encoded = encode_canonical_body(&frame(presence_states_kind(full.clone()))).unwrap();
    // Every core varint at its widest fills the frame but for each state's
    // region: one zero length byte of the 256 its bound allows.
    assert_eq!(
        encoded.len(),
        ROOM_SCOPED_SESSION_PRESENCE_STATE_FRAME_BYTES
            - ROOM_SCOPED_SESSION_PRESENCE_STATES * (PRESENCE_STATE_EXTENSION_BYTES - 1)
    );
    assert_eq!(ROOM_SCOPED_SESSION_PRESENCE_STATE_FRAME_BYTES, 14_755);
    for with_last_seen in [false, true] {
        let request = RoomScopedFrameKind::PresenceRequest {
            topic: space_topic(),
            with_last_seen,
            after: Some(account(0xff)),
        };
        assert_eq!(
            encode_canonical_body(&frame(request)).unwrap().len(),
            ROOM_SCOPED_SESSION_PRESENCE_REQUEST_FRAME_BYTES
        );
    }
    let widest_signal = TypingSignalUnsigned {
        device_generation: u32::MAX,
        created_at_ms: u64::MAX,
        ..typing_signal_unsigned(3)
    };
    assert_eq!(
        encode_canonical_body(&frame(typing_kind_of(channel_topic(), widest_signal)))
            .unwrap()
            .len(),
        ROOM_SCOPED_SESSION_TYPING_FRAME_BYTES - hub_core::limits::SMALL_EXTENSION_BYTES
    );
    assert_eq!(
        ROOM_SCOPED_SESSION_TYPING_FRAME_BYTES,
        245 + hub_core::limits::SMALL_EXTENSION_BYTES
    );

    // One state more fails at construction, and at decode: the length
    // prefix 32 becomes 33, followed by one more maximal state.
    let mut over = full;
    over.push(maximal(count + 1));
    assert!(RoomScopedPresenceStates::new(over).is_err());
    assert_eq!(encoded[34], 32);
    encoded[34] = 33;
    encoded.extend_from_slice(&encode_canonical_body(&maximal(count + 1)).unwrap());
    assert!(decode_canonical_body::<RoomScopedFrame>(&encoded).is_err());

    // `with_last_seen` is one strict Postcard bool byte.
    let mut request = presence_vector("request_frame");
    assert_eq!(request[34], 1);
    request[34] = 2;
    assert!(decode_canonical_body::<RoomScopedFrame>(&request).is_err());
}

#[test]
fn presence_state_frame_carries_only_valid_states_of_its_topic() {
    presence_state_kind().validate_shape().unwrap();
    assert!(matches!(
        presence_states_kind(Vec::new()).validate_shape(),
        Err(RoomScopedSessionShapeError::EmptyPresenceStates)
    ));

    // A state of another Space, or the right state on a channel's topic,
    // belongs to another topic.
    let other_room = PresenceStateUnsigned {
        room_id: RoomId::from_bytes([8; 32]),
        ..presence_state_unsigned(3, 5)
    };
    assert!(matches!(
        presence_states_kind(vec![signed_presence_state(other_room)]).validate_shape(),
        Err(RoomScopedSessionShapeError::PresenceStateTopicMismatch)
    ));
    let on_channel_topic = RoomScopedFrameKind::PresenceState {
        topic: channel_topic(),
        states: RoomScopedPresenceStates::new(vec![presence_state(3, 5)]).unwrap(),
    };
    assert!(matches!(
        on_channel_topic.validate_shape(),
        Err(RoomScopedSessionShapeError::PresenceStateTopicMismatch)
    ));

    // A malformed state: hidden while online, or a zero signature.
    let hidden_online = PresenceStateUnsigned {
        flags: PresenceFlags::HIDDEN,
        ..presence_state_unsigned(4, 5)
    };
    let mut unsigned_state = presence_state(4, 5);
    unsigned_state.device_signature = Ed25519Signature::from_bytes([0; 64]);
    for invalid in [signed_presence_state(hidden_online), unsigned_state] {
        assert!(matches!(
            presence_states_kind(vec![presence_state(3, 5), invalid]).validate_shape(),
            Err(RoomScopedSessionShapeError::InvalidPresenceState)
        ));
    }

    // The same on decode: the vector frame with its state's signature zeroed.
    let mut encoded = presence_vector("frame");
    let signature_at = encoded.len() - 64;
    encoded[signature_at..].fill(0);
    assert!(decode_canonical_body::<RoomScopedFrame>(&encoded).is_err());
}

#[test]
fn presence_state_frame_orders_states_by_account_then_device() {
    presence_states_kind(vec![
        presence_state(3, 5),
        presence_state(3, 6),
        presence_state(4, 1),
    ])
    .validate_shape()
    .unwrap();

    // A later incarnation of the same device is still the same device.
    let restarted = signed_presence_state(PresenceStateUnsigned {
        incarnation: PresenceIncarnation::from_bytes([0x70; 16]),
        ..presence_state_unsigned(3, 5)
    });
    for states in [
        vec![presence_state(4, 5), presence_state(3, 5)],
        vec![presence_state(3, 6), presence_state(3, 5)],
        vec![presence_state(3, 5), presence_state(3, 5)],
        vec![presence_state(3, 5), restarted],
    ] {
        assert!(matches!(
            presence_states_kind(states).validate_shape(),
            Err(RoomScopedSessionShapeError::InvalidPresenceStateOrder)
        ));
    }
}

#[test]
fn typing_frame_carries_only_a_valid_signal_of_its_topic() {
    typing_kind().validate_shape().unwrap();

    // A signal of another channel or another Space, or the right signal on
    // the Space's topic, belongs to another topic.
    let other_channel = TypingSignalUnsigned {
        channel_id: RoomChannelId::from_bytes([7; 32]),
        ..typing_signal_unsigned(3)
    };
    let other_room = TypingSignalUnsigned {
        room_id: RoomId::from_bytes([8; 32]),
        ..typing_signal_unsigned(3)
    };
    for kind in [
        typing_kind_of(channel_topic(), other_channel),
        typing_kind_of(channel_topic(), other_room),
        typing_kind_of(space_topic(), typing_signal_unsigned(3)),
    ] {
        assert!(matches!(
            kind.validate_shape(),
            Err(RoomScopedSessionShapeError::TypingSignalTopicMismatch)
        ));
    }

    // A malformed signal: a zero device generation, or a zero signature.
    let zero_generation = TypingSignalUnsigned {
        device_generation: 0,
        ..typing_signal_unsigned(3)
    };
    let mut unsigned_signal = typing_kind();
    if let RoomScopedFrameKind::Typing { signal, .. } = &mut unsigned_signal {
        signal.device_signature = Ed25519Signature::from_bytes([0; 64]);
    }
    for kind in [
        typing_kind_of(channel_topic(), zero_generation),
        unsigned_signal,
    ] {
        assert!(matches!(
            kind.validate_shape(),
            Err(RoomScopedSessionShapeError::InvalidTypingSignal)
        ));
    }

    // The same on decode: the vector frame with its signal's signature
    // zeroed.
    let mut encoded = typing_vector("frame");
    let signature_at = encoded.len() - 64;
    encoded[signature_at..].fill(0);
    assert!(decode_canonical_body::<RoomScopedFrame>(&encoded).is_err());
}

#[test]
fn presence_and_typing_frames_reject_zero_topics() {
    let zero_topic = RoomScopeId::from_bytes([0; 32]);
    let states = RoomScopedFrameKind::PresenceState {
        topic: zero_topic,
        states: RoomScopedPresenceStates::new(vec![presence_state(3, 5)]).unwrap(),
    };
    let request = RoomScopedFrameKind::PresenceRequest {
        topic: zero_topic,
        with_last_seen: true,
        after: None,
    };
    let typing = typing_kind_of(zero_topic, typing_signal_unsigned(3));
    for kind in [states, request, typing] {
        assert!(matches!(
            kind.validate_shape(),
            Err(RoomScopedSessionShapeError::InvalidGossipTopic)
        ));
    }
}

// ---------------------------------------------------------------------------
// Plan slice S47b (ADR 0039): member profile frames.
// ---------------------------------------------------------------------------

#[test]
fn member_profile_frames_match_independent_vectors() {
    let card = decode_canonical_body(&member_profile_vector("card.signed")).unwrap();
    let cards = frame(member_profiles_kind_of(space_topic(), vec![card]));
    let encoded = encode_canonical_body(&cards).unwrap();
    assert_eq!(encoded, member_profile_vector("frame"));
    assert_eq!(
        decode_canonical_body::<RoomScopedFrame>(&encoded).unwrap(),
        cards
    );
}

#[test]
fn member_profile_frame_tag_is_thirty_one_and_thirty_two_stays_unknown() {
    let encoded = encode_canonical_body(&frame(member_profiles_kind())).unwrap();
    // `version` is the first byte; the frame-kind tag is the next one.
    assert_eq!(encoded[1], 31);
    let mut unknown = encoded;
    unknown[1] = 99;
    assert!(decode_canonical_body::<RoomScopedFrame>(&unknown).is_err());

    // 32 named the whole-Space card request, gone with P-PRESENCE-SCALE: a
    // frame of it is unknown, as any tag this build does not know.
    let mut retired = presence_gossip_vector("presence_prune");
    retired[1] = 32;
    assert!(matches!(
        decode_canonical_body::<RoomScopedFrame>(&retired),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(32)))
    ));
}

#[test]
fn member_profile_frames_meet_their_exact_bounds() {
    // Eight cards with every varint and the name at their widest, each
    // naming the largest photo, fill the frame but for each card's region:
    // 38 of the 256 bytes its bound allows.
    let maximal = |account: u8| {
        member_profile_card_of(RoomMemberProfileCardUnsigned {
            manifest_generation: u32::MAX,
            signer_device_generation: u32::MAX,
            profile_revision: MAX_JS_SAFE_INTEGER,
            display_name: ProfileDisplayName::new("a".repeat(128)).unwrap(),
            issued_at_ms: u64::MAX,
            ext: MemberCardExt {
                photo: Some(MemberPhoto {
                    hash: CiphertextBlobHash::from_bytes([0x70; 32]),
                    bytes: u32::try_from(hub_core::limits::PROFILE_SMALL_AVATAR_BYTES).unwrap(),
                }),
                ..MemberCardExt::default()
            },
            ..member_profile_unsigned(account)
        })
    };
    let count = u8::try_from(ROOM_SCOPED_SESSION_MEMBER_PROFILE_CARDS).unwrap();
    let full: Vec<_> = (1..=count).map(maximal).collect();
    let mut encoded =
        encode_canonical_body(&frame(member_profiles_kind_of(space_topic(), full.clone())))
            .unwrap();
    assert_eq!(
        encoded.len(),
        ROOM_SCOPED_SESSION_MEMBER_PROFILES_FRAME_BYTES
            - ROOM_SCOPED_SESSION_MEMBER_PROFILE_CARDS
                * (ROOM_MEMBER_PROFILE_CARD_EXTENSION_BYTES - 38)
    );
    assert_eq!(ROOM_SCOPED_SESSION_MEMBER_PROFILES_FRAME_BYTES, 5_155);

    // One card more fails at construction, and at decode: the length prefix
    // 8 becomes 9, followed by one more maximal card.
    let mut over = full;
    over.push(maximal(count + 1));
    assert!(RoomScopedMemberProfileCards::new(over).is_err());
    assert_eq!(encoded[34], count);
    encoded[34] = count + 1;
    encoded.extend_from_slice(&encode_canonical_body(&maximal(count + 1)).unwrap());
    assert!(decode_canonical_body::<RoomScopedFrame>(&encoded).is_err());
}

#[test]
fn member_profiles_frame_carries_only_valid_cards_of_its_topic() {
    member_profiles_kind().validate_shape().unwrap();
    assert!(matches!(
        member_profiles_kind_of(space_topic(), Vec::new()).validate_shape(),
        Err(RoomScopedSessionShapeError::EmptyMemberProfileCards)
    ));

    // A card of another Space, or the right card on a channel's topic,
    // belongs to another topic: a card never crosses Spaces.
    let other_room = RoomMemberProfileCardUnsigned {
        room_id: RoomId::from_bytes([8; 32]),
        ..member_profile_unsigned(3)
    };
    for kind in [
        member_profiles_kind_of(space_topic(), vec![member_profile_card_of(other_room)]),
        member_profiles_kind_of(channel_topic(), vec![member_profile_card(3)]),
    ] {
        assert!(matches!(
            kind.validate_shape(),
            Err(RoomScopedSessionShapeError::MemberProfileCardTopicMismatch)
        ));
    }

    // A malformed card: an empty name, or a zero signature.
    let nameless = RoomMemberProfileCardUnsigned {
        display_name: ProfileDisplayName::new(String::new()).unwrap(),
        ..member_profile_unsigned(4)
    };
    let mut unsigned_card = member_profile_card(4);
    unsigned_card.device_signature = Ed25519Signature::from_bytes([0; 64]);
    for invalid in [member_profile_card_of(nameless), unsigned_card] {
        assert!(matches!(
            member_profiles_kind_of(space_topic(), vec![member_profile_card(3), invalid])
                .validate_shape(),
            Err(RoomScopedSessionShapeError::InvalidMemberProfileCard)
        ));
    }

    // The same on decode: the vector frame with its card's signature zeroed.
    let mut encoded = member_profile_vector("frame");
    let signature_at = encoded.len() - 64;
    encoded[signature_at..].fill(0);
    assert!(decode_canonical_body::<RoomScopedFrame>(&encoded).is_err());
}

#[test]
fn member_profiles_frame_orders_cards_by_account() {
    for cards in [
        vec![member_profile_card(4), member_profile_card(3)],
        vec![member_profile_card(3), member_profile_card(3)],
    ] {
        assert!(matches!(
            member_profiles_kind_of(space_topic(), cards).validate_shape(),
            Err(RoomScopedSessionShapeError::InvalidMemberProfileCardOrder)
        ));
    }
}

#[test]
fn member_profile_frames_reject_zero_topics() {
    let zero_topic = RoomScopeId::from_bytes([0; 32]);
    let cards = member_profiles_kind_of(zero_topic, vec![member_profile_card(3)]);
    let request = RoomScopedFrameKind::MemberCardsRequest {
        topic: zero_topic,
        wanted: RoomScopedWantedCards::new(vec![wanted_card(3, 0)]).unwrap(),
    };
    for kind in [cards, request] {
        assert!(matches!(
            kind.validate_shape(),
            Err(RoomScopedSessionShapeError::InvalidGossipTopic)
        ));
    }
}

// ---------------------------------------------------------------------------
// Presence gossip, paged and named presence, viewing, card
// and mention frames.
// ---------------------------------------------------------------------------

#[test]
fn presence_gossip_frames_match_independent_vectors() {
    for (kind, name) in presence_gossip_kinds() {
        let value = frame(kind);
        let encoded = encode_canonical_body(&value).unwrap();
        assert_eq!(encoded, presence_gossip_vector(name), "{name}");
        assert_eq!(
            decode_canonical_body::<RoomScopedFrame>(&encoded).unwrap(),
            value,
            "{name}"
        );
        // A byte past the frame is refused.
        let mut trailing = encoded;
        trailing.push(0);
        assert!(
            decode_canonical_body::<RoomScopedFrame>(&trailing).is_err(),
            "{name}"
        );
    }
}

#[test]
fn presence_gossip_frame_tags_are_thirty_six_to_forty_seven() {
    let tags: Vec<u8> = presence_gossip_kinds()
        .into_iter()
        .map(|(kind, _)| encode_canonical_body(&frame(kind)).unwrap()[1])
        .collect();
    assert_eq!(
        tags,
        vec![36, 37, 38, 39, 40, 41, 42, 43, 43, 44, 45, 46, 47]
    );
}

#[test]
fn presence_gossip_frames_meet_their_exact_bounds() {
    let widest_state = |account: u8| {
        signed_presence_state(PresenceStateUnsigned {
            device_generation: u32::MAX,
            sequence: u64::MAX,
            created_at_ms: u64::MAX,
            ..presence_state_unsigned(account, 5)
        })
    };
    let count = u8::try_from(ROOM_SCOPED_SESSION_PRESENCE_STATES).unwrap();
    let push = RoomScopedFrameKind::PresencePush {
        topic: space_topic(),
        entries: RoomScopedPresencePushEntries::new(
            (1..=count)
                .map(|account| RoomScopedPresencePushEntry {
                    round: ROOM_SCOPED_SESSION_GOSSIP_MAX_ROUND,
                    state: widest_state(account),
                })
                .collect(),
        )
        .unwrap(),
    };
    assert_eq!(
        encode_canonical_body(&frame(push)).unwrap().len(),
        ROOM_SCOPED_SESSION_PRESENCE_PUSH_FRAME_BYTES
            - ROOM_SCOPED_SESSION_PRESENCE_STATES * (PRESENCE_STATE_EXTENSION_BYTES - 1)
    );
    assert_eq!(ROOM_SCOPED_SESSION_PRESENCE_PUSH_FRAME_BYTES, 14_819);

    let accounts = |count: usize| -> Vec<AccountId> {
        (1..=count)
            .map(|byte| account(u8::try_from(byte).unwrap()))
            .collect()
    };
    let full = accounts(ROOM_SCOPED_SESSION_PRESENCE_QUERY_ACCOUNTS);
    for (kind, bound) in [
        (
            presence_request_end_kind(),
            ROOM_SCOPED_SESSION_PRESENCE_REQUEST_END_FRAME_BYTES,
        ),
        (
            presence_query_kind(full.clone()),
            ROOM_SCOPED_SESSION_PRESENCE_QUERY_FRAME_BYTES,
        ),
        (
            presence_query_answer_kind(u32::MAX, full),
            ROOM_SCOPED_SESSION_PRESENCE_QUERY_ANSWER_FRAME_BYTES,
        ),
        (
            viewing_kind(Some(RoomChannelId::from_bytes([2; 32]))),
            ROOM_SCOPED_SESSION_VIEWING_FRAME_BYTES,
        ),
        (
            RoomScopedFrameKind::ViewersQuery {
                topic: channel_topic(),
            },
            ROOM_SCOPED_SESSION_VIEWERS_QUERY_FRAME_BYTES,
        ),
        (
            viewers_kind(accounts(ROOM_SCOPED_SESSION_VIEWERS)),
            ROOM_SCOPED_SESSION_VIEWERS_FRAME_BYTES,
        ),
        (
            member_cards_request_kind(
                (1..=ROOM_SCOPED_SESSION_MEMBER_CARDS_WANTED)
                    .map(|byte| RoomScopedWantedCard {
                        account_id: account(u8::try_from(byte).unwrap()),
                        held_manifest_generation: u32::MAX,
                        held_revision: u64::MAX,
                        held_invite_sealed_at_ms: u64::MAX,
                    })
                    .collect(),
            ),
            ROOM_SCOPED_SESSION_MEMBER_CARDS_REQUEST_FRAME_BYTES,
        ),
        (
            mention_notice_kind(),
            ROOM_SCOPED_SESSION_MENTION_NOTICE_FRAME_BYTES,
        ),
    ] {
        assert_eq!(encode_canonical_body(&frame(kind)).unwrap().len(), bound);
    }

    // One account more fails at construction.
    assert!(
        RoomScopedPresenceQueryAccounts::new(accounts(
            ROOM_SCOPED_SESSION_PRESENCE_QUERY_ACCOUNTS + 1
        ))
        .is_err()
    );
    assert!(RoomScopedViewers::new(accounts(ROOM_SCOPED_SESSION_VIEWERS + 1)).is_err());
}

#[test]
fn presence_gossip_frames_need_sorted_unique_nonzero_selectors() {
    for kind in [
        presence_query_kind(Vec::new()),
        member_cards_request_kind(Vec::new()),
    ] {
        assert!(matches!(
            kind.validate_shape(),
            Err(RoomScopedSessionShapeError::EmptySelector)
        ));
    }
    for kind in [
        presence_query_kind(vec![account(4), account(3)]),
        presence_query_kind(vec![account(3), account(3)]),
        presence_query_kind(vec![account(0)]),
        presence_query_answer_kind(2, vec![account(4), account(3)]),
        viewers_kind(vec![account(3), account(3)]),
        member_cards_request_kind(vec![wanted_card(4, 0), wanted_card(3, 0)]),
        member_cards_request_kind(vec![wanted_card(3, 0), wanted_card(3, 1)]),
        RoomScopedFrameKind::PresenceGraft {
            topic: space_topic(),
            state_id: Some(RoomOperationId::from_bytes([0; 32])),
            round: 0,
        },
        RoomScopedFrameKind::PresenceRequestEnd {
            topic: space_topic(),
            next: Some(account(0)),
        },
        RoomScopedFrameKind::PresenceRequest {
            topic: space_topic(),
            with_last_seen: false,
            after: Some(account(0)),
        },
        RoomScopedFrameKind::MentionNotice {
            topic: channel_topic(),
            operation_id: RoomOperationId::from_bytes([0; 32]),
        },
    ] {
        assert!(matches!(
            kind.validate_shape(),
            Err(RoomScopedSessionShapeError::InvalidSelector)
        ));
    }
    // An answer counts at least the online accounts it names, and no
    // viewer list or answer needs any.
    assert!(matches!(
        presence_query_answer_kind(0, vec![account(3)]).validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidPresenceQueryAnswer)
    ));
    presence_query_answer_kind(0, Vec::new())
        .validate_shape()
        .unwrap();
    viewers_kind(Vec::new()).validate_shape().unwrap();
    assert!(matches!(
        viewing_kind(Some(RoomChannelId::from_bytes([0; 32]))).validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidViewingChannel)
    ));
}

#[test]
fn presence_push_carries_only_valid_states_of_its_topic_at_bounded_rounds() {
    let push = |round: u16, state: SignedPresenceState, topic: RoomScopeId| {
        RoomScopedFrameKind::PresencePush {
            topic,
            entries: RoomScopedPresencePushEntries::new(vec![RoomScopedPresencePushEntry {
                round,
                state,
            }])
            .unwrap(),
        }
    };
    presence_push_kind().validate_shape().unwrap();
    assert!(matches!(
        RoomScopedFrameKind::PresencePush {
            topic: space_topic(),
            entries: RoomScopedPresencePushEntries::new(Vec::new()).unwrap(),
        }
        .validate_shape(),
        Err(RoomScopedSessionShapeError::EmptyPresenceStates)
    ));
    assert!(matches!(
        push(
            ROOM_SCOPED_SESSION_GOSSIP_MAX_ROUND + 1,
            presence_state(3, 5),
            space_topic()
        )
        .validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidGossipRound)
    ));
    assert!(matches!(
        push(1, presence_state(3, 5), channel_topic()).validate_shape(),
        Err(RoomScopedSessionShapeError::PresenceStateTopicMismatch)
    ));
    let mut unsigned_state = presence_state(3, 5);
    unsigned_state.device_signature = Ed25519Signature::from_bytes([0; 64]);
    assert!(matches!(
        push(1, unsigned_state, space_topic()).validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidPresenceState)
    ));
    for kind in [
        presence_ihave_kind(),
        presence_graft_kind(),
        presence_prune_kind(),
    ] {
        assert!(matches!(
            with_topic_bytes(kind, RoomScopeId::from_bytes([0; 32])).validate_shape(),
            Err(RoomScopedSessionShapeError::InvalidGossipTopic)
        ));
    }
}

/// `kind`, one of the presence gossip control frames, on `topic`.
fn with_topic_bytes(kind: RoomScopedFrameKind, new_topic: RoomScopeId) -> RoomScopedFrameKind {
    match kind {
        RoomScopedFrameKind::PresenceIHave { announcements, .. } => {
            RoomScopedFrameKind::PresenceIHave {
                topic: new_topic,
                announcements,
            }
        }
        RoomScopedFrameKind::PresenceGraft {
            state_id, round, ..
        } => RoomScopedFrameKind::PresenceGraft {
            topic: new_topic,
            state_id,
            round,
        },
        RoomScopedFrameKind::PresencePrune { .. } => {
            RoomScopedFrameKind::PresencePrune { topic: new_topic }
        }
        other => other,
    }
}

// ---------------------------------------------------------------------------
// ADR 0055 plan slice S46g: topic pull frames.
// ---------------------------------------------------------------------------

/// A tip of the chain `[chain; 32]` of device `[0x0e; 32]`, generation 1,
/// at `seq`, naming operation `[0x0f; 32]`.
fn pull_tip(chain: u8, seq: u64) -> RoomScopedTopicPullTip {
    RoomScopedTopicPullTip {
        chain: RoomScopeId::from_bytes([chain; 32]),
        device_id: DeviceId::from_bytes([0x0e; 32]),
        device_generation: 1,
        seq,
        operation_id: RoomOperationId::from_bytes([0x0f; 32]),
    }
}

fn pull_tips(tips: Vec<RoomScopedTopicPullTip>) -> RoomScopedTopicPullTips {
    RoomScopedTopicPullTips::new(tips).unwrap()
}

/// The vector's pull: the channel topic's lanes above one tip, a full
/// window, objects from the vector's creation time on.
fn topic_pull() -> RoomScopedTopicPull {
    RoomScopedTopicPull {
        topic: channel_topic(),
        part: RoomScopedTopicPullPart::LANES,
        tips: pull_tips(vec![pull_tip(0x0d, 300)]),
        tips_page: 0,
        last_tips_page: true,
        window: 256,
        continuation: false,
        objects_from: Some(1_790_000_000_000),
        objects_until: None,
    }
}

fn topic_pull_kind() -> RoomScopedFrameKind {
    RoomScopedFrameKind::TopicPull(topic_pull())
}

/// The next window of a pull of the whole channel topic.
fn topic_pull_continuation() -> RoomScopedTopicPull {
    RoomScopedTopicPull {
        part: RoomScopedTopicPullPart::ALL,
        tips: pull_tips(Vec::new()),
        continuation: true,
        objects_from: None,
        ..topic_pull()
    }
}

/// The objects of two publications of one chain, created in `1_000..2_000`.
fn topic_pull_objects() -> RoomScopedTopicPull {
    RoomScopedTopicPull {
        part: RoomScopedTopicPullPart::OBJECTS,
        tips: pull_tips(vec![pull_tip(0x0d, 3), pull_tip(0x0d, 4)]),
        window: 2,
        objects_from: Some(1_000),
        objects_until: Some(2_000),
        ..topic_pull()
    }
}

/// The vector's end: a full window sent, more to come.
fn topic_pull_end_kind() -> RoomScopedFrameKind {
    RoomScopedFrameKind::TopicPullEnd {
        topic: channel_topic(),
        sent: 256,
        complete: false,
    }
}

#[test]
fn topic_pull_frames_match_independent_vectors() {
    for (kind, name) in [
        (topic_pull_kind(), "topic_pull.frame"),
        (topic_pull_end_kind(), "topic_pull_end.frame"),
    ] {
        let value = frame(kind);
        let encoded = encode_canonical_body(&value).unwrap();
        assert_eq!(encoded, session_vector(name), "{name}");
        assert_eq!(
            decode_canonical_body::<RoomScopedFrame>(&encoded).unwrap(),
            value
        );
    }
}

#[test]
fn topic_pull_frame_tags_are_thirty_three_and_thirty_four() {
    for (kind, tag) in [topic_pull_kind(), topic_pull_end_kind()]
        .into_iter()
        .zip(33_u8..)
    {
        let encoded = encode_canonical_body(&frame(kind)).unwrap();
        // `version` is the first byte; the frame-kind tag is the next one.
        assert_eq!(encoded[1], tag);
        let mut unknown = encoded;
        unknown[1] = 99;
        assert!(decode_canonical_body::<RoomScopedFrame>(&unknown).is_err());
    }

    // The end carries nothing after its complete flag.
    let mut trailing = session_vector("topic_pull_end.frame");
    trailing.push(0);
    assert!(decode_canonical_body::<RoomScopedFrame>(&trailing).is_err());
}

#[test]
fn topic_pull_frames_meet_their_exact_bounds() {
    // 512 tips with every varint at its widest, the widest page, window and
    // creation time fill the pull frame exactly.
    let maximal_tip = |index: u64| RoomScopedTopicPullTip {
        device_generation: u32::MAX,
        seq: u64::MAX - 1_000 + index,
        ..pull_tip(0x0d, 1)
    };
    let count = u64::try_from(ROOM_SCOPED_SESSION_TOPIC_PULL_TIPS).unwrap();
    let full: Vec<RoomScopedTopicPullTip> = (0..count).map(maximal_tip).collect();
    let window = u16::try_from(ROOM_SCOPED_SESSION_TOPIC_PULL_WINDOW).unwrap();
    let maximal = RoomScopedTopicPull {
        tips: pull_tips(full.clone()),
        tips_page: u16::MAX,
        last_tips_page: false,
        window,
        objects_from: Some(u64::MAX),
        ..topic_pull()
    };
    let encoded = encode_canonical_body(&frame(RoomScopedFrameKind::TopicPull(maximal))).unwrap();
    assert_eq!(encoded.len(), ROOM_SCOPED_SESSION_TOPIC_PULL_FRAME_BYTES);
    assert_eq!(ROOM_SCOPED_SESSION_TOPIC_PULL_FRAME_BYTES, 56_888);
    let end = RoomScopedFrameKind::TopicPullEnd {
        topic: channel_topic(),
        sent: window,
        complete: true,
    };
    assert_eq!(
        encode_canonical_body(&frame(end)).unwrap().len(),
        ROOM_SCOPED_SESSION_TOPIC_PULL_END_FRAME_BYTES
    );
    assert_eq!(ROOM_SCOPED_SESSION_TOPIC_PULL_END_FRAME_BYTES, 37);

    // One tip more fails at construction.
    let mut over = full;
    over.push(maximal_tip(count));
    assert!(RoomScopedTopicPullTips::new(over).is_err());
}

#[test]
fn topic_pull_refuses_bad_windows_tips_and_ranges() {
    let refusal = |pull: RoomScopedTopicPull| RoomScopedFrameKind::TopicPull(pull).validate_shape();

    for window in [0_u16, 257] {
        assert!(matches!(
            refusal(RoomScopedTopicPull {
                window,
                ..topic_pull()
            }),
            Err(RoomScopedSessionShapeError::InvalidTopicPullWindow)
        ));
    }

    // Tips out of order or repeated, or naming a zero chain, device,
    // operation or sequence.
    let zero_chain = RoomScopedTopicPullTip {
        chain: RoomScopeId::from_bytes([0; 32]),
        ..pull_tip(0x0d, 1)
    };
    let zero_device = RoomScopedTopicPullTip {
        device_id: DeviceId::from_bytes([0; 32]),
        ..pull_tip(0x0d, 1)
    };
    let zero_operation = RoomScopedTopicPullTip {
        operation_id: RoomOperationId::from_bytes([0; 32]),
        ..pull_tip(0x0d, 1)
    };
    for tips in [
        vec![pull_tip(0x0d, 2), pull_tip(0x0d, 1)],
        vec![pull_tip(0x0d, 1), pull_tip(0x0d, 1)],
        vec![zero_chain],
        vec![zero_device],
        vec![zero_operation],
        vec![pull_tip(0x0d, 0)],
    ] {
        assert!(matches!(
            refusal(RoomScopedTopicPull {
                tips: pull_tips(tips),
                ..topic_pull()
            }),
            Err(RoomScopedSessionShapeError::InvalidTopicPullTips)
        ));
    }

    // A continuation names no tips, pages or ranges, and never objects.
    for pull in [
        RoomScopedTopicPull {
            tips: pull_tips(vec![pull_tip(0x0d, 1)]),
            ..topic_pull_continuation()
        },
        RoomScopedTopicPull {
            tips_page: 1,
            ..topic_pull_continuation()
        },
        RoomScopedTopicPull {
            last_tips_page: false,
            ..topic_pull_continuation()
        },
        RoomScopedTopicPull {
            objects_from: Some(1),
            ..topic_pull_continuation()
        },
        RoomScopedTopicPull {
            part: RoomScopedTopicPullPart::OBJECTS,
            ..topic_pull_continuation()
        },
    ] {
        assert!(matches!(
            refusal(pull),
            Err(RoomScopedSessionShapeError::InvalidTopicPullContinuation)
        ));
    }

    // An objects pull names a nonempty range and, in one page, at most a
    // window of publications; no other part names the range's end.
    for pull in [
        RoomScopedTopicPull {
            objects_until: None,
            ..topic_pull_objects()
        },
        RoomScopedTopicPull {
            objects_from: None,
            ..topic_pull_objects()
        },
        RoomScopedTopicPull {
            objects_from: Some(2_000),
            ..topic_pull_objects()
        },
        RoomScopedTopicPull {
            window: 1,
            ..topic_pull_objects()
        },
        RoomScopedTopicPull {
            tips: pull_tips(Vec::new()),
            ..topic_pull_objects()
        },
        RoomScopedTopicPull {
            tips_page: 1,
            ..topic_pull_objects()
        },
        RoomScopedTopicPull {
            objects_until: Some(2_000),
            ..topic_pull()
        },
    ] {
        assert!(matches!(
            refusal(pull),
            Err(RoomScopedSessionShapeError::InvalidTopicPullObjectsRange)
        ));
    }

    assert!(matches!(
        refusal(RoomScopedTopicPull {
            topic: RoomScopeId::from_bytes([0; 32]),
            ..topic_pull()
        }),
        Err(RoomScopedSessionShapeError::InvalidGossipTopic)
    ));
}

#[test]
fn topic_pull_end_counts_at_most_one_window() {
    let end = |topic: RoomScopeId, sent: u16| RoomScopedFrameKind::TopicPullEnd {
        topic,
        sent,
        complete: true,
    };
    end(channel_topic(), 256).validate_shape().unwrap();
    assert!(matches!(
        end(channel_topic(), 257).validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidTopicPullEnd)
    ));
    assert!(matches!(
        end(RoomScopeId::from_bytes([0; 32]), 1).validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidGossipTopic)
    ));

    // The same on decode: the vector's sent count, 256 as `80 02` after the
    // topic, raised to 257.
    let mut encoded = session_vector("topic_pull_end.frame");
    assert_eq!(&encoded[34..36], &[0x80, 0x02]);
    encoded[34] = 0x81;
    assert!(decode_canonical_body::<RoomScopedFrame>(&encoded).is_err());
}

#[test]
fn topic_pull_part_codes_are_open() {
    for (part, code) in [
        (RoomScopedTopicPullPart::AUTHORITY, 1),
        (RoomScopedTopicPullPart::LANES, 2),
        (RoomScopedTopicPullPart::OBJECTS, 3),
        (RoomScopedTopicPullPart::ALL, 4),
    ] {
        assert_eq!(part.code(), code);
        assert_eq!(RoomScopedTopicPullPart::from_code(code).unwrap(), part);
    }
    for code in [0, 5] {
        let future = RoomScopedTopicPullPart::from_code(code).unwrap();
        assert!(!future.is_known());
        assert_eq!(future.code(), code);
    }

    // On the wire: the vector's part byte, right after the topic, set to 5. A
    // later part decodes, unknown; a reader answers `Unsupported`.
    let mut encoded = session_vector("topic_pull.frame");
    assert_eq!(encoded[34], 2);
    encoded[34] = 5;
    let decoded = decode_canonical_body::<RoomScopedFrame>(&encoded).unwrap();
    let RoomScopedFrameKind::TopicPull(pull) = decoded.kind else {
        panic!("expected a topic pull");
    };
    assert_eq!(pull.part.code(), 5);
    assert!(!pull.part.is_known());
}

// ---------------------------------------------------------------------------
// P-ATTACHMENT-SWARM: the holder notice.
// ---------------------------------------------------------------------------

fn object_have_kind(objects: Vec<ContentId>) -> RoomScopedFrameKind {
    RoomScopedFrameKind::ObjectHave {
        topic: channel_topic(),
        objects: hub_core::room_scoped_session::RoomScopedObjectHaves::new(objects).unwrap(),
    }
}

fn content(byte: u8) -> ContentId {
    ContentId::from_bytes([byte; 32])
}

#[test]
fn object_have_matches_its_independent_vector_under_tag_forty_eight() {
    let value = frame(object_have_kind(vec![content(0x0c), content(0x0d)]));
    value.validate_shape().unwrap();
    let encoded = encode_canonical_body(&value).unwrap();
    assert_eq!(
        encoded,
        bytes(
            include_str!("../../../testdata/wire-v1/object-have-session-vectors.txt"),
            "object_have",
        )
    );
    assert_eq!(encoded[1], 48);
    assert_eq!(
        decode_canonical_body::<RoomScopedFrame>(&encoded).unwrap(),
        value
    );
    let mut trailing = encoded;
    trailing.push(0);
    assert!(decode_canonical_body::<RoomScopedFrame>(&trailing).is_err());
}

#[test]
fn object_have_meets_its_exact_bound_and_needs_sorted_nonzero_ids() {
    use hub_core::limits::{
        ROOM_SCOPED_SESSION_OBJECT_HAVE_FRAME_BYTES, ROOM_SCOPED_SESSION_OBJECT_HAVE_OBJECTS,
    };
    let count = u8::try_from(ROOM_SCOPED_SESSION_OBJECT_HAVE_OBJECTS).unwrap();
    let full = object_have_kind((1..=count).map(content).collect());
    full.validate_shape().unwrap();
    assert_eq!(
        encode_canonical_body(&frame(full)).unwrap().len(),
        ROOM_SCOPED_SESSION_OBJECT_HAVE_FRAME_BYTES
    );
    assert!(
        hub_core::room_scoped_session::RoomScopedObjectHaves::new(
            (0..=count).map(content).collect()
        )
        .is_err()
    );
    assert!(matches!(
        object_have_kind(Vec::new()).validate_shape(),
        Err(RoomScopedSessionShapeError::EmptySelector)
    ));
    for objects in [
        vec![content(4), content(3)],
        vec![content(3), content(3)],
        vec![content(0)],
    ] {
        assert!(matches!(
            object_have_kind(objects).validate_shape(),
            Err(RoomScopedSessionShapeError::InvalidSelector)
        ));
    }
}

// ---------------------------------------------------------------------------
// Every frame kind's encoding, pinned.
// ---------------------------------------------------------------------------

/// One value of every frame kind, by tag, with distinct non-trivial fields.
fn every_frame_kind() -> Vec<RoomScopedFrameKind> {
    let id = RoomOperationId::from_bytes;
    vec![
        heads_kind(),
        ops_push_kind(),
        want_ops_kind(),
        join_request_kind(),
        join_accepted_kind(),
        RoomScopedFrameKind::Close {
            code: RoomScopedCloseCode::BUSY,
            retry_after_ms: Some(1_000),
        },
        authority_page_kind(),
        attachment_permit_request_kind(),
        attachment_permit_response_granted_kind(),
        join_link_request_with_note_kind(true),
        join_link_response_invited_kind(),
        authority_request_kind(),
        authority_response_page_kind(),
        authority_unavailable_kind(),
        gossip_push_kind(),
        gossip_ihave_kind(),
        gossip_graft_kind(),
        gossip_prune_kind(),
        heads_digest_kind(),
        voice_state_kind(),
        voice_state_request_kind(),
        ops_admitted_kind(),
        presence_state_kind(),
        presence_request_kind(true),
        typing_kind(),
        RoomScopedFrameKind::JoinAlreadyMember,
        member_profiles_kind(),
        topic_pull_kind(),
        topic_pull_end_kind(),
        RoomScopedFrameKind::Unsupported { kind: 99 },
        presence_push_kind(),
        presence_ihave_kind(),
        presence_graft_kind(),
        presence_prune_kind(),
        presence_request_end_kind(),
        presence_query_kind(vec![account(5), account(6)]),
        presence_query_answer_kind(7, vec![account(8)]),
        viewing_kind(Some(RoomChannelId::from_bytes([0x21; 32]))),
        RoomScopedFrameKind::ViewersQuery {
            topic: channel_topic(),
        },
        viewers_kind(vec![account(9), account(10)]),
        member_cards_request_kind(vec![wanted_card(11, 3), wanted_card(12, 4)]),
        mention_notice_kind(),
        object_have_kind(vec![content(0x0c), content(0x0d)]),
        RoomScopedFrameKind::KeyBundleFetch {
            hash: [0x31; 32],
            parts: BoundedVec::new(vec![0, 4]).unwrap(),
        },
        RoomScopedFrameKind::KeyBundlePart {
            hash: [0x32; 32],
            index: 4,
            bytes: BoundedBytes::new(vec![9, 8, 7]).unwrap(),
        },
        RoomScopedFrameKind::CheckpointAttestations {
            topic: space_topic(),
            attestations: BoundedVec::new(Vec::new()).unwrap(),
        },
        RoomScopedFrameKind::HistoryPull(RoomScopedHistoryPull {
            topic: channel_topic(),
            since_ms: 1_700_000_000_000,
            before: Some((42, id([0x38; 32]))),
            max_ops: 64,
            ext: RoomScopedHistoryExt {
                order: Some(1),
                ..Default::default()
            },
        }),
        RoomScopedFrameKind::HistoryPage(RoomScopedHistoryPage {
            topic: channel_topic(),
            operations: BoundedVec::new(vec![space_operation()]).unwrap(),
            objects: BoundedVec::new(Vec::new()).unwrap(),
            next: Some((41, id([0x39; 32]))),
            floors: BoundedVec::new(vec![RoomScopedHistoryFloor {
                chain: hub_core::ids::ChainRef::from_bytes([0x3a; 32]),
                seq: 9,
                operation_id: id([0x3b; 32]),
            }])
            .unwrap(),
            ext: Default::default(),
        }),
        RoomScopedFrameKind::JoinRequestRelay {
            topic: space_topic(),
            entries: BoundedVec::new(Vec::new()).unwrap(),
            ext: Default::default(),
        },
        RoomScopedFrameKind::MemberInviteRequest { nonce: [43; 16] },
        member_invite_response_kind(Some(vec![7; 40])),
    ]
}

/// The tag, length and BLAKE3 digest of every kind in [`every_frame_kind`], as the hand-unrolled
/// codec before the `frame_kinds!` table wrote them (commit b353f9a8b), with only
/// Wave 3 nested-region carriers updated; the tags and variant order are unchanged.
#[rustfmt::skip]
const FRAME_KIND_GOLDEN: &[(u16, usize, &str)] = &[
    (1, 104, "609b05eac99718310180004c647fc96b7ba961c326befb27477a61214b021c86"),
    (2, 3267, "a74bf7157888e581f920def44cd2b1340327e8d9f9cbc5fa80b28527eabe4962"),
    (3, 66, "6ca9d69c499f9311a4b0e36a30d5c60e72288152698aa3f40f894cb750189275"),
    (8, 295, "4474d09bcd3e266391e26c4c4e01568159655e03dfa70794551adf4c5cd26e82"),
    (9, 953, "698904bf1f6de31c1f141d294a804931ad56243d7ab1ec44fb037e1c4c3fa644"),
    (10, 5, "aea8ca5890ceee6355c9c820b2a005419b4b686f52445774bc2bb2ba4b896030"),
    (11, 405, "5662413eafdd933dc74189cda48adcfd0783e670932503ca441a674c599ca105"),
    (12, 71, "992e4bb2bdd8db461ff2ec4a9754167024b8e0eb43b58ecc4a6ae6c47adca59c"),
    (13, 132, "7112ae62b5ba8b1a5c4090bde708cc654b0d9a1559fbe91c85302db39bcd7d91"),
    (14, 41, "6c64670e629e15f3b74ff46c4daf4f5c3cdd6104b2b57513221e84105c8d50bf"),
    (15, 954, "127aa03ca773ab01a432a5544c70c7aad41954f5db9dc4c42bc56a6ee5b06413"),
    (16, 65, "d875963cbedc2e070e4430f2f6b53cfb9263e0774c4b5064ff6a92c9ebabae9a"),
    (17, 469, "1afce2d1fb27e166545794e45129998bf8ee527db08929fcf5eefd6a01f2c0b4"),
    (18, 65, "ee800caa2c6b77c1906473aaab62c410b05de6733fafff499749f7bc3a115aef"),
    (19, 3299, "d1732dbc667e4159887a8b1c83adbd08e76085196e197eb3283a998f60bf1bbb"),
    (20, 101, "baf6090cb654c7721b1d1bd4b9657087f0073c6aab9cd41fd63a31d11e1849ca"),
    (21, 68, "c64f2e6c4d661fe8f4de4530ebdc15be3be6e6619a1602fe90072d219350aa6b"),
    (22, 33, "3c2ab1ab7239b29cb6fb8680ed9a1f20dd648a72e1245a875a840f40350e3d26"),
    (23, 66, "c251c910880ab5f1643d3012e184d60a863f4b32f00920012705a8a26c17fdae"),
    (24, 474, "1bf7ec66d6b0aba86fd97830bd11073605cf1093a70adb49f044dc251a52555a"),
    (25, 33, "4972aefa3b63aaad883bf0424ea65f3a8d65e056415d3bbd251f712827c443a6"),
    (26, 199, "beff8056c39b2fbce22c1f93e91066c78679bed36475319fd632bd73f26d7b7c"),
    (27, 410, "ee5195a0a00f014a0d49f18299f232b6c3f5d238eb08f864a0e83160f6ae1680"),
    (28, 35, "1d93cb69596f7b65d3e88c0826ce1c4b842a8f1609faef89d1fd2d04f722e456"),
    (29, 236, "c9a460f67c4b13463dcaf38a67fc8de1994d2aa18ef0e5b2ae73d489dc4f92c2"),
    (30, 1, "eb90b747c2c48c2fdadb4af4823eec7db9d2d818efbcc165f3ef36c97853ae36"),
    (31, 514, "8d9f8d1a287544b70d55b1b5cec54acc7aea140eab81bd2bc1151a835dcc6e07"),
    (33, 147, "4660badafbca42ea84c11f5f3bb9d80281b89262bf159d66ead4794247b4472d"),
    (34, 36, "dbadbd81c2ffe53f75e065fc8b63ffcb05b2e7295f0607221007fcf2778014a0"),
    (35, 2, "6bf060db8cf8de24d4905a11a548ebb40cdadba9e3ad836f4b7713a256815a5e"),
    (36, 224, "124711d8f1304349a0907b2b8b58c9af7cc32e920b438857bd6e04d9f3bc9b48"),
    (37, 67, "6e14a5a69e7436048edaffbcdc0def627ceaf1d9ec0b05dda2f08365d7cbaa81"),
    (38, 67, "ad185f146b321f2f6d9d3844072a46d012251ed269960e687f0f64b5a78c09e6"),
    (39, 33, "b2440323901e83cceb5c9a52ece45f37f29200f76b11818e97fe92096a748dd7"),
    (40, 66, "f0d022911d5aa3323406969633f994990909ea23aa0835a1182d295b8ef3e1fa"),
    (41, 98, "0005072ab751253c23b58e726df267bf75f2ca1997f86d75642083cef037a597"),
    (42, 67, "1a75b5172e2fb0deb1019fb09e9c1ac6a45e5b5a7304852af17415f68f047725"),
    (43, 66, "7edd7f1e4f0d0013f82b0ab31f03e9ac2c9cc6f170a3638a86dedc68825b8b35"),
    (44, 33, "4b21836b1ffccf3b55fd26c9fce2e2c155f44db6b8ae038ef14fe007e79d333a"),
    (45, 98, "d7574f3fdb04da649aaa0b61e365c98566abe9fe56f21ca1f194e63f7fd66f78"),
    (46, 104, "5dfd24c890a863f8c54872cb64d5e19ebbc9d10bd00de416508dfcf9a7949e5a"),
    (47, 65, "2379483b0ea8f3ebae2109fd38908fd2638e54d061c317fd44755a596379d57a"),
    (48, 98, "a650a190bf3cfb81076bccdc673649307f5f6f414d925502e1d59904fc2b5192"),
    (49, 36, "e75449f3ea18030ac344cbdcbf9dc7ccdc5f6c6981f41f0dc7dfade405ef60cb"),
    (50, 38, "9c8cb1f3d8d67dcb8097783b1113745af85a1924a60cb1a9e0fd74052fb67ab8"),
    (51, 34, "dbe69599a619ad5cf55a1c39e435b8864be20b5a4c2233ceead1a038b63ab395"),
    (54, 78, "735735af7def33e02469111bf468e53a3bfeb22a4de1ffe006a285fa18a18593"),
    (55, 459, "2014a01771054d1a321d71f2d1e457d081e6f03974f7412deaf5e1d0277996ae"),
    (56, 35, "ddddbab807ba77f8bd41feb90c2a3e013a48fa27f1e6c99105bd618f5c10bbb7"),
    (57, 17, "1225c24e3ea3b9247bfc6d523db34183a91c6e92fefaa731cefc08dabdb5456c"),
    (58, 59, "ffafbedba03100b996ab50b06310b67e3ba623a04e9ab1df392d5673f2bf7941"),
];

fn frame_kind_digests() -> Vec<(u16, usize, String)> {
    every_frame_kind()
        .iter()
        .map(|kind| {
            let bytes = postcard::to_allocvec(kind).unwrap();
            let tag = postcard::take_from_bytes::<u16>(&bytes).unwrap().0;
            (tag, bytes.len(), blake3::hash(&bytes).to_hex().to_string())
        })
        .collect()
}

#[test]
fn every_frame_kind_keeps_its_pinned_bytes_and_round_trips() {
    let digests = frame_kind_digests();
    let tags: Vec<u16> = digests.iter().map(|(tag, _, _)| *tag).collect();
    assert_eq!(tags.len(), 51);
    assert_eq!(
        tags,
        (1..=58)
            .filter(|tag| ![4, 5, 6, 7, 32, 52, 53].contains(tag))
            .collect::<Vec<u16>>()
    );
    let golden: Vec<(u16, usize, String)> = FRAME_KIND_GOLDEN
        .iter()
        .map(|(tag, len, digest)| (*tag, *len, (*digest).to_owned()))
        .collect();
    assert_eq!(digests, golden);
    for kind in every_frame_kind() {
        let bytes = postcard::to_allocvec(&kind).unwrap();
        assert_eq!(
            postcard::from_bytes::<RoomScopedFrameKind>(&bytes).unwrap(),
            kind
        );
    }
}

/// W1: a history pull's `order` is any nonzero value in shape -- a later
/// serving order is not malformed -- while zero and no order are refused.
#[test]
fn history_pull_order_requires_a_nonzero_value() {
    let pull = |order| {
        frame(RoomScopedFrameKind::HistoryPull(RoomScopedHistoryPull {
            topic: channel_topic(),
            since_ms: 1_700_000_000_000,
            before: None,
            max_ops: 32,
            ext: RoomScopedHistoryExt {
                request_nonce: Some([7; 16]),
                order,
                ..Default::default()
            },
        }))
    };
    for order in [1, 2, 3, 255] {
        assert!(pull(Some(order)).kind.validate_shape().is_ok());
    }
    for order in [None, Some(0)] {
        assert!(matches!(
            pull(order).kind.validate_shape(),
            Err(RoomScopedSessionShapeError::InvalidSelector)
        ));
    }
}

/// ADR 0062 R6, L5: frame 66 assembled field by field -- V1 byte, kind 66, one head of a 32-byte
/// account and a 32-byte manifest, then the extension region, empty.
#[test]
fn authority_heads_keep_their_golden_bytes() {
    let value = frame(RoomScopedFrameKind::AuthorityHeads {
        heads: BoundedVec::new(vec![RoomScopedAuthorityHead {
            account_id: AccountId::from_bytes([0x61; 32]),
            manifest_id: ManifestId::from_bytes([0x62; 32]),
        }])
        .unwrap(),
        ext: Default::default(),
    });
    let mut golden = vec![0x01, 0x42, 0x01];
    golden.extend([0x61; 32]);
    golden.extend([0x62; 32]);
    golden.push(0x00);
    assert_eq!(encode_canonical_body(&value).unwrap(), golden);
    assert_eq!(
        decode_canonical_body::<RoomScopedFrame>(&golden).unwrap(),
        value
    );
}
