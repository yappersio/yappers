use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    dm_typing::{DmTypingNotice, DmTypingUnsigned},
    ids::{AccountId, DeviceId},
    message::MessageType,
    wire::{Ed25519Signature, WireVersion},
};
#[test]
fn typing_registry_and_core_empty_extension_golden_are_pinned() {
    assert_eq!(MessageType::DmTyping.code(), 0x0027);
    assert_eq!(MessageType::from_code(0x0027), Some(MessageType::DmTyping));
    let unsigned = DmTypingUnsigned {
        version: WireVersion::new(),
        from_account: AccountId::from_bytes([1; 32]),
        to_account: AccountId::from_bytes([2; 32]),
        from_device: DeviceId::from_bytes([3; 32]),
        device_generation: 1,
        sequence: 7,
        active: true,
        ext: Default::default(),
    };
    let mut expected = vec![1];
    expected.extend([1; 32]);
    expected.extend([2; 32]);
    expected.extend([3; 32]);
    expected.extend([1, 7, 1]);
    assert_eq!(encode_canonical_body(&unsigned).unwrap(), expected);
    let notice = DmTypingNotice {
        connection_proof: [4; 32],
        device_signature: Ed25519Signature::from_bytes([5; 64]),
        unsigned,
    };
    let mut golden = vec![4; 32];
    golden.extend([5; 64]);
    golden.extend(expected);
    assert_eq!(encode_canonical_body(&notice).unwrap(), golden);
    assert_eq!(
        decode_canonical_body::<DmTypingNotice>(&golden).unwrap(),
        notice
    );
    let mut zero = notice.clone();
    zero.unsigned.sequence = 0;
    assert!(encode_canonical_body(&zero).is_err());
    let mut malformed = golden;
    *malformed.last_mut().unwrap() = 2;
    assert!(decode_canonical_body::<DmTypingNotice>(&malformed).is_err());
}
