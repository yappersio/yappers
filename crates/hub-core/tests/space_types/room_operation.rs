use hub_core::{
    ids::RoomOperationId,
    room_operation::{RoomAuthorityReference, RoomOperationKind, RoomOperationShapeError},
};

const GOVERNANCE_HEAD: Option<RoomOperationId> = Some(RoomOperationId::from_bytes([9; 32]));
const ZERO_HEAD: Option<RoomOperationId> = Some(RoomOperationId::from_bytes([0; 32]));

#[test]
fn authority_reference_fails_closed() {
    for (epoch, governance_operation_id) in [(0, GOVERNANCE_HEAD), (2, None), (2, ZERO_HEAD)] {
        let reference = RoomAuthorityReference {
            epoch,
            governance_operation_id,
        };
        assert_eq!(
            reference.validate_shape(),
            Err(RoomOperationShapeError::InvalidAuthorityReference)
        );
    }
    for (epoch, governance_operation_id) in [(0, None), (2, GOVERNANCE_HEAD)] {
        let reference = RoomAuthorityReference {
            epoch,
            governance_operation_id,
        };
        assert!(reference.validate_shape().is_ok());
    }
}

/// P-FORWARD-COMPAT D3: the registry is open. Any code decodes, and only the
/// eight assigned ones are known; a consumer refuses an operation of a kind
/// this build does not know.
#[test]
fn operation_kind_registry_is_open_with_eight_known_codes() {
    assert_eq!(RoomOperationKind::GOVERNANCE.code(), 1);
    assert_eq!(RoomOperationKind::CHANNEL.code(), 2);
    assert_eq!(RoomOperationKind::MESSAGE.code(), 3);
    assert_eq!(RoomOperationKind::MODERATION.code(), 4);
    assert_eq!(RoomOperationKind::METADATA.code(), 5);
    assert_eq!(RoomOperationKind::CORE_CONTROL.code(), 6);
    assert_eq!(RoomOperationKind::WRITER_LANE_CONTROL.code(), 7);
    assert_eq!(RoomOperationKind::GENERATION_CHECKPOINT.code(), 8);
    for code in 1..=8_u8 {
        assert!(
            postcard::from_bytes::<RoomOperationKind>(&[code])
                .unwrap()
                .is_known()
        );
    }
    for code in [0_u8, 9, 127] {
        let kind = postcard::from_bytes::<RoomOperationKind>(&[code]).unwrap();
        assert!(!kind.is_known());
        assert_eq!(kind.code(), u16::from(code));
        assert_eq!(postcard::to_allocvec(&kind).unwrap(), [code]);
    }
}
