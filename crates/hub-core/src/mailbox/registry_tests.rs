//! Registry assignments and retired-code refusal vectors.
#![allow(clippy::unwrap_used)]

use super::{
    bootstrap::SlotProposalPurpose,
    copy::{InnerKind, SizeClass, Wake},
    request::{ControlKind, RequestCopyKind},
    work::{AdmissionKind, WorkPurpose},
};
use crate::{
    device_sync::{DeviceSyncCarrierKind as DeviceSyncControlKind, DeviceSyncRecordKind},
    governance::GovernanceActionKind,
};

macro_rules! vector {
    ($registry:ty, $($constant:ident => $code:literal),+ $(,)?) => {{
        $(
            let value = <$registry>::$constant;
            assert!(value.is_known());
            assert_eq!(value.code(), $code);
            let bytes = postcard::to_allocvec(&value).unwrap();
            assert_eq!(bytes, postcard::to_allocvec(&($code as u16)).unwrap());
            assert_eq!(postcard::from_bytes::<$registry>(&bytes).unwrap(), value);
        )+
        let future = <$registry>::from_code(256).unwrap();
        assert!(!future.is_known());
        assert_eq!(postcard::to_allocvec(&future).unwrap(), [128, 2]);
        assert_eq!(postcard::from_bytes::<$registry>(&[128, 2]).unwrap(), future);
    }};
}

#[test]
fn mailbox_registry_wire_codes_and_future_varints_are_stable() {
    vector!(Wake, MESSAGE => 1, CALL => 2, NONE => 3);
    vector!(SizeClass, KIB_1 => 0, KIB_4 => 1, KIB_16 => 2, KIB_64 => 3, KIB_256 => 4, KIB_272 => 5);
    vector!(InnerKind, PACKET => 0, RECEIPT => 1, OWN_HISTORY => 2, TICKET_EXCHANGE => 3);
    vector!(WorkPurpose, REQUEST => 0, SIGNUP => 1);
    vector!(AdmissionKind, INVITATION => 0, WORK => 1);
    vector!(SlotProposalPurpose, PAIRING => 0, ENROLLMENT => 1);
    vector!(ControlKind, TICKET_EXCHANGE => 0);
    vector!(RequestCopyKind, PLAIN => 0);
    vector!(super::error::ErrorCode, ACCOUNT_NOT_ALLOWED => 16, ALLOCATION_CLOSED => 17);
}

#[test]
fn account_registry_wire_codes_and_future_varints_are_stable() {
    vector!(GovernanceActionKind, AUTHORIZE => 1, REVOKE_WITH_LANES => 3, DEVICE_ACTIVATED => 4);
    vector!(DeviceSyncRecordKind, SYNC_OPEN => 1, AUTOMERGE_MESSAGE => 2, SESSION_CLOSE => 3, SESSION_ERROR => 4, MAILBOX_STATE => 5, SLOT_PROPOSALS => 6);
    vector!(DeviceSyncControlKind, OPAQUE_PAYLOAD => 1);
}

#[test]
fn persisted_slot_registry_wire_codes_and_future_varints_are_stable() {
    vector!(super::storage_types::slots::SlotState, ACTIVE => 0, DORMANT => 1, REACTIVATING => 2);
    vector!(super::storage_types::slots::AllocationState, READY => 0, REBUILDING => 1);
}
