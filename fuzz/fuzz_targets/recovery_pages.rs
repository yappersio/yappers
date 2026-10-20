#![no_main]
mod bounded;
use hub_core::{
    control::PairingBody,
    mailbox_recovery::{
        RecoveryReadPage, RecoveryReadRequest, RecoveryReadSnapshot, RecoveryReadUnsigned,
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
    bounded::body::<RecoveryHolderHint>(bytes);
    bounded::body::<RestoreLocatorBody>(bytes);
    bounded::body::<RestoreRendezvousGrant>(bytes);
    bounded::body::<SignedRestoreRendezvousGrant>(bytes);
}));
