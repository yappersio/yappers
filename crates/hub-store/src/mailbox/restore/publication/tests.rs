//! Partial candidates never expose outgoing pages; complete immutable bytes survive a reopened database.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::mailbox::test_support::{Fixture, owner_image, owner_publication_image, owner_service};
mod audit;
mod families;
mod obsolete;
mod pins;
mod publisher_download;
mod release_queue;
mod resolution;
mod retention;
mod selection;
use hub_core::{mailbox::ids::SlotId, wire::Ed25519Signature};
fn slot() -> SlotId {
    hub_crypto::mailbox::slot_id(
        hub_crypto::mailbox::MailboxSigningKey::from_seed([60; 32].into()).public_key(),
        Fixture::stores()[0],
    )
    .unwrap()
}
fn setup() -> (Fixture, PublicationAuthority) {
    setup_kind(RecordKind::ACCOUNT_AUTHORITY)
}
fn setup_kind(kind: RecordKind) -> (Fixture, PublicationAuthority) {
    let f = Fixture::new();
    let image = f
        .store
        .mailbox()
        .prepare_control_image(
            f.local.account(),
            owner_publication_image(&f, 1, 1, 1),
            |_| Some(owner_service().public_key()),
        )
        .unwrap();
    f.store.mailbox().install_control_image(image).unwrap();
    let authority = f
        .store
        .mailbox()
        .publication_authority(
            f.local.account(),
            Fixture::stores()[0],
            &f.local.device,
            slot(),
            kind,
        )
        .unwrap();
    (f, authority)
}
fn head(pages: &[Vec<u8>]) -> CanonicalBytes<RecordHead, 296> {
    CanonicalBytes::from_value(&RecordHead {
        kind: RecordKind::ACCOUNT_AUTHORITY,
        revision: 1,
        record_id: [4; 32],
        page_count: pages.len() as u32,
        total_bytes: pages.iter().map(Vec::len).sum::<usize>() as u32,
        digest: hub_crypto::mailbox::record_digest(pages.iter().map(Vec::as_slice)).unwrap(),
        plaintext_hash: [5; 32],
        publisher_slot: slot(),
        expected_current: None,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    })
    .unwrap()
}
#[test]
fn incomplete_or_mismatched_pages_never_produce_a_durable_publication() {
    let (f, ownership) = setup();
    let account = f.local.account();
    let service = Fixture::stores()[0];
    let store = f.store;
    let pages = vec![vec![7; 100], vec![8; 100]];
    let correct = head(&pages);
    let mut bad = pages.clone();
    bad[1].push(0);
    assert!(
        store
            .mailbox()
            .persist_publication(PublicationInput {
                ownership: &ownership,
                account,
                store: service,
                job: [3; 16],
                head: correct.clone(),
                recovery_seed: None,
                pages: &bad,
                retire_previous_day: 9,
                now_ms: 1
            })
            .is_err()
    );
    assert!(
        store
            .mailbox()
            .durable_publication(account, [3; 16])
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .mailbox()
            .release_publications(
                account,
                f.local.device.device_id(),
                f.local.device.generation(),
                service,
                RecordKind::ACCOUNT_AUTHORITY
            )
            .unwrap()
    );
    assert!(
        store
            .mailbox()
            .record_progress(account, [3; 16])
            .unwrap()
            .is_none()
    );
    let ready = store
        .mailbox()
        .persist_publication(PublicationInput {
            ownership: &ownership,
            account,
            store: service,
            job: [3; 16],
            head: correct,
            recovery_seed: None,
            pages: &pages,
            retire_previous_day: 9,
            now_ms: 1,
        })
        .unwrap();
    assert_eq!(
        store
            .mailbox()
            .publication_page(&ready, 0)
            .unwrap()
            .page
            .as_slice(),
        pages[0]
    );
}
#[test]
fn complete_head_and_pages_reopen_exactly_and_retry_does_not_reset_progress_or_retirement() {
    let (f, ownership) = setup();
    let account = f.local.account();
    let service = Fixture::stores()[0];
    let directory = f.directory;
    let store = f.store;
    let pages = vec![vec![7; 100], vec![8; 100]];
    let head = head(&pages);
    let ready = store
        .mailbox()
        .persist_publication(PublicationInput {
            ownership: &ownership,
            account,
            store: service,
            job: [3; 16],
            head: head.clone(),
            recovery_seed: None,
            pages: &pages,
            retire_previous_day: 9,
            now_ms: 1,
        })
        .unwrap();
    let original =
        encode_canonical_body(&store.mailbox().publication_page(&ready, 0).unwrap()).unwrap();
    store
        .mailbox()
        .record_publication_result(&ready, 0, false)
        .unwrap();
    drop(ready);
    drop(store);
    let store = crate::Store::open(Some(directory.path())).unwrap();
    let ownership = store
        .mailbox()
        .publication_authority(
            account,
            service,
            &f.local.device,
            slot(),
            RecordKind::ACCOUNT_AUTHORITY,
        )
        .unwrap();
    let ready = store
        .mailbox()
        .durable_publication(account, [3; 16])
        .unwrap()
        .unwrap();
    assert_eq!(ready.next_page(), 1);
    assert_eq!(
        encode_canonical_body(&store.mailbox().publication_page(&ready, 0).unwrap()).unwrap(),
        original
    );
    let again = store
        .mailbox()
        .persist_publication(PublicationInput {
            ownership: &ownership,
            account,
            store: service,
            job: [3; 16],
            head: head.clone(),
            recovery_seed: None,
            pages: &pages,
            retire_previous_day: 9,
            now_ms: 5,
        })
        .unwrap();
    assert_eq!(again.next_page(), 1);
    assert!(
        store
            .mailbox()
            .persist_publication(PublicationInput {
                ownership: &ownership,
                account,
                store: service,
                job: [3; 16],
                head,
                recovery_seed: None,
                pages: &pages,
                retire_previous_day: 8,
                now_ms: 6
            })
            .is_err()
    );
    store
        .mailbox()
        .record_publication_result(&again, 1, true)
        .unwrap();
    assert!(
        store
            .mailbox()
            .durable_publication(account, [3; 16])
            .unwrap()
            .unwrap()
            .published()
    );
}
