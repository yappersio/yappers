#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::codec::{decode_canonical_body, encode_canonical_body};

fn hint(byte: u8) -> SpaceRecoveryHint {
    SpaceRecoveryHint {
        account_id: AccountId::from_bytes([byte; 32]),
        endpoint_id: IrohEndpointId::from_bytes([byte; 32]),
        relay_url: Some(BoundedString::new("x".repeat(SPACE_RECOVERY_RELAY_URL_BYTES)).unwrap()),
        direct_addresses: BoundedVec::new(vec![
            DirectRouteAddress::Ipv6 {
                octets: [byte; 16],
                port: u16::MAX,
            };
            SPACE_RECOVERY_DIRECT_ADDRESSES
        ])
        .unwrap(),
    }
}

fn entry(room: u8, incarnation: u8) -> SpaceRecoveryEntry {
    SpaceRecoveryEntry {
        room_id: RoomId::from_bytes([room; 32]),
        membership_operation_id: RoomOperationId::from_bytes([incarnation; 32]),
        kind: SpaceKind::GROUP,
        joined_at_ms: u64::MAX,
        hints: BoundedVec::new(
            (0..SPACE_DIRECTORY_BOOTSTRAP_HINTS as u8)
                .map(|index| hint(index + 1))
                .collect(),
        )
        .unwrap(),
    }
}

/// The largest hint and entry encode within their stated bounds, and a directory as full as
/// the account's own Space directory round-trips.
#[test]
fn the_largest_directory_fits_its_bound_and_round_trips() {
    let hint = hint(9);
    assert!(postcard::to_allocvec(&hint).unwrap().len() <= SPACE_RECOVERY_HINT_BYTES);
    let largest = entry(1, 1);
    assert!(postcard::to_allocvec(&largest).unwrap().len() <= SPACE_RECOVERY_ENTRY_BYTES);
    let full = SpaceRecoveryDirectory::from_entries(
        (0..SPACE_DIRECTORY_ROOMS)
            .map(|index| {
                let mut entry = largest.clone();
                let mut room = [0; 32];
                room[..2].copy_from_slice(&(index as u16).to_be_bytes());
                entry.room_id = RoomId::from_bytes(room);
                entry
            })
            .collect(),
    )
    .unwrap();
    let bytes = encode_canonical_body(&full).unwrap();
    assert!(bytes.len() <= SPACE_RECOVERY_DIRECTORY_BYTES);
    assert_eq!(
        decode_canonical_body::<SpaceRecoveryDirectory>(&bytes).unwrap(),
        full
    );
}

/// Entries are sorted and deduplicated on construction; a peer's unsorted or repeated list, or
/// one naming an account twice in a hint list, does not decode.
#[test]
fn entries_are_canonical_and_hints_name_each_account_once() {
    let directory =
        SpaceRecoveryDirectory::from_entries(vec![entry(2, 1), entry(1, 1), entry(2, 1)]).unwrap();
    assert_eq!(directory.entries.len(), 2);
    assert_eq!(
        directory.entries.as_slice()[0].room_id,
        RoomId::from_bytes([1; 32])
    );

    let mut unsorted = directory.clone();
    unsorted.entries = BoundedVec::new(vec![entry(2, 1), entry(1, 1)]).unwrap();
    assert!(encode_canonical_body(&unsorted).is_err());

    let mut repeated = directory;
    let mut twice = entry(3, 3);
    twice.hints = BoundedVec::new(vec![hint(4), hint(4)]).unwrap();
    repeated.entries = BoundedVec::new(vec![twice]).unwrap();
    assert!(encode_canonical_body(&repeated).is_err());
}
