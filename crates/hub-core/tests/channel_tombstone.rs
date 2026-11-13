#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    bounded::BoundedBytes, channel_publication::*, channel_tombstone::*,
    codec::decode_canonical_body, ids::*, room_operation::RoomOperationKind,
    room_scope::RoomScopeKind, room_scoped_operation::*, wire::*,
};
fn bytes(source: &str, name: &str) -> Vec<u8> {
    let h = source
        .lines()
        .find_map(|line| line.strip_prefix(name).and_then(|v| v.strip_prefix('=')))
        .unwrap();
    (0..h.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap())
        .collect()
}
fn vector(name: &str) -> Vec<u8> {
    bytes(
        include_str!("../../../testdata/wire-v1/channel-tombstone-vectors.txt"),
        name,
    )
}
fn original() -> SignedRoomScopedOperation {
    // Nonzero placeholder signature: these tests prove shape/context only.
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
fn target() -> ChannelMessageTombstone {
    let op = original();
    ChannelMessageTombstone {
        ext: Default::default(),
        version: WireVersion::new(),
        message: decode_scoped_channel_publication(&op)
            .unwrap()
            .commitment
            .identity
            .message
            .unwrap(),
        original_create_operation_id: op.unsigned.operation_id,
    }
}
fn rehash(op: &mut SignedRoomScopedOperation) {
    op.unsigned.operation_id = derive_room_scoped_operation_id(&op.unsigned.id_body).unwrap();
}
fn envelope(value: ChannelMessageTombstone, account: u8, device: u8) -> SignedRoomScopedOperation {
    let mut op = original();
    let body = &mut op.unsigned.id_body;
    body.operation_kind = RoomOperationKind::MODERATION;
    body.operation_body = BoundedBytes::new(encode_canonical_body(&value).unwrap()).unwrap();
    body.author_account_id = AccountId::from_bytes([account; 32]);
    body.author_device_id = DeviceId::from_bytes([device; 32]);
    body.scope.subject_account_id = Some(body.author_account_id);
    body.scope.authority_grant_id = Some(RoomOperationId::from_bytes([11; 32]));
    body.authority.authorizing_grant.operation_id = body.scope.authority_grant_id;
    rehash(&mut op);
    op
}

#[test]
#[ignore = "manual golden fixture regeneration"]
fn print_channel_tombstone_vectors() {
    let value = target();
    let op = envelope(value, 10, 5);
    let hex = |bytes: &[u8]| {
        bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    println!(
        "tombstone.body={}",
        hex(&encode_canonical_body(&target()).unwrap())
    );
    println!(
        "tombstone.operation_id={}",
        hex(op.unsigned.operation_id.as_bytes())
    );
    println!(
        "tombstone.unsigned={}",
        hex(&encode_canonical_body(&op.unsigned).unwrap())
    );
}

#[test]
fn tombstone_body_and_moderator_envelope_match_independent_vectors() {
    let value = target();
    let encoded = encode_canonical_body(&value).unwrap();
    assert_eq!(
        encoded.len(),
        CHANNEL_MESSAGE_TOMBSTONE_BYTES - hub_core::limits::SMALL_EXTENSION_BYTES
    );
    assert_eq!(encoded, vector("tombstone.body"));
    assert_eq!(
        decode_canonical_body::<ChannelMessageTombstone>(&encoded).unwrap(),
        value
    );
    let op = envelope(value, 10, 5);
    assert_eq!(
        encode_canonical_body(&op.unsigned).unwrap(),
        vector("tombstone.unsigned")
    );
    assert_eq!(
        op.unsigned.operation_id.as_bytes().as_slice(),
        vector("tombstone.operation_id")
    );
}

#[test]
fn tombstone_context_allows_same_author_sibling_and_foreign_actor_without_permission_claim() {
    for (account, device) in [(3, 5), (3, 6), (10, 5)] {
        let op = envelope(target(), account, device);
        validate_channel_tombstone_context(&op, &original()).unwrap();
    }
}

#[test]
fn tombstone_rejects_wrong_envelope_and_exact_create_context() {
    for kind in [
        RoomOperationKind::MESSAGE,
        RoomOperationKind::GOVERNANCE,
        RoomOperationKind::METADATA,
    ] {
        let mut op = envelope(target(), 10, 5);
        op.unsigned.id_body.operation_kind = kind;
        rehash(&mut op);
        assert!(decode_scoped_channel_tombstone(&op).is_err());
    }
    let mut wrong = envelope(target(), 10, 5);
    wrong.unsigned.id_body.scope.kind = RoomScopeKind::CHANNEL_AUTHORITY;
    wrong.unsigned.id_body.scope.subject_account_id = None;
    wrong.unsigned.id_body.scope.authority_grant_id = None;
    rehash(&mut wrong);
    assert!(decode_scoped_channel_tombstone(&wrong).is_err());
    let mut wrong = envelope(target(), 10, 5);
    wrong.unsigned.id_body.scope.channel_id = Some(RoomChannelId::from_bytes([20; 32]));
    let channel_scope = wrong
        .unsigned
        .id_body
        .authority
        .channel_scope
        .as_mut()
        .unwrap();
    channel_scope.channel_id = wrong.unsigned.id_body.scope.channel_id;
    rehash(&mut wrong);
    assert!(decode_scoped_channel_tombstone(&wrong).is_err());
    for index in 0..3 {
        let mut value = target();
        match index {
            0 => value.original_create_operation_id = RoomOperationId::from_bytes([20; 32]),
            1 => value.message.author_account_id = AccountId::from_bytes([20; 32]),
            _ => value.message.nonce = [20; 32],
        }
        assert!(validate_channel_tombstone_context(&envelope(value, 10, 5), &original()).is_err());
    }
    let mut wrong_create = original();
    let mut payload = decode_scoped_channel_publication(&wrong_create).unwrap();
    payload.kind = ChannelPublicationKind::MESSAGE_EDITED;
    payload.original_create_operation_id = Some(RoomOperationId::from_bytes([20; 32]));
    wrong_create.unsigned.id_body.operation_body =
        BoundedBytes::new(encode_canonical_body(&payload).unwrap()).unwrap();
    rehash(&mut wrong_create);
    let mut value = target();
    value.original_create_operation_id = wrong_create.unsigned.operation_id;
    assert!(validate_channel_tombstone_context(&envelope(value, 10, 5), &wrong_create).is_err());
}

#[test]
fn tombstone_zero_selectors_and_noncanonical_nested_encodings_fail() {
    for index in 0..5 {
        let mut value = target();
        match index {
            0 => value.original_create_operation_id = RoomOperationId::from_bytes([0; 32]),
            1 => value.message.room_id = RoomId::from_bytes([0; 32]),
            2 => value.message.channel_id = RoomChannelId::from_bytes([0; 32]),
            3 => value.message.author_account_id = AccountId::from_bytes([0; 32]),
            _ => value.message.nonce = [0; 32],
        }
        assert!(encode_canonical_body(&value).is_err());
    }
    let raw = vector("tombstone.body");
    for offset in [0, 1] {
        let mut bad = raw.clone();
        bad[offset] = 2;
        assert!(decode_canonical_body::<ChannelMessageTombstone>(&bad).is_err());
    }
    let mut bad = raw.clone();
    bad.splice(0..1, [0x81, 0]);
    assert!(decode_canonical_body::<ChannelMessageTombstone>(&bad).is_err());
    let mut bad = raw.clone();
    bad.push(0);
    assert!(decode_canonical_body::<ChannelMessageTombstone>(&bad).is_err());
    for end in 0..raw.len() {
        assert!(decode_canonical_body::<ChannelMessageTombstone>(&raw[..end]).is_err());
    }
}
