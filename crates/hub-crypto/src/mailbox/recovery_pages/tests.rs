//! Fixed chunk boundaries, independent entropy vector, and recovery splice refusals.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use hub_core::{mailbox::ids::SlotId, wire::Ed25519Signature};

fn store() -> StoreId {
    StoreId::from_bytes([17; 16])
}
fn key() -> MailboxRecipientKey {
    MailboxRecipientKey::from_ikm(Zeroizing::new([8; 32]))
}

fn head(record_id: [u8; 32], pages: &RecoveryPages) -> RecordHead {
    RecordHead {
        kind: hub_core::mailbox::records::RecordKind::RECOVERY,
        revision: 1,
        record_id,
        page_count: pages.page_count,
        total_bytes: pages.total_bytes,
        digest: pages.digest,
        plaintext_hash: pages.plaintext_hash,
        publisher_slot: SlotId::from_bytes([7; 16]),
        expected_current: None,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    }
}

#[test]
fn recovery_entropy_matches_independent_python_hkdf_vector() {
    let hash = *blake3::hash(b"recovery").as_bytes();
    let context = RecordPageContext {
        store: store(),
        record_id: &[4; 32],
        index: 0,
        count: 1,
        plaintext_hash: &hash,
    };
    assert_eq!(
        data_encoding::HEXLOWER.encode(context.recovery_entropy(&[5; 32]).unwrap().as_ref()),
        "eacde2bcdf5274a02dbd5cc896a8adf95a239d03874988d7fbdcb40de5d18138"
    );
}

#[test]
fn fixed_chunk_boundaries_regenerate_exact_pages_and_open_complete_stream() {
    let key = key();
    for length in [
        RECOVERY_CHUNK_BYTES - 1,
        RECOVERY_CHUNK_BYTES,
        RECOVERY_CHUNK_BYTES + 1,
    ] {
        let stream = vec![3; length];
        let first =
            seal_recovery_pages(key.public_key(), store(), &[4; 32], &stream, &[5; 32]).unwrap();
        let retry =
            seal_recovery_pages(key.public_key(), store(), &[4; 32], &stream, &[5; 32]).unwrap();
        assert_eq!(first, retry);
        assert_eq!(
            first.page_count as usize,
            length.div_ceil(RECOVERY_CHUNK_BYTES)
        );
        assert_eq!(first.pages[0].len(), length.min(RECOVERY_CHUNK_BYTES) + 48);
        if length > RECOVERY_CHUNK_BYTES {
            assert_eq!(first.pages[1].len(), 49);
        }
        let opened =
            open_recovery_pages(&key, store(), &head([4; 32], &first), &first.pages).unwrap();
        assert_eq!(opened.as_slice(), stream);
    }
}

#[test]
fn dropping_reordering_or_splicing_pages_cannot_create_another_stream() {
    let key = key();
    let stream = vec![3; 2 * RECOVERY_CHUNK_BYTES + 7];
    let sealed =
        seal_recovery_pages(key.public_key(), store(), &[4; 32], &stream, &[5; 32]).unwrap();
    let expected = head([4; 32], &sealed);
    assert!(open_recovery_pages(&key, store(), &expected, &sealed.pages[..2]).is_err());
    let mut reordered = sealed.pages.clone();
    reordered.swap(0, 1);
    let mut changed_head = expected.clone();
    changed_head.digest = record_digest(reordered.iter().map(Vec::as_slice)).unwrap();
    assert!(open_recovery_pages(&key, store(), &changed_head, &reordered).is_err());

    let other =
        seal_recovery_pages(key.public_key(), store(), &[6; 32], &stream, &[5; 32]).unwrap();
    let mut spliced = sealed.pages.clone();
    spliced[0] = other.pages[0].clone();
    changed_head.digest = record_digest(spliced.iter().map(Vec::as_slice)).unwrap();
    assert!(open_recovery_pages(&key, store(), &changed_head, &spliced).is_err());

    let mut dropped_head = expected;
    dropped_head.page_count = 2;
    dropped_head.total_bytes =
        u32::try_from(sealed.pages[..2].iter().map(Vec::len).sum::<usize>()).unwrap();
    dropped_head.digest = record_digest(sealed.pages[..2].iter().map(Vec::as_slice)).unwrap();
    assert!(open_recovery_pages(&key, store(), &dropped_head, &sealed.pages[..2]).is_err());
}

#[test]
fn page_aad_binds_store_record_count_and_whole_stream_hash() {
    let key = key();
    let sealed =
        seal_recovery_pages(key.public_key(), store(), &[4; 32], b"recovery", &[5; 32]).unwrap();
    let expected = head([4; 32], &sealed);
    assert!(
        open_recovery_pages(
            &key,
            StoreId::from_bytes([18; 16]),
            &expected,
            &sealed.pages
        )
        .is_err()
    );
    let mut changed = expected.clone();
    changed.record_id = [6; 32];
    assert!(open_recovery_pages(&key, store(), &changed, &sealed.pages).is_err());
    changed = expected.clone();
    changed.plaintext_hash = [7; 32];
    assert!(open_recovery_pages(&key, store(), &changed, &sealed.pages).is_err());
    let wrong_key = MailboxRecipientKey::from_ikm(Zeroizing::new([9; 32]));
    assert!(open_recovery_pages(&wrong_key, store(), &expected, &sealed.pages).is_err());
}

#[test]
fn final_plaintext_hash_is_checked_after_successful_page_authentication() {
    let key = key();
    let claimed = *blake3::hash(b"different stream").as_bytes();
    let context = RecordPageContext {
        store: store(),
        record_id: &[4; 32],
        index: 0,
        count: 1,
        plaintext_hash: &claimed,
    };
    let page = seal_recovery_page(key.public_key(), &[5; 32], &context, b"recovery").unwrap();
    let sealed = RecoveryPages {
        plaintext_hash: claimed,
        page_count: 1,
        total_bytes: page.len() as u32,
        digest: record_digest([page.as_slice()]).unwrap(),
        pages: vec![page],
    };
    assert!(matches!(
        open_recovery_pages(&key, store(), &head([4; 32], &sealed), &sealed.pages),
        Err(CryptoError::InvalidProtocolBody)
    ));
}

#[test]
fn encoded_record_ceiling_is_checked_before_any_page_allocation() {
    assert_eq!(recovery_layout(134_193_104).unwrap(), (513, 134_217_728));
    assert_eq!(
        recovery_layout(134_193_105),
        Err(CryptoError::PayloadTooLarge)
    );
    assert_eq!(
        recovery_layout(MAX_RECORD_BYTES),
        Err(CryptoError::PayloadTooLarge)
    );
}

#[test]
fn empty_streams_and_short_pages_are_not_recovery_candidates() {
    let key = key();
    assert!(seal_recovery_pages(key.public_key(), store(), &[4; 32], &[], &[5; 32]).is_err());
    let mut sealed =
        seal_recovery_pages(key.public_key(), store(), &[4; 32], b"a", &[5; 32]).unwrap();
    sealed.pages[0].pop();
    sealed.total_bytes -= 1;
    sealed.digest = record_digest(sealed.pages.iter().map(Vec::as_slice)).unwrap();
    assert!(open_recovery_pages(&key, store(), &head([4; 32], &sealed), &sealed.pages).is_err());
}
