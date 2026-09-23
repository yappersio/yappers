use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    channel_epoch_key_grant::{
        ChannelEpochKeyGrant, ChannelEpochKeyGrantAad, ChannelEpochKeyGrantUnsigned,
    },
    channel_object::{
        ChannelObjectCommitment, ChannelObjectIdentity, ChannelObjectKind, derive_channel_object_id,
    },
    codec::{decode_canonical_body, encode_canonical_body},
    content::{
        CONTENT_CIPHER_SUITE, CONTENT_CONTAINER_VERSION, ContentDescriptorBinding, ContentKind,
    },
    governance::{
        DeviceAuthorizedPayload, GovernanceOpIdBody, GovernanceRefs, RootGovernanceEnvelope,
        RootGovernanceUnsigned, derive_governance_op_id,
    },
    ids::{
        AccountId, ChannelKeyEpochId, CiphertextBlobHash, ContentId, DeviceId, EncryptionKeyId,
        GovernanceOpId, IrohEndpointId, MailboxInboxId, ManifestAuthorityEvidenceSetHash,
        ManifestId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId,
    },
    limits::{ROOM_SCOPED_SESSION_FRAME_BYTES, ROOM_SCOPED_SESSION_OBJECT_CIPHERTEXT_BYTES},
    manifest_authority::ManifestAuthorityCommitment,
    room_scope::{RoomScopeGenerationIdBody, RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_recovery::RoomScopedRecoveryTarget,
    room_scoped_session::*,
    room_scoped_support_fetch::{
        RoomScopedSupportFetchRefusal, RoomScopedSupportFetchRequest,
        RoomScopedSupportFetchRequestKind, RoomScopedSupportFetchResponse,
        RoomScopedSupportFetchResponseKind,
    },
    room_target_join::{RoomTargetJoinRequestUnsigned, SignedRoomTargetJoinRequest},
    wire::{
        ContentKeyCiphertext, Ed25519PublicKey, Ed25519Signature, GovernanceActionKind,
        HpkeEncapsulation, KeyWrapSuite, RoomScopedAttachmentPermitNonce,
        RoomScopedSessionExporterBinding, RoomScopedSessionNonce, WireVersion, X25519PublicKey,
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

fn epoch_key_grant(sequence: u64) -> ChannelEpochKeyGrant {
    ChannelEpochKeyGrant {
        version: WireVersion::new(),
        unsigned: ChannelEpochKeyGrantUnsigned {
            version: WireVersion::new(),
            aad: ChannelEpochKeyGrantAad {
                version: WireVersion::new(),
                epoch_id: ChannelKeyEpochId::from_bytes([1; 32]),
                grantor_account_id: AccountId::from_bytes([4; 32]),
                grantor_device_id: DeviceId::from_bytes([5; 32]),
                grantor_device_generation: 1,
                grantor_manifest_id: ManifestId::from_bytes([6; 32]),
                target_account_id: AccountId::from_bytes([7; 32]),
                target_device_id: DeviceId::from_bytes([8; 32]),
                target_device_generation: 1,
                target_manifest_id: ManifestId::from_bytes([9; 32]),
                target_encryption_key_id: EncryptionKeyId::from_bytes([10; 32]),
                recipient_access_grant_operation_id: RoomOperationId::from_bytes([11; 32]),
                grant_sequence: sequence,
            },
            hpke_enc: HpkeEncapsulation::from_bytes([12; 32]),
            wrapped_content_key: ContentKeyCiphertext::from_bytes([13; 48]),
        },
        device_signature: Ed25519Signature::from_bytes([14; 64]),
    }
}

fn join_request() -> SignedRoomTargetJoinRequest {
    SignedRoomTargetJoinRequest {
        version: WireVersion::new(),
        unsigned: RoomTargetJoinRequestUnsigned {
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
        version: WireVersion::new(),
        role,
        transcript_digest: derive_room_scoped_session_transcript_digest(&transcript()).unwrap(),
        exporter_binding: RoomScopedSessionExporterBinding::from_bytes([50; 32]),
    }
}

fn recovery_target() -> RoomScopedRecoveryTarget {
    let scope = RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::SPACE_GOVERNANCE,
        room_id: RoomId::from_bytes([9; 32]),
        channel_id: None,
        subject_account_id: None,
        authority_grant_id: None,
    };
    RoomScopedRecoveryTarget {
        version: WireVersion::new(),
        scope,
        generation: RoomScopeGenerationIdBody {
            version: WireVersion::new(),
            scope_id: derive_room_scope_id(&scope).unwrap(),
            frontier_commitment: [3; 32],
        },
        required_operation_id: RoomOperationId::from_bytes([4; 32]),
    }
}

fn support_fetch_request() -> RoomScopedSupportFetchRequest {
    RoomScopedSupportFetchRequest {
        version: WireVersion::new(),
        target: recovery_target(),
        manifest_digest: None,
        kind: RoomScopedSupportFetchRequestKind::Manifest,
    }
}

fn support_fetch_response() -> RoomScopedSupportFetchResponse {
    RoomScopedSupportFetchResponse {
        version: WireVersion::new(),
        target: recovery_target(),
        kind: RoomScopedSupportFetchResponseKind::Refused(RoomScopedSupportFetchRefusal::BUSY),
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
        generation: RoomScopeGenerationIdBody {
            version: WireVersion::new(),
            scope_id: derive_room_scope_id(&scope).unwrap(),
            frontier_commitment: [5; 32],
        },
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
    RoomScopedFrameKind::OpsPush {
        ops: RoomScopedOpsList::new(vec![anchor()]).unwrap(),
        objects: RoomScopedObjectBatch::new(vec![object_push(2000)]).unwrap(),
        epoch_key_grants: RoomScopedEpochKeyGrantBatch::new(vec![epoch_key_grant(1)]).unwrap(),
    }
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

fn object_fetch_kind() -> RoomScopedFrameKind {
    RoomScopedFrameKind::ObjectFetch {
        object_ids: RoomScopedObjectFetchList::new(vec![
            ContentId::from_bytes([1; 32]),
            ContentId::from_bytes([2; 32]),
        ])
        .unwrap(),
    }
}

fn objects_kind() -> RoomScopedFrameKind {
    RoomScopedFrameKind::Objects {
        objects: RoomScopedObjectBatch::new(vec![object_push(2000)]).unwrap(),
    }
}

fn join_request_kind() -> RoomScopedFrameKind {
    let request = join_request();
    RoomScopedFrameKind::JoinRequest(request, request.unsigned.invite_operation_id)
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
    }
}

fn join_link_request_anonymous_kind() -> RoomScopedFrameKind {
    RoomScopedFrameKind::JoinLinkRequest { display_name: None }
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

fn root_envelope(account_id: AccountId, device_id: DeviceId, nonce: u8) -> RootGovernanceEnvelope {
    let authorized = DeviceAuthorizedPayload {
        version: WireVersion::new(),
        device_id,
        device_generation: 1,
        signing_public_key: Ed25519PublicKey::from_bytes([nonce; 32]),
        encryption_public_key: X25519PublicKey::from_bytes([nonce; 32]),
        iroh_endpoint_id: IrohEndpointId::from_bytes([nonce; 32]),
        mailbox_inbox_id: MailboxInboxId::from_bytes([nonce; 32]),
    };
    let id_body = GovernanceOpIdBody {
        version: WireVersion::new(),
        account_id,
        parents: BoundedVec::new(Vec::new()).unwrap(),
        logical_height: 0,
        action_kind: GovernanceActionKind::AUTHORIZE,
        action_schema_version: 1,
        action_payload: BoundedBytes::new(encode_canonical_body(&authorized).unwrap()).unwrap(),
    };
    RootGovernanceEnvelope {
        version: WireVersion::new(),
        unsigned: RootGovernanceUnsigned {
            version: WireVersion::new(),
            governance_op_id: derive_governance_op_id(&id_body).unwrap(),
            id_body,
        },
        root_signature: Ed25519Signature::from_bytes([nonce; 64]),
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

fn attachment_permit_request_kind() -> RoomScopedFrameKind {
    RoomScopedFrameKind::AttachmentPermitRequest {
        origin_operation_id: RoomOperationId::from_bytes([40; 32]),
        nonce: RoomScopedAttachmentPermitNonce::from_bytes([41; 32]),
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

// ---------------------------------------------------------------------------
// Round trips.
// ---------------------------------------------------------------------------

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
        RoomScopedFrameKind::SupportFetchRequest(support_fetch_request()),
        RoomScopedFrameKind::SupportFetchResponse(support_fetch_response()),
        object_fetch_kind(),
        objects_kind(),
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
        join_link_response_invited_kind(),
        join_link_response_stored_kind(),
        join_link_response_refused_kind(),
        authority_request_kind(),
        authority_response_page_kind(),
        authority_unavailable_kind(),
    ];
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
fn frame_rejects_unknown_tag_and_trailing_bytes() {
    let value = frame(RoomScopedFrameKind::Close {
        code: RoomScopedCloseCode::DONE,
        retry_after_ms: None,
    });
    let encoded = encode_canonical_body(&value).unwrap();

    // `version` is the first byte; the frame-kind tag is the next one.
    let mut unknown_tag = encoded.clone();
    unknown_tag[1] = 99;
    assert!(decode_canonical_body::<RoomScopedFrame>(&unknown_tag).is_err());

    let mut trailing = encoded;
    trailing.push(0);
    assert!(decode_canonical_body::<RoomScopedFrame>(&trailing).is_err());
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
fn support_fetch_rejects_version_mismatch() {
    let request = support_fetch_request();
    request.validate_shape().unwrap();
    let mut encoded = encode_canonical_body(&request).unwrap();
    encoded[0] = 2;
    assert!(decode_canonical_body::<RoomScopedSupportFetchRequest>(&encoded).is_err());

    let response = support_fetch_response();
    response.validate_shape().unwrap();
    let mut encoded = encode_canonical_body(&response).unwrap();
    encoded[0] = 2;
    assert!(decode_canonical_body::<RoomScopedSupportFetchResponse>(&encoded).is_err());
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
    let RoomScopedFrameKind::Heads {
        scope, generation, ..
    } = ok
    else {
        unreachable!("heads_kind always builds a Heads variant")
    };

    let zero = RoomScopedFrameKind::Heads {
        scope,
        generation,
        heads: RoomScopedHeadsList::new(vec![RoomOperationId::from_bytes([0; 32])]).unwrap(),
        page: 0,
    };
    assert!(matches!(
        zero.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidHeads)
    ));

    let unsorted = RoomScopedFrameKind::Heads {
        scope,
        generation,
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
        generation,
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

    let mut wrong_generation = generation;
    wrong_generation.scope_id = RoomScopeId::from_bytes([99; 32]);
    let mismatched = RoomScopedFrameKind::Heads {
        scope,
        generation: wrong_generation,
        heads: RoomScopedHeadsList::new(vec![RoomOperationId::from_bytes([1; 32])]).unwrap(),
        page: 0,
    };
    assert!(matches!(
        mismatched.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidScope)
    ));

    // Bound: 128 heads succeed; 129 fail at construction.
    RoomScopedHeadsList::new(vec![RoomOperationId::from_bytes([1; 32]); 128]).unwrap();
    assert!(RoomScopedHeadsList::new(vec![RoomOperationId::from_bytes([1; 32]); 129]).is_err());
}

#[test]
fn ops_push_and_want_respect_bounds() {
    let op = anchor();
    RoomScopedOpsList::new(vec![op.clone(); 32]).unwrap();
    assert!(RoomScopedOpsList::new(vec![op.clone(); 33]).is_err());

    // ADR 0055 owner decision 20: `OpsPush.epoch_key_grants` bounds at 32
    // entries, exactly like every other `ChannelEpochKeyGrantPage`-style list.
    RoomScopedEpochKeyGrantBatch::new(vec![epoch_key_grant(1); 32]).unwrap();
    assert!(RoomScopedEpochKeyGrantBatch::new(vec![epoch_key_grant(1); 33]).is_err());

    let ok = RoomScopedFrameKind::OpsPush {
        ops: RoomScopedOpsList::new(vec![op; 32]).unwrap(),
        objects: RoomScopedObjectBatch::new(vec![object_push(2000)]).unwrap(),
        epoch_key_grants: RoomScopedEpochKeyGrantBatch::new(vec![epoch_key_grant(1)]).unwrap(),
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
    let unsorted = RoomScopedFrameKind::AuthorityPage {
        commitment: commitment.clone(),
        envelopes: RoomScopedAuthorityEnvelopes::new(vec![second.clone(), first.clone()]).unwrap(),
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
    };
    assert!(matches!(
        zero_origin.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidAttachmentPermitRequest)
    ));

    let zero_nonce = RoomScopedFrameKind::AttachmentPermitRequest {
        origin_operation_id: RoomOperationId::from_bytes([40; 32]),
        nonce: RoomScopedAttachmentPermitNonce::from_bytes([0; 32]),
    };
    assert!(matches!(
        zero_nonce.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidAttachmentPermitRequest)
    ));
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
fn attachment_permit_refusal_code_is_closed() {
    for code in [1_u16, 2, 3, 4] {
        RoomScopedAttachmentPermitRefusal::from_code(code).unwrap();
    }
    for code in [0_u16, 5, u16::MAX] {
        assert!(matches!(
            RoomScopedAttachmentPermitRefusal::from_code(code),
            Err(RoomScopedSessionShapeError::UnknownAttachmentPermitRefusal)
        ));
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

// ---------------------------------------------------------------------------
// ADR 0055 plan slice S25b2: join-link request/response.
// ---------------------------------------------------------------------------

#[test]
fn join_link_display_name_rejects_empty_long_and_control_characters() {
    join_link_request_kind().validate_shape().unwrap();
    join_link_request_anonymous_kind().validate_shape().unwrap();

    let empty = RoomScopedFrameKind::JoinLinkRequest {
        display_name: Some(RoomScopedJoinLinkDisplayName::new(String::new()).unwrap()),
    };
    assert!(matches!(
        empty.validate_shape(),
        Err(RoomScopedSessionShapeError::InvalidJoinLinkDisplayName)
    ));

    let control_character = RoomScopedFrameKind::JoinLinkRequest {
        display_name: Some(RoomScopedJoinLinkDisplayName::new("a\u{0007}b".to_owned()).unwrap()),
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
    }
    .validate_shape()
    .unwrap();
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
fn join_link_refusal_code_is_closed() {
    for code in [1_u16, 2, 3, 4] {
        RoomScopedJoinLinkRefusal::from_code(code).unwrap();
    }
    for code in [0_u16, 5, u16::MAX] {
        assert!(matches!(
            RoomScopedJoinLinkRefusal::from_code(code),
            Err(RoomScopedSessionShapeError::UnknownJoinLinkRefusal)
        ));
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
