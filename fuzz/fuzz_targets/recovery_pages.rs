#![no_main]
mod bounded;
use hub_core::{
    control::PairingBody,
    friend_recovery::{
        FriendRecoveryFrame, RecoveryReadPage, RecoveryReadRequest, RecoveryReadSnapshot,
        RecoveryReadUnsigned,
    },
    recovery::{
        RecoveryAncestryHeader, RecoveryAncestryPage, RecoveryAncestryRequest,
        RecoveryAncestryRequestBody, RecoveryClaimHeader, RecoveryClaimHeaderBody,
        RecoveryClaimPage, RecoveryClaimPageBody,
    },
    restore_locator::{
        RecoveryHolderHint, RestoreLocatorBody, RestoreRendezvousGrant,
        SignedRestoreRendezvousGrant,
    },
};
libfuzzer_sys::fuzz_target!(|data: &[u8]| bounded::input(data, |bytes| {
    bounded::body::<PairingBody>(bytes);
    bounded::body::<RecoveryClaimHeaderBody>(bytes);
    bounded::body::<RecoveryClaimHeader>(bytes);
    bounded::body::<RecoveryClaimPageBody>(bytes);
    bounded::body::<RecoveryClaimPage>(bytes);
    bounded::body::<RecoveryAncestryRequestBody>(bytes);
    bounded::body::<RecoveryAncestryRequest>(bytes);
    bounded::body::<RecoveryAncestryHeader>(bytes);
    bounded::body::<RecoveryAncestryPage>(bytes);
    bounded::body::<RecoveryReadUnsigned>(bytes);
    bounded::body::<RecoveryReadRequest>(bytes);
    bounded::body::<RecoveryReadSnapshot>(bytes);
    bounded::body::<RecoveryReadPage>(bytes);
    bounded::body::<FriendRecoveryFrame>(bytes);
    if let Ok(decoded) = FriendRecoveryFrame::decode_with_payload_status(bytes) {
        assert_eq!(
            hub_core::codec::encode_canonical_body(&decoded.frame).unwrap(),
            bytes
        );
        if let Some(reply) = decoded.unsupported_reply().unwrap() {
            assert!(!decoded.frame.kind.is_reply());
            assert_eq!(reply.request_id, decoded.frame.request_id);
            assert_eq!(
                reply.kind,
                hub_core::friend_recovery::FriendRecoveryKind::OUTCOME
            );
        }
    }
    bounded::body::<RecoveryHolderHint>(bytes);
    bounded::body::<RestoreLocatorBody>(bytes);
    bounded::body::<RestoreRendezvousGrant>(bytes);
    bounded::body::<SignedRestoreRendezvousGrant>(bytes);
}));
