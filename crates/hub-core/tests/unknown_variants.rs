//! Unknown-variant receive tolerance: a value this build does not know is skipped or parked,
//! never a panic and never the rest of the frame or page.

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    channel_object::{
        ChannelObjectCommitment, ChannelObjectIdentity, ChannelObjectKind, derive_channel_object_id,
    },
    channel_publication::{ChannelPublicationKind, decode_scoped_channel_publication},
    codec::{
        CanonicalWireError, UnknownPart, decode_canonical_body,
        decode_canonical_body_preserving_unknown, encode_canonical_body,
        encode_canonical_body_preserving_unknown,
    },
    content::{
        CONTENT_CIPHER_SUITE, CONTENT_CONTAINER_VERSION, ContentDescriptorBinding, ContentKind,
    },
    device_sync::{DeviceSyncRecord, DeviceSyncRecordKind, SyncSessionClose},
    dm_history::{DmHistoryEntry, DmHistoryEntryKind, DmHistoryEntryPayload},
    frame::{FrameError, FrameHeader, decode_frame, encode_frame},
    friend::FriendPacketBody,
    ids::{
        AccountId, CiphertextBlobHash, DeliveryId, DeviceId, EncryptionKeyId, ManifestId,
        RoomChannelId, RoomId, RoomOperationId,
    },
    limits::PAYLOAD_AEAD_TAG_BYTES,
    message::MessageType,
    packet::{PacketAad, PacketEnvelope, PacketIdBody, RecipientKeySlot, derive_packet_id},
    room_scope::{RoomScopeIdBody, RoomScopeKind},
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_session::{
        OpsPushExt, RoomScopedFrame, RoomScopedFrameKind, RoomScopedObjectBatch,
        RoomScopedObjectPush, RoomScopedOpsList, decode_room_scoped_frame,
    },
    sender_authority::{ArtifactAuthorityCarrier, ArtifactSubject},
    wire::{
        ContentType, Ed25519Signature, HpkeEncapsulation, KeyWrapSuite, PacketKind, PacketNonce,
        PayloadClass, WireVersion, WrappedKeyCiphertext,
    },
};

fn bytes(source: &str, name: &str) -> Vec<u8> {
    let hex = source
        .lines()
        .find_map(|line| line.strip_prefix(name)?.strip_prefix('='))
        .expect("the named vector exists");
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
        .collect()
}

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

fn recompute_id(operation: &mut SignedRoomScopedOperation) {
    let id_body = encode_canonical_body_preserving_unknown(&operation.unsigned.id_body).unwrap();
    operation.unsigned.operation_id = RoomOperationId::from_bytes(blake3::derive_key(
        hub_core::domains::IdentifierDomain::RoomScopedOperation.as_str(),
        &id_body,
    ));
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

fn object_push(len: usize) -> RoomScopedObjectPush {
    let identity = ChannelObjectIdentity {
        version: WireVersion::new(),
        scope: writer_scope(),
        kind: ChannelObjectKind::ATTACHMENT,
        author_account_id: AccountId::from_bytes([3; 32]),
        author_device_id: DeviceId::from_bytes([5; 32]),
        author_device_generation: 1,
        object_nonce: [6; 32],
        message: None,
    };
    let commitment = ChannelObjectCommitment {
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
            ciphertext_bytes: len as u64,
            expires_at_ms: None,
        },
    };
    RoomScopedObjectPush {
        commitment,
        ciphertext: BoundedBytes::new(vec![9_u8; len]).unwrap(),
    }
}

fn envelope(kind: PacketKind) -> PacketEnvelope {
    let aad = PacketAad {
        version: WireVersion::new(),
        delivery_id: DeliveryId::from_bytes([1; 16]),
        delivery_revision: 0,
        from_account: AccountId::from_bytes([2; 32]),
        from_device: DeviceId::from_bytes([3; 32]),
        from_device_generation: 1,
        to_account: AccountId::from_bytes([4; 32]),
        packet_seq: 1,
        nonce: PacketNonce::from_bytes([5; 24]),
        created_at_ms: 1,
        expires_at_ms: None,
        sender_manifest_id: ManifestId::from_bytes([6; 32]),
        recipient_manifest_id: ManifestId::from_bytes([7; 32]),
        kind,
        content_type: ContentType::new("application/octet-stream".to_owned()).unwrap(),
        schema_version: 1,
        payload_class: PayloadClass::INLINE,
        key_wrap_suite: KeyWrapSuite::new(),
        ext: Default::default(),
    };
    let recipient_key_slots = BoundedVec::new(vec![RecipientKeySlot {
        target_device: DeviceId::from_bytes([8; 32]),
        target_device_generation: 1,
        encryption_key_id: EncryptionKeyId::from_bytes([9; 32]),
        hpke_enc: HpkeEncapsulation::from_bytes([10; 32]),
        wrapped_key_ciphertext: WrappedKeyCiphertext::from_bytes([11; 48]),
    }])
    .unwrap();
    let ciphertext =
        BoundedBytes::new(vec![0_u8; PAYLOAD_AEAD_TAG_BYTES]).expect("the smallest ciphertext");
    let packet_id_body = PacketIdBody {
        version: aad.version,
        packet_aad: aad.clone(),
        recipient_key_slots: recipient_key_slots.clone(),
        ciphertext: ciphertext.clone(),
    };
    PacketEnvelope {
        version: aad.version,
        delivery_id: aad.delivery_id,
        delivery_revision: aad.delivery_revision,
        from_account: aad.from_account,
        from_device: aad.from_device,
        from_device_generation: aad.from_device_generation,
        to_account: aad.to_account,
        packet_seq: aad.packet_seq,
        nonce: aad.nonce,
        created_at_ms: aad.created_at_ms,
        expires_at_ms: aad.expires_at_ms,
        sender_manifest_id: aad.sender_manifest_id,
        recipient_manifest_id: aad.recipient_manifest_id,
        kind: aad.kind,
        content_type: aad.content_type.clone(),
        schema_version: aad.schema_version,
        payload_class: aad.payload_class,
        key_wrap_suite: aad.key_wrap_suite,
        aad_ext: aad.ext,
        recipient_key_slots,
        ciphertext,
        packet_id: derive_packet_id(&packet_id_body).unwrap(),
        device_signature: Ed25519Signature::from_bytes([12; 64]),
    }
}

fn friend_body(kind: PacketKind) -> FriendPacketBody {
    let packet = envelope(kind);
    FriendPacketBody {
        version: WireVersion::new(),
        authority: ArtifactAuthorityCarrier {
            version: WireVersion::new(),
            subject: ArtifactSubject::packet(packet.packet_id),
            historical_evidence_ref: 0,
            current: None,
            evidence: BoundedVec::new(Vec::new()).unwrap(),
        },
        packet,
        ext: Default::default(),
    }
}

/// Frames: an unknown message code is a typed unknown, and the next frame still reads.
#[test]
fn an_unknown_frame_message_code_is_skipped_and_the_next_frame_reads() {
    let mut unknown = encode_frame(MessageType::Receipt, b"").unwrap();
    unknown[6..8].copy_from_slice(&0x7000_u16.to_be_bytes());
    assert_eq!(
        FrameHeader::decode(&unknown),
        Err(FrameError::UnknownMessageType(0x7000))
    );
    assert!(decode_frame(&encode_frame(MessageType::Receipt, b"").unwrap()).is_ok());
}

/// Friend packets: an unknown packet kind round-trips and passes the immutable carrier shape, so
/// the receive path can park it; a known packet still reads.
#[test]
fn an_unknown_friend_packet_kind_is_accepted_as_opaque_carrier_data() {
    for code in [4_u16, 6, 7, 100, 999] {
        let body = friend_body(PacketKind::from_code(code).unwrap());
        body.validate_immutable_shape()
            .expect("an unknown kind is not malformed");
        let encoded = encode_canonical_body(&body.packet).unwrap();
        let decoded = decode_canonical_body::<PacketEnvelope>(&encoded).unwrap();
        assert_eq!(decoded.kind.code(), code);
        assert!(!decoded.kind.is_known());
    }
    friend_body(PacketKind::GENERIC)
        .validate_immutable_shape()
        .expect("a known packet still reads");
}

/// Property-style: random unknown packet-kind codes enter the friend-packet receive path; none
/// panics, and every one is accepted as opaque carrier data.
#[test]
fn random_unknown_friend_packet_kinds_never_panic() {
    let mut state = 0x243f_6a88_u32;
    for _ in 0..256 {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        let code = u16::try_from(state % 4_096).unwrap();
        let Some(kind) = PacketKind::from_code(code) else {
            continue;
        };
        if kind.is_known() {
            continue;
        }
        friend_body(kind)
            .validate_immutable_shape()
            .unwrap_or_else(|error| panic!("kind {code} panicked or was malformed: {error:?}"));
    }
}

/// DM history: an unknown entry kind keeps its payload as received, and a known entry still reads.
#[test]
fn an_unknown_dm_history_entry_kind_is_kept_as_received() {
    // 18 is the Space reads row and 20 the mini app update.
    let kind = postcard::from_bytes::<DmHistoryEntryKind>(&[22]).unwrap();
    let entry = DmHistoryEntry {
        seq: 1,
        peer: AccountId::from_bytes([1; 32]),
        kind,
        payload: DmHistoryEntryPayload::new(vec![1, 2, 3]).unwrap(),
    };
    entry.validate_shape().unwrap();
    assert!(matches!(
        entry.decode(),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(22)))
    ));
}

/// Room operations: an unknown scope or grant kind is named and left out alone; the known
/// operation beside it stays in the frame.
#[test]
fn an_unknown_room_operation_kind_is_skipped_alone() {
    let mut unknown = anchor();
    unknown.unsigned.id_body.scope.kind = RoomScopeKind::from_code(99).unwrap();
    recompute_id(&mut unknown);
    assert_eq!(unknown.unknown_part().unwrap(), Some(UnknownPart::Kind(99)));
    let known = anchor();
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::OpsPush {
            ops: RoomScopedOpsList::new(vec![known.clone(), unknown.clone()]).unwrap(),
            objects: RoomScopedObjectBatch::new(Vec::new()).unwrap(),
            ext: OpsPushExt::default(),
        },
    };
    let encoded = encode_canonical_body_preserving_unknown(&frame).unwrap();
    let read = decode_room_scoped_frame(&encoded).unwrap();
    let frame = read.frame.expect("the known operation keeps the frame");
    assert_eq!(
        frame.kind,
        RoomScopedFrameKind::OpsPush {
            ops: RoomScopedOpsList::new(vec![known]).unwrap(),
            objects: RoomScopedObjectBatch::new(Vec::new()).unwrap(),
            ext: OpsPushExt::default(),
        }
    );
    assert_eq!(read.not_understood, vec![unknown.unsigned.operation_id]);
}

/// Property-style: random unknown scope and grant codes through the room-operation path.
#[test]
fn random_unknown_room_operation_kinds_never_panic() {
    let known = anchor();
    let mut state = 0x9e37_79b9_u32;
    for step in 0..256 {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let code = u16::try_from(state % 4_096).unwrap();
        if RoomScopeKind::from_code(code).is_some_and(|kind| kind.is_known())
            || hub_core::room_scoped_operation::RoomScopedGrantKind::from_code(code)
                .is_some_and(|kind| kind.is_known())
        {
            continue;
        }
        let mut operation = anchor();
        if step % 2 == 0 {
            operation.unsigned.id_body.scope.kind = RoomScopeKind::from_code(code).unwrap();
        } else {
            operation.unsigned.id_body.authority.authorizing_grant.kind =
                hub_core::room_scoped_operation::RoomScopedGrantKind::from_code(code).unwrap();
        }
        recompute_id(&mut operation);
        assert_eq!(
            operation.unknown_part().unwrap(),
            Some(UnknownPart::Kind(code))
        );
        let frame = RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::OpsPush {
                ops: RoomScopedOpsList::new(vec![known.clone(), operation]).unwrap(),
                objects: RoomScopedObjectBatch::new(Vec::new()).unwrap(),
                ext: OpsPushExt::default(),
            },
        };
        let encoded = encode_canonical_body_preserving_unknown(&frame).unwrap();
        let read = decode_room_scoped_frame(&encoded).expect("no panic");
        assert!(read.frame.is_some());
        assert_eq!(read.not_understood.len(), 1);
    }
}

/// Room objects: an object of an unknown identity kind is skipped alone; a known object in the
/// same frame stays.
#[test]
fn an_unknown_room_object_kind_is_skipped_alone() {
    let known = object_push(2_048);
    let mut unknown = known.clone();
    unknown.commitment.identity.kind = ChannelObjectKind::from_code(9).unwrap();
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::OpsPush {
            ops: RoomScopedOpsList::new(Vec::new()).unwrap(),
            objects: RoomScopedObjectBatch::new(vec![unknown, known.clone()]).unwrap(),
            ext: OpsPushExt::default(),
        },
    };
    let encoded = encode_canonical_body_preserving_unknown(&frame).unwrap();
    let read = decode_room_scoped_frame(&encoded).unwrap();
    let read = read.frame.expect("the known object keeps the frame");
    match read.kind {
        RoomScopedFrameKind::OpsPush { objects, .. } => {
            assert_eq!(objects.as_slice(), &[known]);
        }
        other => panic!("unexpected frame: {other:?}"),
    }
}

/// Room publications: an unknown publication kind is a typed unknown, and its operation keeps
/// its place in a frame beside a known one.
#[test]
fn an_unknown_room_publication_kind_is_unknown_and_does_not_drop_the_frame() {
    let known = anchor();
    let mut publication = decode_canonical_body::<
        hub_core::channel_publication::ChannelObjectPublication,
    >(known.unsigned.id_body.operation_body.as_slice())
    .unwrap();
    publication.kind = postcard::from_bytes::<ChannelPublicationKind>(&[9])
        .expect("a future publication kind reads as its code");
    let body = encode_canonical_body_preserving_unknown(&publication).unwrap();
    let mut unknown = known.clone();
    unknown.unsigned.id_body.operation_body = BoundedBytes::new(body).unwrap();
    recompute_id(&mut unknown);
    assert!(matches!(
        decode_scoped_channel_publication(&unknown),
        Err(
            hub_core::channel_publication::ChannelPublicationError::Canonical(
                CanonicalWireError::Unknown(UnknownPart::Kind(9))
            )
        )
    ));
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::OpsPush {
            ops: RoomScopedOpsList::new(vec![known.clone(), unknown.clone()]).unwrap(),
            objects: RoomScopedObjectBatch::new(Vec::new()).unwrap(),
            ext: OpsPushExt::default(),
        },
    };
    let encoded = encode_canonical_body_preserving_unknown(&frame).unwrap();
    let read = decode_room_scoped_frame(&encoded).unwrap();
    match read.frame.unwrap().kind {
        RoomScopedFrameKind::OpsPush { ops, .. } => {
            assert_eq!(
                ops.as_slice(),
                &[known, unknown],
                "the rest of the frame stays"
            );
        }
        other => panic!("unexpected frame: {other:?}"),
    }
}

/// Sync documents: an unknown record kind is a typed unknown, and the next known record reads.
#[test]
fn an_unknown_sync_record_kind_is_unknown_and_the_next_record_reads() {
    let unknown = DeviceSyncRecord {
        version: WireVersion::new(),
        record_kind: DeviceSyncRecordKind::from_code(77).unwrap(),
        schema_version: 1,
        payload: BoundedBytes::new(vec![1, 2, 3]).unwrap(),
        ext: Default::default(),
    };
    let encoded = encode_canonical_body_preserving_unknown(&unknown).unwrap();
    assert!(matches!(
        decode_canonical_body_preserving_unknown::<DeviceSyncRecord>(&encoded),
        Ok((_, Some(UnknownPart::Kind(77))))
    ));
    let close = DeviceSyncRecord::from_session_close(&SyncSessionClose {
        version: WireVersion::new(),
        ext: Default::default(),
    })
    .unwrap();
    let encoded = encode_canonical_body(&close).unwrap();
    assert_eq!(
        decode_canonical_body::<DeviceSyncRecord>(&encoded).unwrap(),
        close
    );
}
