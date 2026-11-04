//! Persistence extensions and durable roster floors survive exact-byte rewrites.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use super::super::control_tests;
use super::super::ids::AllocationId;
use super::super::operation_tests;
use super::{
    control_rows::{ClockCorrection, RestoreMarker},
    ledger::{AdmissionLedger, FloorDecision, FloorError},
    resident::ResidentCopyRow,
    slots::{AllocationControlRow, BackfillProgress, SlotCounterRow, SlotRecord, SlotState},
};
use crate::codec::CanonicalBytes;
use crate::codec::{
    CanonicalBody, CanonicalWireError, OpaqueExtensions, UnknownPart, decode_canonical_body,
    encode_canonical_body,
};

fn resident() -> ResidentCopyRow {
    ResidentCopyRow {
        allocation: AllocationId::from_bytes([2; 32]),
        copy: CanonicalBytes::from_value(&operation_tests::copy(1)).unwrap(),
        sequence: 1,
        pending_bitmap: 1,
        holder_evidence: false,
        received_day: 20_000,
        charged_bytes: 4_608,
        author_slot: None,
        ext: OpaqueExtensions::empty(),
    }
}

fn ledger() -> (
    AdmissionLedger,
    CanonicalBytes<super::super::provisioning::RootSlotRoster, 11368>,
) {
    let roster = control_tests::roster();
    let bytes = CanonicalBytes::from_value(&roster).unwrap();
    let ledger = AdmissionLedger {
        store_id: roster.store_id,
        allocation: roster.allocation,
        recovery_key: roster.recovery_key,
        recovery_encryption_key: roster.recovery_encryption_key,
        roster_revision: roster.revision,
        roster_hash: *blake3::hash(bytes.as_bytes()).as_bytes(),
        ext: OpaqueExtensions::empty(),
    };
    (ledger, bytes)
}

#[test]
fn internal_persistence_bounds_include_their_complete_extensions() {
    macro_rules! check {
        ($($ty:ty),* $(,)?) => {$(
            assert_eq!(<$ty>::STRUCTURAL_MAX_BYTES, <$ty>::MAX_BODY_BYTES);
            assert_eq!(<$ty>::MAX_EXTENSION_BYTES, 64);
        )*};
    }
    check!(
        AdmissionLedger,
        ResidentCopyRow,
        BackfillProgress,
        SlotRecord,
        SlotCounterRow,
        AllocationControlRow,
        RestoreMarker,
        ClockCorrection
    );
}

#[test]
fn resident_even_extensions_survive_read_modify_write_without_holder_invention() {
    let mut original = resident();
    original.ext.unknown.push(2, vec![5, 6, 7]);
    let bytes = encode_canonical_body(&original).unwrap();
    let mut row: ResidentCopyRow = decode_canonical_body(&bytes).unwrap();
    assert!(!row.holder_evidence);
    assert_eq!(encode_canonical_body(&row).unwrap(), bytes);
    row.pending_bitmap = 2;
    let rewritten = encode_canonical_body(&row).unwrap();
    let restored: ResidentCopyRow = decode_canonical_body(&rewritten).unwrap();
    assert!(!restored.holder_evidence);
    assert_eq!(restored.ext, original.ext);
    assert_eq!(restored.copy.as_bytes(), original.copy.as_bytes());
    assert_eq!(restored.allocation, original.allocation);
}

#[test]
fn resident_never_keeps_terminal_bits_or_unbound_history_author() {
    let mut row = resident();
    row.pending_bitmap = 0;
    assert!(encode_canonical_body(&row).is_err());
    row.pending_bitmap = 1;
    row.author_slot = Some(super::super::ids::SlotId::from_bytes([7; 16]));
    assert!(encode_canonical_body(&row).is_err());
}

#[test]
fn current_roster_floor_rejects_stale_conflicting_and_wrong_authority_binding() {
    let (mut ledger, bytes) = ledger();
    assert_eq!(ledger.check_roster(&bytes).unwrap(), FloorDecision::Current);
    ledger.roster_revision += 1;
    assert!(matches!(
        ledger.check_roster(&bytes),
        Err(FloorError::Stale)
    ));
    ledger.roster_revision -= 1;
    let mut changed = bytes.decode().unwrap();
    changed.ext.unknown.push(2, vec![1]);
    let changed_bytes = CanonicalBytes::from_value(&changed).unwrap();
    assert!(matches!(
        ledger.check_roster(&changed_bytes),
        Err(FloorError::Conflict)
    ));
    ledger.recovery_key = [42; 32];
    assert!(matches!(
        ledger.check_roster(&bytes),
        Err(FloorError::BindingMismatch)
    ));
}

#[test]
fn higher_caller_authenticated_roster_requests_floor_advance_without_mutating_it() {
    let (ledger, bytes) = ledger();
    let mut next = bytes.decode().unwrap();
    next.revision += 1;
    let next = CanonicalBytes::from_value(&next).unwrap();
    assert_eq!(ledger.check_roster(&next).unwrap(), FloorDecision::Advance);
    assert_eq!(ledger.check_roster(&bytes).unwrap(), FloorDecision::Current);
}

#[test]
fn stored_floor_unknown_even_bytes_survive_and_critical_data_is_preserved() {
    let (mut ledger, roster) = ledger();
    ledger.ext.unknown.push(2, vec![7, 8]);
    let bytes = encode_canonical_body(&ledger).unwrap();
    let decoded: AdmissionLedger = decode_canonical_body(&bytes).unwrap();
    assert_eq!(encode_canonical_body(&decoded).unwrap(), bytes);
    ledger.ext.unknown.push(3, vec![9]);
    let preserved = encode_canonical_body(&ledger).unwrap();
    assert!(matches!(
        decode_canonical_body::<AdmissionLedger>(&preserved),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
    ));
    assert_eq!(encode_canonical_body(&ledger).unwrap(), preserved);
    assert!(matches!(
        ledger.check_roster(&roster),
        Err(FloorError::Canonical(CanonicalWireError::Unknown(
            UnknownPart::CriticalField(3)
        )))
    ));
}

#[test]
fn slot_state_is_unknown_safe_and_backfill_cursor_is_bounded() {
    let roster = control_tests::roster();
    let mut slot = SlotRecord {
        allocation: roster.allocation,
        roster_slot: roster.slots.as_slice()[0].clone(),
        bitmap_position: 31,
        last_seen_day: 20_000,
        state: SlotState::REACTIVATING,
        replay_from_seq: 10,
        backfill: Some(
            CanonicalBytes::from_value(&BackfillProgress {
                next_sequence: 10,
                captured_tail: 11,
                ext: OpaqueExtensions::empty(),
            })
            .unwrap(),
        ),
        push_registration: None,
        push_decision_version: 0,
        ext: OpaqueExtensions::empty(),
    };
    assert!(encode_canonical_body(&slot).is_ok());
    slot.bitmap_position = 32;
    assert!(encode_canonical_body(&slot).is_err());
    slot.bitmap_position = 31;
    slot.state = SlotState::from_code(7).unwrap();
    assert!(matches!(
        encode_canonical_body(&slot),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(7)))
    ));
}

#[test]
fn operator_audit_markers_keep_structural_headroom_and_even_extensions() {
    let mut ext = OpaqueExtensions::empty();
    ext.unknown.push(2, vec![9; 61]);
    let restore = RestoreMarker {
        old_incarnation: [1; 16],
        new_incarnation: [2; 16],
        restored_at_ms: u64::MAX,
        ext: ext.clone(),
    };
    let bytes = encode_canonical_body(&restore).unwrap();
    assert_eq!(bytes.len(), 106);
    assert_eq!(bytes.len(), RestoreMarker::MAX_BODY_BYTES);
    let mut restored: RestoreMarker = decode_canonical_body(&bytes).unwrap();
    restored.restored_at_ms = 7;
    let rewritten: RestoreMarker =
        decode_canonical_body(&encode_canonical_body(&restored).unwrap()).unwrap();
    assert_eq!(rewritten.ext, ext);
    let correction = ClockCorrection {
        old_floor_ms: u64::MAX,
        new_floor_ms: u64::MAX,
        ext: ext.clone(),
    };
    let bytes = encode_canonical_body(&correction).unwrap();
    assert_eq!(bytes.len(), 84);
    assert_eq!(bytes.len(), ClockCorrection::MAX_BODY_BYTES);
    let mut corrected: ClockCorrection = decode_canonical_body(&bytes).unwrap();
    corrected.new_floor_ms = 11;
    let rewritten: ClockCorrection =
        decode_canonical_body(&encode_canonical_body(&corrected).unwrap()).unwrap();
    assert_eq!(rewritten.ext, ext);
}
