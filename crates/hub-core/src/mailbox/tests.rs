//! Wire-size, transcript and future-field vectors for the unwired mailbox family.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use super::copy::Copy;
use super::copy::CopyHeader;
use super::copy::Inner;
use super::copy::SizeClass;
use super::copy::Wake;
use super::ids::*;
use super::*;
use crate::codec::CanonicalBytes;
use crate::{
    bounded::BoundedBytes,
    codec::{
        CanonicalBody, CanonicalWireError, ExtensionRegion, OpaqueExtensions, UnknownPart,
        decode_canonical_body, encode_canonical_body,
    },
};

fn extension(cap: usize) -> OpaqueExtensions {
    // One even field: one-byte region length, field and value-length prefixes.
    postcard::from_bytes(
        &[
            vec![(cap - 1) as u8, 2, (cap - 3) as u8],
            vec![0x55; cap - 3],
        ]
        .concat(),
    )
    .unwrap()
}
fn header() -> CopyHeader {
    CopyHeader {
        copy_id: CopyId::from_bytes([1; 32]),
        grant_id: GrantId::from_bytes([2; 16]),
        epoch: u32::MAX,
        not_after: u64::MAX,
        wake: Wake::NONE,
        size_class: SizeClass::KIB_272,
        ext: extension(64),
    }
}

#[test]
fn every_defined_body_reserves_its_exact_structural_maximum() {
    let future_key_region = extension(35);
    assert_eq!(future_key_region.unknown.iter().next().unwrap().1.len(), 32);
    let future_key_bytes = future_key_region.encoded_len();
    macro_rules! sizes { ($($ty:ty),* $(,)?) => {$({
        assert_eq!(<$ty>::STRUCTURAL_MAX_BYTES, <$ty>::MAX_BODY_BYTES,
            "{}", <$ty>::BODY_NAME);
        assert!(<$ty>::MAX_EXTENSION_BYTES >= future_key_bytes,
            "{} must admit a complete future key/hash field", <$ty>::BODY_NAME);
    })*}; }
    sizes!(
        copy::CopyHeader,
        copy::Copy,
        copy::Inner,
        inbox::PendingEntry,
        inbox::AckEntry,
        inbox::GrantResult,
        requests::RecordReadProof,
        ticket::StoreTicket,
        ticket::ContactTicket,
        ticket::DeviceCertificate,
        service::Descriptor,
        service::CatalogEntry,
        service::StoreIntroduction,
        authority::AuthorityRoute,
        authority::AuthorityLocator,
        authority::OfflineAuthority,
        authority::AccountAuthorityStart,
        request::RequestEntry,
        request::RequestBootstrap,
        request::FriendDiscovery,
        request::MailboxDiscovery,
        request::RequestMailbox,
        request::RequestPlain,
        request::TicketExchange,
        request::Control,
        receipt::ReceiptEntry,
        receipt::DeviceReceipt,
        work::WorkOffer,
        work::WorkProof,
        work::Admission,
        provisioning::Plan,
        provisioning::AllocationCertificate,
        provisioning::ActivationRule,
        provisioning::RosterSlot,
        provisioning::RootSlotRoster,
        provisioning::SignupRequest,
        grants::Grant,
        grants::AuthorityReadGrant,
        grants::GrantUpdate,
        grants::StoreGrantState,
        records::RecordHead,
        records::RecoveryContactSummary,
        records::RetiredContact,
        records::RecoveryMetadata,
        records::RecoveryStart,
        records::RequestPolicy,
        sync_types::RetainedSecret,
        sync_types::ReceivedTicket,
        sync_types::MailboxStatePage,
        bootstrap::PairingSlotTarget,
        bootstrap::SlotProposal,
        bootstrap::SlotProposalBatch,
        bootstrap::MailboxBootstrapSeed,
        bootstrap::PairingBootstrapAccountRoute,
        ops::MailboxFrame,
    );
    // Governance pages have a hard aggregate cap, not 512 individually full operations.
    const {
        assert!(
            authority::GovernancePage::STRUCTURAL_MAX_BYTES
                > authority::GovernancePage::MAX_BODY_BYTES
        );
        assert!(
            sync_types::MailboxSyncState::STRUCTURAL_MAX_BYTES
                > sync_types::MailboxSyncState::MAX_BODY_BYTES
        );
        assert!(sync_types::MailboxSyncState::MAX_BODY_BYTES == 64 * 1024 * 1024);
    }
    assert!(authority::GovernancePage::MAX_EXTENSION_BYTES >= future_key_bytes);
    assert!(sync_types::MailboxSyncState::MAX_EXTENSION_BYTES >= future_key_bytes);
}

#[test]
fn largest_copy_and_full_frozen_inner_fit_the_single_frame_class() {
    let copy = Copy {
        header: CanonicalBytes::from_value(&header()).unwrap(),
        enc: [9; 32],
        ciphertext: BoundedBytes::new(vec![1; 278528]).unwrap(),
        ext: extension(64),
    };
    let body = encode_canonical_body(&copy).unwrap();
    assert!(body.len() <= 278762);
    assert_eq!(
        CopyHeader::STRUCTURAL_MAX_BYTES + 2 + 32 + 3 + 278528 + 64,
        278762
    );
    assert_eq!(278861 + 86 + 16, 278963);
    const {
        assert!(278963 < crate::limits::ABSOLUTE_FRAME_BODY_BYTES);
    }
    assert_eq!(Inner::STRUCTURAL_MAX_BYTES + 4 + 16, 271661);
    const {
        assert!(Inner::STRUCTURAL_MAX_BYTES + 4 + 16 < 278528);
    }
    assert_eq!(request::RequestPlain::MAX_BODY_BYTES + 4 + 16, 3692);
}

#[test]
fn unknown_even_fields_survive_nested_rewrite_and_signature_omission() {
    let original = header();
    let bytes = encode_canonical_body(&original).unwrap();
    let mut read = decode_canonical_body::<CopyHeader>(&bytes).unwrap();
    read.epoch -= 1;
    let reread =
        decode_canonical_body::<CopyHeader>(&encode_canonical_body(&read).unwrap()).unwrap();
    assert_eq!(reread.ext, original.ext);
    let nested = CanonicalBytes::<CopyHeader, 133>::from_value(&reread).unwrap();
    assert_eq!(nested.decode().unwrap().ext, original.ext);
    let certificate = ticket::DeviceCertificate {
        device_id: crate::ids::DeviceId::from_bytes([1; 32]),
        device_generation: 1,
        signing_key: [2; 32],
        encryption_key: [3; 32],
        pending: false,
        authorization_id: [4; 32],
        root_signature: crate::wire::Ed25519Signature::from_bytes([5; 64]),
        ext: extension(64),
    };
    let unsigned = certificate.unsigned_bytes().unwrap();
    let signed = encode_canonical_body(&certificate).unwrap();
    assert_eq!(signed.len(), unsigned.len() + 64);
    assert_eq!(
        unsigned.get(unsigned.len() - 64..),
        signed.get(signed.len() - 64..)
    );
}

#[test]
fn critical_fields_unknown_kinds_and_noncanonical_regions_are_distinct() {
    let mut bytes = encode_canonical_body(&header()).unwrap();
    let field = bytes.len() - 63;
    bytes[field] = 3;
    assert!(matches!(
        decode_canonical_body::<CopyHeader>(&bytes),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
    ));
    let mut empty = header();
    empty.ext = OpaqueExtensions::empty();
    let mut bytes = encode_canonical_body(&empty).unwrap();
    bytes.push(0);
    assert!(matches!(
        decode_canonical_body::<CopyHeader>(&bytes),
        Err(CanonicalWireError::NonCanonical)
    ));
    let mut future = empty;
    future.wake = Wake::from_code(256).unwrap();
    let mut bytes = postcard::to_allocvec(&future).unwrap();
    bytes.pop();
    assert!(matches!(
        decode_canonical_body::<CopyHeader>(&bytes),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(256)))
    ));
}

#[test]
fn transcript_is_unambiguous_and_uses_big_endian_lengths() {
    assert_eq!(
        transcript::transcript("x", &[b"ab", b"c"]).unwrap(),
        vec![0, 1, b'x', 0, 2, 0, 0, 0, 2, b'a', b'b', 0, 0, 0, 1, b'c']
    );
    assert_ne!(
        transcript::transcript("x", &[b"ab", b"c"]).unwrap(),
        transcript::transcript("x", &[b"a", b"bc"]).unwrap()
    );
    assert!(transcript::transcript("é", &[]).is_err());
    assert_eq!(
        postcard::to_allocvec(&Wake::from_code(256).unwrap()).unwrap(),
        vec![128, 2]
    );
}

#[test]
fn registered_maximum_copy_round_trips_through_the_actual_shared_frame() {
    let value = requests::Put {
        copy: CanonicalBytes::from_value(&Copy {
            header: CanonicalBytes::from_value(&header()).unwrap(),
            enc: [9; 32],
            ciphertext: BoundedBytes::new(vec![1; 278528]).unwrap(),
            ext: extension(64),
        })
        .unwrap(),
        signature: crate::wire::Ed25519Signature::from_bytes([1; 64]),
        ext: extension(32),
    };
    let frame = ops::MailboxFrame {
        kind: ops::FrameKind::PUT,
        request_id: [1; 16],
        payload: BoundedBytes::new(encode_canonical_body(&value).unwrap()).unwrap(),
        ext: extension(64),
    };
    let encoded = crate::codec::encode_wire_frame(&frame).unwrap();
    let decoded: ops::MailboxFrame = crate::codec::decode_wire_frame(&encoded).unwrap();
    assert_eq!(ops::MESSAGE_CODE, 0x002b);
    assert_eq!(
        crate::frame::FrameHeader::decode(&encoded)
            .unwrap()
            .message_type(),
        crate::message::MessageType::MailboxFrame
    );
    assert_eq!(crate::codec::encode_wire_frame(&decoded).unwrap(), encoded);
    assert!(encoded.len() <= 278963);
}
