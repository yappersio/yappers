use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    ids::CiphertextBlobHash,
    limits::CHANNEL_APP_BUNDLE_MAX_BYTES,
    room_app_controls::{
        CHANNEL_APP_SET_KIND_CODE, RoomChannelAppLedgerFlags, RoomChannelAppSetAction,
    },
    room_channel::RoomChannelName,
    room_scoped_control::{RoomScopedControlAction, RoomScopedControlKind},
    wire::WireVersion,
};

fn app(size: u64) -> RoomChannelAppSetAction {
    RoomChannelAppSetAction {
        version: WireVersion::new(),
        bundle: CiphertextBlobHash::from_bytes([1; 32]),
        size,
        state_epoch: 2,
        ledger: RoomChannelAppLedgerFlags::OFF,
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

/// The ledger byte is open: a value this build does not know decodes and
/// re-encodes unchanged rather than refusing the pin.
#[test]
fn an_unknown_ledger_flag_value_is_kept() {
    let mut future = app(1);
    future.ledger = RoomChannelAppLedgerFlags::from_bits(0b1010_0000);
    assert!(!future.ledger.is_ledger());
    let encoded = encode_canonical_body(&future).unwrap();
    let decoded = decode_canonical_body::<RoomChannelAppSetAction>(&encoded).unwrap();
    assert_eq!(decoded, future);
    assert_eq!(decoded.ledger.bits(), 0b1010_0000);
    let mut ledger = app(1);
    ledger.ledger = RoomChannelAppLedgerFlags::LEDGER;
    assert!(ledger.ledger.is_ledger());
    let encoded = encode_canonical_body(&ledger).unwrap();
    assert_eq!(
        decode_canonical_body::<RoomChannelAppSetAction>(&encoded).unwrap(),
        ledger
    );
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
