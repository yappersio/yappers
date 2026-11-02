//! One store's future responses cannot consume another store's evidence allowance.

use super::*;
use hub_core::mailbox::ops::{FrameKind, MailboxFrame};

fn future_frame() -> Vec<u8> {
    let frame = MailboxFrame {
        kind: FrameKind::ERROR,
        request_id: [1; 16],
        payload: BoundedBytes::new(Vec::new()).unwrap(),
        ext: Default::default(),
    };
    let mut bytes = encode_canonical_body(&frame).unwrap();
    bytes.extend_from_slice(&[3, 3, 1, 7]);
    bytes
}
fn id(sequence: u32) -> CopyId {
    let mut bytes = [0; 32];
    bytes[..4].copy_from_slice(&sequence.to_be_bytes());
    CopyId::from_bytes(bytes)
}

#[test]
fn full_fetch_evidence_pool_is_separate_scoped_and_pruned_after_its_fixed_horizon() {
    let directory = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(directory.path())).unwrap();
    let account = AccountId::from_bytes([1; 32]);
    let first = StoreId::from_bytes([2; 16]);
    let second = StoreId::from_bytes([3; 16]);
    let frame = future_frame();
    for sequence in 1..=512 {
        store
            .mailbox()
            .retain_fetch_evidence(account, first, Some(id(sequence)), &frame, 1)
            .unwrap();
    }
    assert!(matches!(
        store
            .mailbox()
            .retain_fetch_evidence(account, first, Some(id(513)), &frame, 1),
        Err(MailboxError::Capacity(_))
    ));
    for sequence in 1..=512 {
        store
            .mailbox()
            .retain_fetch_evidence(account, second, Some(id(sequence)), &frame, 1)
            .unwrap();
    }
    store
        .mailbox()
        .quarantine_copy(account, first, &copy(1), QuarantineState::PENDING_KEYS, 1)
        .unwrap();
    assert!(
        store
            .mailbox()
            .plan_receive(account, first, &[id(9000)])
            .unwrap()
            .can_get
    );
    let mut after = None;
    let mut removed = 0;
    loop {
        let page = store
            .mailbox()
            .cleanup_receive_evidence(
                account,
                EvidencePool::Fetch,
                2 + crate::mailbox::send_intent::MAX_UNFROZEN_AGE_MS,
                after.as_ref(),
            )
            .unwrap();
        assert_eq!(page.issues, 0);
        removed += page.removed;
        after = page.next;
        if after.is_none() {
            break;
        }
    }
    assert_eq!(removed, 1024);
    store
        .mailbox()
        .retain_fetch_evidence(account, first, Some(id(513)), &frame, 2)
        .unwrap();
}
