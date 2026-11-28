use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    dm_poke::{DmPokeNotice, DmPokeUnsigned},
    ids::{AccountId, DeviceId},
    message::MessageType,
    wire::WireVersion,
};

#[test]
fn poke_registry_and_core_empty_extension_golden_are_pinned() {
    assert_eq!(MessageType::DmPoke.code(), 0x0031);
    assert_eq!(MessageType::from_code(0x0031), Some(MessageType::DmPoke));
    let unsigned = DmPokeUnsigned {
        version: WireVersion::new(),
        from_account: AccountId::from_bytes([1; 32]),
        to_account: AccountId::from_bytes([2; 32]),
        from_device: DeviceId::from_bytes([3; 32]),
        device_generation: 1,
        sequence: 7,
        // 86_400_000 is 0x80 0xb8 0x99 0x29 as a postcard varint.
        at_ms: 86_400_000,
        ext: Default::default(),
    };
    let mut expected = vec![1];
    expected.extend([1; 32]);
    expected.extend([2; 32]);
    expected.extend([3; 32]);
    expected.extend([1, 7, 0x80, 0xb8, 0x99, 0x29]);
    assert_eq!(encode_canonical_body(&unsigned).unwrap(), expected);
    let notice = DmPokeNotice {
        connection_proof: [4; 32],
        unsigned,
    };
    let mut golden = vec![4; 32];
    golden.extend(expected);
    assert_eq!(encode_canonical_body(&notice).unwrap(), golden);
    assert_eq!(
        decode_canonical_body::<DmPokeNotice>(&golden).unwrap(),
        notice
    );
    let mut missing_proof = notice.clone();
    missing_proof.connection_proof = [0; 32];
    assert!(encode_canonical_body(&missing_proof).is_err());
    let mut zero_time = notice.clone();
    zero_time.unsigned.at_ms = 0;
    assert!(encode_canonical_body(&zero_time).is_err());
    let mut malformed = golden;
    malformed.push(0);
    assert!(decode_canonical_body::<DmPokeNotice>(&malformed).is_err());
}
