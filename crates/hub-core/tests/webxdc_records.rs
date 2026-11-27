//! Yapps formats beside the instance metadata: the mode, the carried-state references and the
//! update pace. Frozen at the tag.

use hub_core::{
    ids::{ContentId, RoomOperationId},
    webxdc_records::{APP_CARRY_MAX_BYTES, APP_UPDATE_PACE, AppCarry, AppCarryRef, AppMode},
};

#[test]
fn only_the_shared_mode_is_supported_and_every_value_round_trips() {
    assert_eq!(AppMode::default(), AppMode::SHARED);
    for code in [0_u8, 1, 2, 200] {
        let mode = AppMode::from_code(code);
        assert_eq!(postcard::to_allocvec(&mode).unwrap(), vec![code]);
        assert_eq!(postcard::from_bytes::<AppMode>(&[code]).unwrap(), mode);
        assert_eq!(mode.is_supported(), code == 0);
    }
}

#[test]
fn carry_references_are_bounded_and_name_a_blob() {
    let carry = AppCarry {
        message: RoomOperationId::from_bytes([1; 32]),
        hash: [2; 32],
        size: APP_CARRY_MAX_BYTES,
    };
    assert!(carry.validate_shape().is_ok());
    assert!(
        AppCarry {
            size: APP_CARRY_MAX_BYTES + 1,
            ..carry
        }
        .validate_shape()
        .is_err()
    );
    assert!(AppCarry { size: 0, ..carry }.validate_shape().is_err());
    assert!(
        AppCarry {
            hash: [0; 32],
            ..carry
        }
        .validate_shape()
        .is_err()
    );
    let reference = AppCarryRef {
        content_id: ContentId::from_bytes([1; 32]),
        hash: [2; 32],
        size: 10,
    };
    assert!(reference.validate_shape().is_ok());
    assert!(
        AppCarryRef {
            content_id: ContentId::from_bytes([0; 32]),
            ..reference
        }
        .validate_shape()
        .is_err()
    );
}

#[test]
fn the_update_pace_is_a_burst_then_one_a_second() {
    let pace = APP_UPDATE_PACE;
    assert_eq!((pace.burst, pace.spacing_ms), (60, 1_000));
    let burst: Vec<u64> = vec![1_000; 60];
    assert!(pace.paced(1_000, &burst));
    assert!(!pace.paced(61_000, &burst));
    assert_eq!(pace.free_at(&burst), Some(61_000));
    assert_eq!(pace.free_at(&burst[..59]), None);
}
