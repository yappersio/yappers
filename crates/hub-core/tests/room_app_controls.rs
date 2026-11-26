use hub_core::{
    codec::{CanonicalWireError, UnknownPart, decode_canonical_body, encode_canonical_body},
    ids::{CiphertextBlobHash, RoomOperationId},
    limits::{
        CHANNEL_APP_BUNDLE_MAX_BYTES, ROOM_CHANNEL_APP_SET_ACTION_BYTES, ROOM_CHANNEL_NAME_BYTES,
    },
    room_app_controls::{
        CHANNEL_APP_SET_KIND_CODE, ROOM_CHANNEL_APP_SET_EXTENSION_BYTES, RoomChannelAppFlags,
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
        flags: RoomChannelAppFlags::OFF,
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

/// The ledger byte's reserved bits are unknown, not ignorable: a later build
/// may attach any meaning to them, so this build refuses the whole pin as an
/// unknown body instead of judging it under its own rule.
#[test]
fn an_unknown_ledger_flag_value_makes_the_pin_unknown() {
    let mut future = app(1);
    future.flags = RoomChannelAppFlags::from_bits(0b1010_0000);
    assert!(!future.flags.is_known());
    assert!(!future.flags.is_ledger());
    assert!(matches!(
        encode_canonical_body(&future),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(0b1010_0000)))
    ));
    // The same byte on the wire, reached by editing one byte of a valid pin
    // (`app(1)`'s ledger byte follows the version, bundle, size and epoch).
    let mut encoded = encode_canonical_body(&app(1_000)).unwrap();
    encoded[1 + 32 + 2 + 1] = 0b1010_0000;
    assert!(matches!(
        decode_canonical_body::<RoomChannelAppSetAction>(&encoded),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(0b1010_0000)))
    ));
    for flags in [
        RoomChannelAppFlags::OFF,
        RoomChannelAppFlags::LEDGER,
        RoomChannelAppFlags::HOST,
    ] {
        let mut pin = app(1);
        pin.flags = flags;
        pin.ext.host_key = flags.has_authority().then_some([6; 32]);
        assert!(pin.flags.is_known());
        let encoded = encode_canonical_body(&pin).unwrap();
        assert_eq!(
            decode_canonical_body::<RoomChannelAppSetAction>(&encoded).unwrap(),
            pin
        );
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
    // Field 10 is unknown to this build (2 to 8 are the bundle message, carry, host key and
    // delegates).
    pin.ext = ext_region(10, 8);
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
    pin.flags = RoomChannelAppFlags::HOST;
    pin.ext.bundle_message = Some(RoomOperationId::from_bytes([3; 32]));
    pin.ext.carry = Some(AppCarry {
        message: RoomOperationId::from_bytes([4; 32]),
        hash: [5; 32],
        size: 300,
    });
    pin.ext.host_key = Some([6; 32]);
    pin.ext.delegates = Some(
        hub_core::bounded::BoundedVec::new(vec![
            hub_core::ids::AccountId::from_bytes([7; 32]),
            hub_core::ids::AccountId::from_bytes([8; 32]),
        ])
        .unwrap(),
    );
    pin
}

/// Yapps contract 4.1: the golden bytes of a pin with every extension field, in field order:
/// bundle message (2), carry (4), host key (6), delegates (8).
#[test]
fn a_pin_with_every_ext_field_has_exact_golden_bytes() {
    let pin = full_pin();
    let mut expected = vec![1];
    expected.extend([1; 32]);
    expected.extend([0xe8, 0x07]);
    expected.push(2);
    expected.push(2); // flags: HOST
    expected.push(3);
    expected.extend(b"App");
    expected.push(0);
    let mut entries = vec![2, 32];
    entries.extend([3; 32]);
    entries.extend([4, 32 + 32 + 2]);
    entries.extend([4; 32]);
    entries.extend([5; 32]);
    entries.extend([0xac, 0x02]); // 300
    entries.extend([6, 32]);
    entries.extend([6; 32]);
    entries.extend([8, 1 + 64, 2]);
    entries.extend([7; 32]);
    entries.extend([8; 32]);
    expected.extend([0xcb, 0x01]); // 203 bytes of entries
    assert_eq!(entries.len(), 203);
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
fn a_pin_with_both_mode_flags_is_refused() {
    let mut pin = full_pin();
    pin.flags = RoomChannelAppFlags::from_bits(
        RoomChannelAppFlags::LEDGER.bits() | RoomChannelAppFlags::HOST.bits(),
    );
    assert!(pin.flags.is_known());
    assert!(!pin.flags.is_valid());
    assert!(matches!(
        encode_canonical_body(&pin),
        Err(CanonicalWireError::InvalidShape { .. })
    ));
    let mut encoded = encode_canonical_body(&full_pin()).unwrap();
    encoded[1 + 32 + 2 + 1] = 3;
    assert!(matches!(
        decode_canonical_body::<RoomChannelAppSetAction>(&encoded),
        Err(CanonicalWireError::InvalidShape { .. })
    ));
}

#[test]
fn a_host_pin_needs_a_host_key() {
    for flags in [RoomChannelAppFlags::HOST, RoomChannelAppFlags::LEDGER] {
        let mut keyless = full_pin();
        keyless.flags = flags;
        keyless.ext.host_key = None;
        assert!(encode_canonical_body(&keyless).is_err(), "{flags:?}");
        let mut zero = full_pin();
        zero.flags = flags;
        zero.ext.host_key = Some([0; 32]);
        assert!(encode_canonical_body(&zero).is_err(), "{flags:?}");
    }
    // A shared pin names no host key and no delegates.
    let mut shared = full_pin();
    shared.flags = RoomChannelAppFlags::OFF;
    assert!(encode_canonical_body(&shared).is_err());
    shared.ext.host_key = None;
    assert!(encode_canonical_body(&shared).is_err());
    shared.ext.delegates = None;
    assert!(encode_canonical_body(&shared).is_ok());
}

#[test]
fn delegates_are_distinct_and_at_most_four() {
    let account = |byte: u8| hub_core::ids::AccountId::from_bytes([byte; 32]);
    let with = |delegates: Vec<hub_core::ids::AccountId>| {
        let mut pin = full_pin();
        pin.ext.delegates = Some(hub_core::bounded::BoundedVec::new(delegates).unwrap());
        pin
    };
    assert!(
        encode_canonical_body(&with(vec![account(1), account(2), account(3), account(4)])).is_ok()
    );
    assert!(encode_canonical_body(&with(vec![account(1), account(1)])).is_err());
    assert!(encode_canonical_body(&with(vec![account(1), account(0)])).is_err());
    assert!(
        hub_core::bounded::BoundedVec::<_, 4>::new(vec![account(1); 5]).is_err(),
        "a fifth delegate does not fit the bound"
    );
    // Five on the wire are refused at decode: the list's bound is part of its type.
    let five: Result<hub_core::bounded::BoundedVec<hub_core::ids::AccountId, 4>, _> =
        postcard::from_bytes(&postcard::to_allocvec(&vec![account(1); 5]).unwrap());
    assert!(five.is_err());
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
