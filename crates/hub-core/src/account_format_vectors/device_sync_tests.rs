//! Existing DeviceSync framing carries bounded mailbox pages and later proposals.
//!
//! These vectors prove record selection and byte retention, not session account
//! authentication, root enrollment approval or durable state installation.
#![allow(clippy::unwrap_used)]

use super::{DeviceSyncBody, DeviceSyncControlKind, DeviceSyncRecord, DeviceSyncRecordKind};
use crate::bounded::BoundedBytes;
use crate::bounded::BoundedVec;
use crate::codec::CanonicalBytes;
use crate::codec::CanonicalWireError;
use crate::codec::UnknownPart;
use crate::codec::canonical_body;
use crate::codec::decode_canonical_body;
use crate::codec::encode_canonical_body;
use crate::ids::AccountId;
use crate::ids::DeviceId;
use crate::mailbox_next::bootstrap::SlotProposal;
use crate::mailbox_next::bootstrap::SlotProposalBatch;
use crate::mailbox_next::ids::AllocationId;
use crate::mailbox_next::ids::SlotId;
use crate::mailbox_next::ids::StoreId;
use crate::mailbox_next::sync_types::MailboxStatePage;
use crate::wire::Ed25519Signature;
use crate::wire::WireVersion;

fn page() -> MailboxStatePage {
    MailboxStatePage {
        state_id: [1; 32],
        publisher_revision: u64::MAX,
        index: 0,
        count: 1,
        total_bytes: 240_000,
        digest: [2; 32],
        payload: BoundedBytes::new(vec![3; 240_000]).unwrap(),
        ext: Default::default(),
    }
}
fn batch() -> SlotProposalBatch {
    let proposal = SlotProposal {
        store_id: StoreId::from_bytes([1; 16]),
        allocation: AllocationId::from_bytes([2; 32]),
        slot: SlotId::from_bytes([3; 16]),
        slot_key: [4; 32],
        slot_signature: Ed25519Signature::from_bytes([5; 64]),
        ext: Default::default(),
    };
    SlotProposalBatch {
        account: AccountId::from_bytes([6; 32]),
        device: DeviceId::from_bytes([7; 32]),
        generation: 1,
        purpose: crate::mailbox_next::bootstrap::SlotProposalPurpose::ENROLLMENT,
        context: [8; 32],
        proposals: BoundedVec::new(vec![CanonicalBytes::from_value(&proposal).unwrap()]).unwrap(),
        device_signature: Ed25519Signature::from_bytes([9; 64]),
        ext: Default::default(),
    }
}

#[test]
fn maximum_data_page_uses_kind_five_and_fits_existing_session_caps() {
    let mut page = page();
    page.ext.unknown.push(2, vec![4; 61]);
    let record = DeviceSyncRecord::from_mailbox_state_page(&page).unwrap();
    assert_eq!(record.record_kind, DeviceSyncRecordKind::MAILBOX_STATE);
    assert_eq!(
        record.payload.as_slice(),
        encode_canonical_body(&page).unwrap()
    );
    let body = DeviceSyncBody::from_record(&record).unwrap();
    let encoded = encode_canonical_body(&body).unwrap();
    assert!(encoded.len() <= crate::limits::DEVICE_SYNC_CONTROL_BODY_BYTES);
    let read = decode_canonical_body::<DeviceSyncBody>(&encoded)
        .unwrap()
        .decode_record()
        .unwrap();
    assert_eq!(read.payload.as_slice(), record.payload.as_slice());
    assert!(read.decode_mailbox_state_page().unwrap() == page);
}

#[test]
fn kind_six_is_later_enrollment_and_preserves_child_extensions() {
    let mut batch = batch();
    batch.ext.unknown.push(2, vec![10; 32]);
    let record = DeviceSyncRecord::from_slot_proposals(&batch).unwrap();
    let body = DeviceSyncBody::from_record(&record).unwrap();
    assert!(
        body.decode_record()
            .unwrap()
            .decode_slot_proposals()
            .unwrap()
            == batch
    );
    assert!(record.decode_mailbox_state_page().is_err());
    batch.purpose = crate::mailbox_next::bootstrap::SlotProposalPurpose::PAIRING;
    assert!(DeviceSyncRecord::from_slot_proposals(&batch).is_err());
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
struct FutureRecord {
    current: DeviceSyncRecord,
}
canonical_body!(FutureRecord, "future-sync-record-test", crate::limits::CONTROL_PAYLOAD_BYTES; forward_ext = current, 1024);

#[test]
fn future_kinds_and_child_critical_fields_stay_unknown() {
    let mut page = page();
    page.ext.unknown.push(3, vec![1]);
    assert!(matches!(
        DeviceSyncRecord::from_mailbox_state_page(&page),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
    ));
    let future = FutureRecord {
        current: DeviceSyncRecord {
            version: WireVersion::new(),
            record_kind: DeviceSyncRecordKind::from_code(7).unwrap(),
            schema_version: 1,
            payload: BoundedBytes::new(vec![1, 2, 3]).unwrap(),
            ext: Default::default(),
        },
    };
    let raw = encode_canonical_body(&future).unwrap();
    assert!(matches!(
        decode_canonical_body::<DeviceSyncRecord>(&raw),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(7)))
    ));
    let outer = DeviceSyncBody {
        version: WireVersion::new(),
        control_kind: DeviceSyncControlKind::OPAQUE_PAYLOAD,
        schema_version: 1,
        payload: BoundedBytes::new(raw).unwrap(),
        ext: Default::default(),
    };
    assert!(matches!(
        encode_canonical_body(&outer),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(7)))
    ));
}

#[test]
fn unchanged_session_close_record_keeps_its_existing_canonical_encoding() {
    let close = crate::device_sync::SyncSessionClose {
        version: WireVersion::new(),
        ext: Default::default(),
    };
    let old = crate::device_sync::DeviceSyncRecord::from_session_close(&close).unwrap();
    let raw = encode_canonical_body(&old).unwrap();
    // Scalar version/kind/schema/length values and the one-byte close body.
    // Empty final extension regions have no bytes in canonical house bodies.
    assert_eq!(raw, [1, 3, 1, 1, 1]);
    let record = decode_canonical_body::<DeviceSyncRecord>(&raw).unwrap();
    assert_eq!(record.record_kind, DeviceSyncRecordKind::SESSION_CLOSE);
    assert_eq!(encode_canonical_body(&record).unwrap(), raw);
    let old_body = crate::device_sync::DeviceSyncBody::from_record(&old).unwrap();
    assert_eq!(
        encode_canonical_body(&old_body).unwrap(),
        [1, 1, 1, 5, 1, 3, 1, 1, 1]
    );
    assert_eq!(
        encode_canonical_body(&DeviceSyncBody::from_record(&record).unwrap()).unwrap(),
        encode_canonical_body(&old_body).unwrap()
    );
}
