use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    ids::{CiphertextBlobHash, RoomOperationId},
    limits::{
        CHANNEL_APP_BUNDLE_MAX_BYTES, ROOM_CHANNEL_APP_SET_ACTION_BYTES, ROOM_CHANNEL_NAME_BYTES,
    },
    room_app_controls::{
        AppMode, CHANNEL_APP_SET_KIND_CODE, ROOM_CHANNEL_APP_SET_EXTENSION_BYTES,
        RoomChannelAppSetAction,
    },
    room_channel::RoomChannelName,
    room_scoped_control::{RoomScopedControlAction, RoomScopedControlKind},
    webxdc_records::AppCarry,
    wire::WireVersion,
};

fn app(size: u64) -> RoomChannelAppSetAction {
    RoomChannelAppSetAction {
        version: WireVersion::new(),
        bundle: CiphertextBlobHash::from_bytes([1; 32]),
        size,
        state_epoch: 2,
        mode: AppMode::SHARED,
        name: RoomChannelName::new("App".to_owned()).unwrap(),
        icon_hash: None,
        ext: Default::default(),
    }
}

#[test]
fn channel_app_set_kind_code_and_body_have_exact_golden_bytes() {
    assert_eq!(CHANNEL_APP_SET_KIND_CODE, 63);
    assert_eq!(
        RoomScopedControlKind::from_code(63).unwrap(),
        RoomScopedControlKind::CHANNEL_APP_SET
    );
    let mut expected = vec![1];
    expected.extend([1; 32]);
    expected.extend([0xe8, 0x07]);
    expected.extend([2]);
    expected.push(0);
    expected.push(3);
    expected.extend(b"App");
    expected.push(0);
    assert_eq!(encode_canonical_body(&app(1_000)).unwrap(), expected);
    assert_eq!(
        decode_canonical_body::<RoomChannelAppSetAction>(&expected).unwrap(),
        app(1_000)
    );
    let mut icon = app(1);
    icon.icon_hash = Some(CiphertextBlobHash::from_bytes([2; 32]));
    let encoded = encode_canonical_body(&icon).unwrap();
    assert_eq!(
        decode_canonical_body::<RoomChannelAppSetAction>(&encoded).unwrap(),
        icon
    );
    let control = RoomScopedControlAction::channel_app_set(&app(1_000)).unwrap();
    assert_eq!(control.kind, RoomScopedControlKind::CHANNEL_APP_SET);
    assert_eq!(
        control.decode().unwrap(),
        hub_core::room_scoped_control::DecodedRoomScopedControlAction::ChannelAppSet(app(1_000))
    );
}

/// The forward rule: every mode value decodes and keeps the pin valid; only the shared mode is
/// one this build runs. A later mode (ledger, host) is a new value, never an unknown pin.
#[test]
fn every_mode_value_decodes_and_only_shared_is_supported() {
    for code in [0_u8, 1, 2, 0xa0, 0xff] {
        let mut pin = app(1_000);
        pin.mode = AppMode::from_code(code);
        let encoded = encode_canonical_body(&pin).unwrap();
        assert_eq!(
            encoded[1 + 32 + 2 + 1],
            code,
            "the mode byte follows the epoch"
        );
        let decoded = decode_canonical_body::<RoomChannelAppSetAction>(&encoded).unwrap();
        assert_eq!(decoded, pin);
        assert_eq!(decoded.mode.is_supported(), code == 0);
    }
}

/// The extension region is part of the body's max: a maximal pin plus an
/// even (ignorable) ext field is accepted and round-trips, so a later build
/// can add display-only fields within the declared 256-byte region.
#[test]
fn a_maximal_pin_keeps_its_full_extension_region() {
    fn push_varint(mut value: usize, out: &mut Vec<u8>) {
        loop {
            let byte = (value & 0x7f) as u8;
            value >>= 7;
            if value == 0 {
                out.push(byte);
                return;
            }
            out.push(byte | 0x80);
        }
    }
    fn ext_region(
        field: u16,
        value_len: usize,
    ) -> hub_core::room_app_controls::RoomChannelAppSetExt {
        let mut content = Vec::new();
        push_varint(usize::from(field), &mut content);
        push_varint(value_len, &mut content);
        content.resize(content.len() + value_len, 0x5a);
        let mut framed = Vec::new();
        push_varint(content.len(), &mut framed);
        framed.extend_from_slice(&content);
        postcard::from_bytes(&framed).unwrap()
    }
    let mut pin = app(1);
    pin.size = CHANNEL_APP_BUNDLE_MAX_BYTES;
    pin.state_epoch = u32::MAX;
    pin.name = RoomChannelName::new("n".repeat(ROOM_CHANNEL_NAME_BYTES)).unwrap();
    pin.icon_hash = Some(CiphertextBlobHash::from_bytes([2; 32]));
    // Field 6 is unknown to this build (2 is the bundle message, 4 the carry).
    pin.ext = ext_region(6, 8);
    pin.ext.bundle_message = Some(RoomOperationId::from_bytes([3; 32]));
    let encoded = encode_canonical_body(&pin).unwrap();
    assert!(
        encoded.len() > ROOM_CHANNEL_APP_SET_ACTION_BYTES,
        "the ext region pushes past the core-only max"
    );
    let decoded = decode_canonical_body::<RoomChannelAppSetAction>(&encoded).unwrap();
    assert_eq!(decoded, pin);
    assert_eq!(encode_canonical_body(&decoded).unwrap(), encoded);
}

#[test]
fn channel_app_set_rejects_empty_oversized_and_malformed_pins() {
    for size in [0, CHANNEL_APP_BUNDLE_MAX_BYTES + 1, u64::MAX] {
        assert!(encode_canonical_body(&app(size)).is_err());
    }
    assert!(encode_canonical_body(&app(CHANNEL_APP_BUNDLE_MAX_BYTES)).is_ok());
    let mut zero_bundle = app(1);
    zero_bundle.bundle = CiphertextBlobHash::from_bytes([0; 32]);
    assert!(encode_canonical_body(&zero_bundle).is_err());
    let mut zero_icon = app(1);
    zero_icon.icon_hash = Some(CiphertextBlobHash::from_bytes([0; 32]));
    assert!(encode_canonical_body(&zero_icon).is_err());
    let mut blank = app(1);
    blank.name = RoomChannelName::new(String::new()).unwrap();
    assert!(encode_canonical_body(&blank).is_err());
    let encoded = encode_canonical_body(&app(1)).unwrap();
    let mut overbound = encoded.clone();
    overbound[0] = 2;
    assert!(decode_canonical_body::<RoomChannelAppSetAction>(&overbound).is_err());
}

/// Webxdc S6r2: the pin names its bundle message in even ext field 2: the
/// exact region bytes, a round trip, a zero id refused, and an odd (critical)
/// field this build does not know making the whole pin unknown.
#[test]
fn the_pin_names_its_bundle_message_in_an_even_ext_field() {
    let mut pin = app(1_000);
    pin.ext.bundle_message = Some(RoomOperationId::from_bytes([3; 32]));
    let encoded = encode_canonical_body(&pin).unwrap();
    let plain = encode_canonical_body(&app(1_000)).unwrap();
    let mut region = vec![34, 2, 32];
    region.extend([3; 32]);
    // An empty region is written as nothing; the field's region follows the core.
    assert_eq!(encoded[..plain.len()], plain[..]);
    assert_eq!(encoded[plain.len()..], region[..]);
    assert_eq!(
        decode_canonical_body::<RoomChannelAppSetAction>(&encoded).unwrap(),
        pin
    );

    let mut zero = app(1_000);
    zero.ext.bundle_message = Some(RoomOperationId::from_bytes([0; 32]));
    assert!(encode_canonical_body(&zero).is_err());

    let mut critical = encoded.clone();
    let at = plain.len() + 1;
    critical[at] = 3;
    assert!(matches!(
        decode_canonical_body::<RoomChannelAppSetAction>(&critical),
        Err(CanonicalWireError::Unknown(_))
    ));
}

fn full_pin() -> RoomChannelAppSetAction {
    let mut pin = app(1_000);
    pin.ext.bundle_message = Some(RoomOperationId::from_bytes([3; 32]));
    pin.ext.carry = Some(AppCarry {
        message: RoomOperationId::from_bytes([4; 32]),
        hash: [5; 32],
        size: 300,
    });
    pin
}

/// The golden bytes of a pin with every extension field, in field order: bundle message (2),
/// carry (4).
#[test]
fn a_pin_with_every_ext_field_has_exact_golden_bytes() {
    let pin = full_pin();
    let mut expected = vec![1];
    expected.extend([1; 32]);
    expected.extend([0xe8, 0x07]);
    expected.push(2);
    expected.push(0); // mode: shared
    expected.push(3);
    expected.extend(b"App");
    expected.push(0);
    let mut entries = vec![2, 32];
    entries.extend([3; 32]);
    entries.extend([4, 32 + 32 + 2]);
    entries.extend([4; 32]);
    entries.extend([5; 32]);
    entries.extend([0xac, 0x02]); // 300
    expected.push(entries.len() as u8);
    expected.extend(entries);
    let encoded = encode_canonical_body(&pin).unwrap();
    assert_eq!(encoded, expected);
    assert_eq!(
        decode_canonical_body::<RoomChannelAppSetAction>(&encoded).unwrap(),
        pin
    );
    assert!(
        encoded.len() <= ROOM_CHANNEL_APP_SET_ACTION_BYTES + ROOM_CHANNEL_APP_SET_EXTENSION_BYTES
    );
}

#[test]
fn a_carry_is_bounded_and_names_a_message() {
    let carry = |message: u8, size: u64| {
        let mut pin = full_pin();
        pin.ext.carry = Some(AppCarry {
            message: RoomOperationId::from_bytes([message; 32]),
            hash: [5; 32],
            size,
        });
        pin
    };
    assert!(
        encode_canonical_body(&carry(4, hub_core::webxdc_records::APP_CARRY_MAX_BYTES)).is_ok()
    );
    assert!(
        encode_canonical_body(&carry(4, hub_core::webxdc_records::APP_CARRY_MAX_BYTES + 1))
            .is_err()
    );
    assert!(encode_canonical_body(&carry(4, 0)).is_err());
    assert!(encode_canonical_body(&carry(0, 1)).is_err());
}
