//! Authority reuse ignores unrelated contact work but exact read-capability changes still fence it.
use super::*;
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    mailbox::grants::{AuthorityReadGrant, GrantState, StoreGrantState},
};
fn input<'a>(ownership: &'a PublicationAuthority, pages: &'a [Vec<u8>]) -> PublicationInput<'a> {
    PublicationInput {
        ownership,
        account: ownership.account(),
        store: ownership.store(),
        job: [21; 16],
        head: head(pages),
        recovery_seed: None,
        pages,
        retire_previous_day: 9,
        now_ms: 1,
    }
}
#[test]
fn ordinary_ticket_updates_reuse_current_authority_without_new_snapshot_or_ciphertext() {
    let (f, ownership) = setup();
    let pages = vec![vec![7; 100]];
    let ready = f
        .store
        .mailbox()
        .persist_publication(input(&ownership, &pages))
        .unwrap();
    f.store
        .mailbox()
        .record_publication_result(&ready, 0, true)
        .unwrap();
    let original =
        encode_canonical_body(&f.store.mailbox().publication_page(&ready, 0).unwrap()).unwrap();
    crate::mailbox::receipt_intent::tests::signed::install_ticket(&f);
    let reused = f
        .store
        .mailbox()
        .durable_publication(f.local.account(), [21; 16])
        .unwrap()
        .unwrap();
    assert!(reused.published());
    assert_eq!(
        encode_canonical_body(&f.store.mailbox().publication_page(&reused, 0).unwrap()).unwrap(),
        original
    );
    let again = f
        .store
        .mailbox()
        .persist_publication(input(&ownership, &pages))
        .unwrap();
    assert!(again.published());
}
#[test]
fn exact_selected_authority_read_decision_is_part_of_the_authority_source_witness() {
    let (f, ownership) = setup();
    let pages = vec![vec![7; 100]];
    let ready = f
        .store
        .mailbox()
        .persist_publication(input(&ownership, &pages))
        .unwrap();
    let mut image = owner_publication_image(&f, 1, 1, 1);
    let mut ledgers = image.grants.into_inner();
    let mut ledger = ledgers[0].decode().unwrap();
    let mut updates = ledger.updates.into_inner();
    let mut update = updates[0].decode().unwrap();
    let mut read = decode_canonical_body::<AuthorityReadGrant>(update.payload.as_slice()).unwrap();
    read.revision += 1;
    read.state = GrantState::REVOKED;
    update.payload = BoundedBytes::new(encode_canonical_body(&read).unwrap()).unwrap();
    updates[0] = CanonicalBytes::from_value(&update).unwrap();
    ledger.updates = BoundedVec::new(updates).unwrap();
    ledgers[0] = CanonicalBytes::<
        StoreGrantState,
        { hub_core::mailbox::grants::STORE_GRANT_STATE_MAX_BYTES },
    >::from_value(&ledger)
    .unwrap();
    image.grants = BoundedVec::new(ledgers).unwrap();
    let prepared = f
        .store
        .mailbox()
        .prepare_control_image(f.local.account(), image, |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().install_control_image(prepared).unwrap();
    assert!(f.store.mailbox().publication_page(&ready, 0).is_err());
    assert!(
        f.store
            .mailbox()
            .publication_authority(
                f.local.account(),
                ownership.store(),
                &f.local.device,
                slot(),
                RecordKind::ACCOUNT_AUTHORITY
            )
            .is_err()
    );
}
