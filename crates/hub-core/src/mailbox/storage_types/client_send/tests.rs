//! Exact local-send maxima and nested E64 retention use the same house codec as wire bodies.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::{
    codec::{
        CanonicalBody, CanonicalWireError, OpaqueExtensions, decode_canonical_body,
        encode_canonical_body,
    },
    mailbox::{
        copy::{SizeClass, Wake},
        ids::{CopyId, GrantId, StoreId},
    },
};

fn full_ext() -> OpaqueExtensions {
    let mut ext = OpaqueExtensions::default();
    ext.unknown.push(2, vec![7; 61]);
    ext
}
fn full_destination_ext() -> SendDestinationExtensions {
    let mut ext = SendDestinationExtensions::default();
    ext.unknown.push(8, vec![7; 61]);
    ext
}

fn maximum() -> ClientSendRow {
    let targets = (1..=32)
        .map(|n| {
            CanonicalBytes::from_value(&ClientSendTarget {
                device: DeviceId::from_bytes([n; 32]),
                generation: u32::MAX,
                ext: full_ext(),
            })
            .unwrap()
        })
        .collect();
    let destinations = (1..=2)
        .map(|n| {
            let ticket = StoreTicket {
                store_id: StoreId::from_bytes([n; 16]),
                grant_id: GrantId::from_bytes([n; 16]),
                grant_revision: u32::MAX,
                write_seed: [1; 32],
                outer_key: [2; 32],
                epoch: u32::MAX,
                copy_key: [3; 32],
                retention_seconds: u32::MAX,
                ext: full_ext(),
            };
            let header = CopyHeader {
                copy_id: CopyId::from_bytes([n; 32]),
                grant_id: ticket.grant_id,
                epoch: u32::MAX,
                not_after: u64::MAX,
                wake: Wake::NONE,
                size_class: SizeClass::KIB_272,
                ext: full_ext(),
            };
            CanonicalBytes::from_value(&ClientSendDestination {
                ticket: CanonicalBytes::from_value(&ticket).unwrap(),
                header: Some(CanonicalBytes::from_value(&header).unwrap()),
                committed: false,
                ever_committed: true,
                uncertain: true,
                unavailable: false,
                retry_at_ms: u64::MAX,
                last_status_at_ms: u64::MAX,
                incarnation: [4; 16],
                prior: BoundedVec::new(
                    (0..4)
                        .map(|index| {
                            let mut ticket = ticket.clone();
                            let mut header = header.clone();
                            ticket.epoch = u32::MAX - 4 + index;
                            header.epoch = ticket.epoch;
                            CanonicalBytes::from_value(&ClientSendVariant {
                                ticket: CanonicalBytes::from_value(&ticket).unwrap(),
                                header: CanonicalBytes::from_value(&header).unwrap(),
                                committed: false,
                                ever_committed: true,
                                uncertain: true,
                                retry_at_ms: u64::MAX,
                                last_status_at_ms: u64::MAX,
                                ext: full_ext(),
                            })
                            .unwrap()
                        })
                        .collect(),
                )
                .unwrap(),
                ext: full_destination_ext(),
            })
            .unwrap()
        })
        .collect();
    ClientSendRow {
        account: AccountId::from_bytes([1; 32]),
        peer: AccountId::from_bytes([2; 32]),
        logical_id: DeliveryId::from_bytes([3; 16]),
        revision: u32::MAX,
        kind: InnerKind::PACKET,
        semantic_id: DeliveryId::from_bytes([4; 16]),
        source_revision: u64::MAX,
        created_at_ms: u64::MAX,
        intent_seed: [5; 32],
        artifact_hash: [6; 32],
        target_manifest: [7; 32],
        targets: BoundedVec::new(targets).unwrap(),
        confirmed_targets: u32::MAX,
        destinations: BoundedVec::new(destinations).unwrap(),
        phase: SendPhase::HARD_COMPLETE,
        progress: DeliveryProgress::READ,
        hard_complete: true,
        soft_pending: 0,
        receipts_allowed: true,
        intrinsic_expiry_ms: Some(u64::MAX),
        not_after: Some(u64::MAX),
        inner_hash: Some([8; 32]),
        metadata_reservation: u32::MAX,
        generation: u64::MAX,
        due_at_ms: u64::MAX,
        ext: {
            let mut ext = ClientSendExtensions::default();
            ext.unknown.push(8, vec![7; 61]);
            ext
        },
    }
}

#[test]
fn structural_and_largest_understood_rows_keep_all_child_extension_headroom() {
    let row = maximum();
    assert_eq!(ClientSendRow::STRUCTURAL_MAX_BYTES, 8012);
    let bytes = encode_canonical_body(&row).unwrap();
    // Three understood row codes save two bytes each; the current and eight
    // prior copy headers save four each. Open-code headroom stays in the cap.
    assert_eq!(bytes.len(), 7966);
    assert_eq!(row.targets.as_slice()[0].as_bytes().len(), 101);
    assert_eq!(row.destinations.as_slice()[0].as_bytes().len(), 2162);
    let usage = ClientSendUsage {
        frozen_bytes: u64::MAX,
        frozen_items: u32::MAX,
        metadata_bytes: u64::MAX,
        metadata_items: u32::MAX,
        ext: full_ext(),
    };
    assert_eq!(
        encode_canonical_body(&usage).unwrap().len(),
        ClientSendUsage::MAX_BODY_BYTES
    );
    assert!(matches!(
        decode_canonical_body::<ClientSendRow>(&vec![0; ClientSendRow::MAX_BODY_BYTES + 1]),
        Err(CanonicalWireError::BodyTooLarge { .. })
    ));
    let mut excessive = row;
    excessive.ext.unknown = Default::default();
    excessive.ext.unknown.push(2, vec![7; 62]);
    assert!(matches!(
        encode_canonical_body(&excessive),
        Err(CanonicalWireError::ExtensionTooLarge { .. })
    ));
}

#[test]
fn future_even_rows_and_children_survive_known_updates_while_critical_rows_are_unknown() {
    let row = maximum();
    let bytes = encode_canonical_body(&row).unwrap();
    let mut next: ClientSendRow = decode_canonical_body(&bytes).unwrap();
    next.due_at_ms = 42;
    let reread: ClientSendRow =
        decode_canonical_body(&encode_canonical_body(&next).unwrap()).unwrap();
    assert!(reread.ext == row.ext);
    assert!(reread.targets == row.targets);
    assert!(reread.destinations == row.destinations);
    next.ext = Default::default();
    next.ext.unknown.push(3, vec![9]);
    assert!(matches!(
        decode_canonical_body::<ClientSendRow>(&encode_canonical_body(&next).unwrap()),
        Err(CanonicalWireError::Unknown(_))
    ));
}
