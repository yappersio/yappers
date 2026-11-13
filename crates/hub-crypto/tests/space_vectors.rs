//! Golden vectors for the Space operation and message formats (freeze W6).

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    channel_message_payload::{
        ChannelMessageAttachmentReference, ChannelMessageBody, ChannelMessagePayload,
        ChannelMessageReplyReference, ChannelMessageText,
    },
    channel_object::{
        ChannelObjectCommitment, ChannelObjectIdentity, ChannelObjectKind, RoomScopedMessageIdBody,
        derive_channel_object_commitment_digest, derive_channel_object_id,
        derive_room_scoped_message_id,
    },
    channel_publication::{ChannelObjectPublication, ChannelPublicationKind},
    channel_tombstone::ChannelMessageTombstone,
    codec::{decode_canonical_body, encode_canonical_body},
    content::{
        CONTENT_CIPHER_SUITE, CONTENT_CONTAINER_VERSION, ContentDescriptorBinding, ContentFileName,
        ContentKind,
    },
    domains::{SignatureDomain, signature_preimage},
    ids::{
        AccountId, ChannelKeyEpochId, CiphertextBlobHash, ContentId, DeviceId, ManifestId,
        RoomChannelId, RoomId, RoomOperationId,
    },
    room_operation::RoomOperationKind,
    room_scope::{RoomScopeIdBody, RoomScopeKind},
    room_scoped_operation::{
        RoomScopedGrantKind, RoomScopedGrantReference, RoomScopedOperationAuthority,
        RoomScopedOperationIdBody, RoomScopedOperationUnsigned, SignedRoomScopedOperation,
        derive_room_scoped_operation_id,
    },
    wire::{ContentType, KeyWrapSuite, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource};

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

fn id(marker: u8) -> [u8; 32] {
    [marker; 32]
}

fn kind_from_u16(code: u16) -> RoomOperationKind {
    let encoded = postcard::to_allocvec(&code).unwrap();
    postcard::from_bytes(&encoded).unwrap()
}

fn room_scope() -> RoomScopeIdBody {
    RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::SPACE_GOVERNANCE,
        room_id: RoomId::from_bytes(id(1)),
        channel_id: None,
        subject_account_id: None,
        authority_grant_id: None,
    }
}

fn channel_scope() -> RoomScopeIdBody {
    RoomScopeIdBody {
        kind: RoomScopeKind::CHANNEL_AUTHORITY,
        channel_id: Some(RoomChannelId::from_bytes(id(2))),
        ..room_scope()
    }
}

fn writer_scope() -> RoomScopeIdBody {
    RoomScopeIdBody {
        kind: RoomScopeKind::WRITER_LANE,
        channel_id: Some(RoomChannelId::from_bytes(id(2))),
        subject_account_id: Some(AccountId::from_bytes(id(3))),
        authority_grant_id: Some(RoomOperationId::from_bytes(id(4))),
        ..room_scope()
    }
}

fn operation(
    device: &DeviceKeyBundle,
    scope: RoomScopeIdBody,
    authority: RoomScopedOperationAuthority,
    kind: RoomOperationKind,
    parents: Vec<RoomOperationId>,
) -> SignedRoomScopedOperation {
    let body = RoomScopedOperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        scope,
        author_account_id: AccountId::from_bytes(id(3)),
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: ManifestId::from_bytes(id(6)),
        author_seq: 1,
        previous_operation_id: None,
        causal_parents: BoundedVec::new(parents).unwrap(),
        authority,
        created_at_ms: 1_700_000_000_000,
        operation_kind: kind,
        operation_body: BoundedBytes::new(vec![0x44]).unwrap(),
    };
    let operation_id = derive_room_scoped_operation_id(&body).unwrap();
    device
        .sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id,
            id_body: body,
        })
        .unwrap()
}

fn space_operation(
    device: &DeviceKeyBundle,
    kind: RoomOperationKind,
    parents: Vec<RoomOperationId>,
) -> SignedRoomScopedOperation {
    operation(
        device,
        room_scope(),
        RoomScopedOperationAuthority {
            space_scope: room_scope(),
            channel_scope: None,
            authorizing_grant: RoomScopedGrantReference {
                kind: RoomScopedGrantKind::PUBLIC_GENESIS,
                operation_id: None,
            },
        },
        kind,
        parents,
    )
}

fn channel_operation(device: &DeviceKeyBundle) -> SignedRoomScopedOperation {
    operation(
        device,
        channel_scope(),
        RoomScopedOperationAuthority {
            space_scope: room_scope(),
            channel_scope: Some(channel_scope()),
            authorizing_grant: RoomScopedGrantReference {
                kind: RoomScopedGrantKind::PUBLIC_GENESIS,
                operation_id: None,
            },
        },
        RoomOperationKind::CHANNEL,
        Vec::new(),
    )
}

fn writer_operation(
    device: &DeviceKeyBundle,
    parents: Vec<RoomOperationId>,
) -> SignedRoomScopedOperation {
    operation(
        device,
        writer_scope(),
        RoomScopedOperationAuthority {
            space_scope: room_scope(),
            channel_scope: Some(channel_scope()),
            authorizing_grant: RoomScopedGrantReference {
                kind: RoomScopedGrantKind::PUBLIC_OPERATION,
                operation_id: Some(RoomOperationId::from_bytes(id(4))),
            },
        },
        RoomOperationKind::MESSAGE,
        parents,
    )
}

fn message_body() -> RoomScopedMessageIdBody {
    RoomScopedMessageIdBody {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes(id(1)),
        channel_id: RoomChannelId::from_bytes(id(2)),
        author_account_id: AccountId::from_bytes(id(3)),
        nonce: id(7),
    }
}

fn object_identity() -> ChannelObjectIdentity {
    ChannelObjectIdentity {
        version: WireVersion::new(),
        scope: writer_scope(),
        kind: ChannelObjectKind::MESSAGE_REVISION,
        author_account_id: AccountId::from_bytes(id(3)),
        author_device_id: DeviceId::from_bytes(id(5)),
        author_device_generation: 1,
        object_nonce: id(10),
        message: Some(message_body()),
    }
}

fn commitment() -> ChannelObjectCommitment {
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
            ciphertext_blob_hash: CiphertextBlobHash::from_bytes(id(13)),
            ciphertext_bytes: 4300,
            expires_at_ms: None,
        },
    }
}

fn payload(text: Option<&str>) -> ChannelMessagePayload {
    ChannelMessagePayload {
        ext: Default::default(),
        version: WireVersion::new(),
        text: text.map(|text| ChannelMessageText::new(text.to_owned()).unwrap()),
        attachments: Default::default(),
    }
}

fn reply() -> ChannelMessageReplyReference {
    ChannelMessageReplyReference {
        version: WireVersion::new(),
        target_operation_id: RoomOperationId::from_bytes(id(9)),
        ext: Default::default(),
    }
}

fn with_region(mut payload: ChannelMessagePayload) -> ChannelMessagePayload {
    payload.ext.channel_refs = Some(
        hub_core::channel_message_payload::ChannelRefs::new(vec![
            hub_core::channel_message_payload::ChannelRef {
                start: 0,
                len: 5,
                channel_id: RoomChannelId::from_bytes(id(2)),
            },
        ])
        .unwrap(),
    );
    payload
}

fn attachment() -> ChannelMessageAttachmentReference {
    ChannelMessageAttachmentReference {
        version: WireVersion::new(),
        origin_operation_id: RoomOperationId::from_bytes(id(8)),
        content_id: ContentId::from_bytes(id(11)),
        ciphertext_blob_hash: CiphertextBlobHash::from_bytes(id(12)),
        ciphertext_bytes: 1204,
        plaintext_bytes: 1000,
        file_name: ContentFileName::new("photo.png".to_owned()).unwrap(),
        media_type: ContentType::new("image/png".to_owned()).unwrap(),
        ext: Default::default(),
    }
}

fn message_body_values() -> [(&'static str, ChannelMessageBody); 4] {
    [
        (
            "MESSAGE_BODY_PLAIN",
            ChannelMessageBody {
                payload: payload(Some("hello")),
                reply_to: None,
            },
        ),
        (
            "MESSAGE_BODY_WITH_REGION",
            ChannelMessageBody {
                payload: with_region(payload(Some("hello"))),
                reply_to: None,
            },
        ),
        (
            "MESSAGE_BODY_WITH_REPLY",
            ChannelMessageBody {
                payload: payload(Some("hello")),
                reply_to: Some(reply()),
            },
        ),
        (
            "MESSAGE_BODY_WITH_REGION_AND_REPLY",
            ChannelMessageBody {
                payload: with_region(payload(Some("hello"))),
                reply_to: Some(reply()),
            },
        ),
    ]
}

fn vectors() -> Vec<(&'static str, Vec<u8>)> {
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(5)).unwrap();
    let mut out = Vec::new();
    let mut push = |name: &'static str, bytes: Vec<u8>| out.push((name, bytes));

    push(
        "SPACE_OP_SIGNER_PUBLIC_KEY",
        device.signing_key().public_key().as_bytes().to_vec(),
    );
    for (name, operation) in [
        (
            "SPACE_OP_GOVERNANCE_MIN",
            space_operation(&device, RoomOperationKind::GOVERNANCE, Vec::new()),
        ),
        ("SPACE_OP_CHANNEL_AUTHORITY_MIN", channel_operation(&device)),
        (
            "SPACE_OP_WRITER_LANE_MIN",
            writer_operation(&device, Vec::new()),
        ),
    ] {
        let unsigned = encode_canonical_body(&operation.unsigned).unwrap();
        let name: &'static str = Box::leak(name.to_owned().into_boxed_str());
        push(name, unsigned.clone());
        push(
            Box::leak(format!("{name}_ID").into_boxed_str()),
            operation.unsigned.operation_id.as_bytes().to_vec(),
        );
        push(
            Box::leak(format!("{name}_PREIMAGE").into_boxed_str()),
            signature_preimage(SignatureDomain::RoomScopedOperation, &unsigned).unwrap(),
        );
        push(
            Box::leak(format!("{name}_SIGNATURE").into_boxed_str()),
            operation.device_signature.as_bytes().to_vec(),
        );
        push(
            Box::leak(format!("{name}_SIGNED").into_boxed_str()),
            encode_canonical_body(&operation).unwrap(),
        );
    }

    let parents = (1..=32)
        .map(|marker| RoomOperationId::from_bytes(id(marker)))
        .collect();
    let operation = writer_operation(&device, parents);
    let unsigned = encode_canonical_body(&operation.unsigned).unwrap();
    push("SPACE_OP_WRITER_LANE_MAX_PARENTS", unsigned.clone());
    push(
        "SPACE_OP_WRITER_LANE_MAX_PARENTS_ID",
        operation.unsigned.operation_id.as_bytes().to_vec(),
    );
    push(
        "SPACE_OP_WRITER_LANE_MAX_PARENTS_PREIMAGE",
        signature_preimage(SignatureDomain::RoomScopedOperation, &unsigned).unwrap(),
    );
    push(
        "SPACE_OP_WRITER_LANE_MAX_PARENTS_SIGNATURE",
        operation.device_signature.as_bytes().to_vec(),
    );
    push(
        "SPACE_OP_WRITER_LANE_MAX_PARENTS_SIGNED",
        encode_canonical_body(&operation).unwrap(),
    );

    for (name, code) in [
        ("SPACE_OP_UNKNOWN_KIND_EVEN", 60_000_u16),
        ("SPACE_OP_UNKNOWN_KIND_ODD", 60_001_u16),
    ] {
        let operation = space_operation(&device, kind_from_u16(code), Vec::new());
        let unsigned = encode_canonical_body(&operation.unsigned).unwrap();
        push(name, unsigned.clone());
        push(
            Box::leak(format!("{name}_ID").into_boxed_str()),
            operation.unsigned.operation_id.as_bytes().to_vec(),
        );
        push(
            Box::leak(format!("{name}_PREIMAGE").into_boxed_str()),
            signature_preimage(SignatureDomain::RoomScopedOperation, &unsigned).unwrap(),
        );
        push(
            Box::leak(format!("{name}_SIGNATURE").into_boxed_str()),
            operation.device_signature.as_bytes().to_vec(),
        );
        push(
            Box::leak(format!("{name}_SIGNED").into_boxed_str()),
            encode_canonical_body(&operation).unwrap(),
        );
    }

    let body = message_body();
    push(
        "MESSAGE_ID",
        derive_room_scoped_message_id(&body)
            .unwrap()
            .as_bytes()
            .to_vec(),
    );
    let identity = object_identity();
    push(
        "CHANNEL_OBJECT_IDENTITY",
        encode_canonical_body(&identity).unwrap(),
    );
    push(
        "CHANNEL_OBJECT_ID",
        derive_channel_object_id(&identity)
            .unwrap()
            .as_bytes()
            .to_vec(),
    );
    let commitment = commitment();
    push(
        "CHANNEL_OBJECT_COMMITMENT",
        encode_canonical_body(&commitment).unwrap(),
    );
    push(
        "CHANNEL_OBJECT_COMMITMENT_DIGEST",
        derive_channel_object_commitment_digest(&commitment)
            .unwrap()
            .as_bytes()
            .to_vec(),
    );
    let publication = ChannelObjectPublication {
        ext: Default::default(),
        version: WireVersion::new(),
        kind: ChannelPublicationKind::MESSAGE_CREATED,
        commitment,
        original_create_operation_id: None,
        epoch_id: ChannelKeyEpochId::from_bytes(id(14)),
    };
    push(
        "CHANNEL_PUBLICATION_CREATE",
        encode_canonical_body(&publication).unwrap(),
    );
    let tombstone = ChannelMessageTombstone {
        ext: Default::default(),
        version: WireVersion::new(),
        message: body,
        original_create_operation_id: RoomOperationId::from_bytes(id(8)),
    };
    push(
        "CHANNEL_TOMBSTONE",
        encode_canonical_body(&tombstone).unwrap(),
    );

    for (name, value) in message_body_values() {
        push(name, value.encode().unwrap());
    }
    let mut one_attachment = payload(None);
    one_attachment.attachments = BoundedVec::new(vec![attachment()]).unwrap();
    push(
        "MESSAGE_PAYLOAD_ONE_ATTACHMENT",
        encode_canonical_body(&one_attachment).unwrap(),
    );
    out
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

const GOLDEN: &str = include_str!("../../../testdata/wire-protocol/space-vectors.txt");

#[test]
fn space_vectors_match_the_checked_in_file() {
    let expected = parse_vectors(GOLDEN);
    let actual = vectors();
    assert_eq!(expected.len(), actual.len(), "vector count changed");
    for (name, bytes) in actual {
        assert_eq!(expected.get(name).expect(name), &bytes, "{name}");
    }
    // The four body shapes decode back to the exact value, and the reply boundary is exact.
    for (name, value) in message_body_values() {
        let bytes = expected.get(name).unwrap();
        assert_eq!(ChannelMessageBody::decode(bytes).unwrap(), value, "{name}");
    }
    for (name, code) in [
        ("SPACE_OP_UNKNOWN_KIND_EVEN", 60_000_u16),
        ("SPACE_OP_UNKNOWN_KIND_ODD", 60_001_u16),
    ] {
        let signed_name = format!("{name}_SIGNED");
        let operation = decode_canonical_body::<SignedRoomScopedOperation>(
            expected.get(signed_name.as_str()).unwrap(),
        )
        .unwrap();
        assert_eq!(
            operation.unsigned.id_body.operation_kind,
            kind_from_u16(code)
        );
        assert_eq!(operation.unknown_part().unwrap(), None);
    }
    let mut reply = parse_vectors(GOLDEN)["MESSAGE_BODY_WITH_REPLY"].clone();
    reply.push(0);
    assert!(ChannelMessageBody::decode(&reply).is_err());
}

#[test]
#[ignore = "manual golden fixture regeneration"]
fn print_space_vectors() {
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
