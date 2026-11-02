//! Resolution keeps every attempted head immutable and indexes retained confirmations directly.
use super::*;
pub(super) fn candidate<'a>(
    ownership: &'a PublicationAuthority,
    pages: &'a [Vec<u8>],
    job: u8,
) -> PublicationInput<'a> {
    let mut head = head(pages).decode().unwrap();
    head.record_id = [job; 32];
    PublicationInput {
        ownership,
        account: ownership.account(),
        store: ownership.store(),
        job: [job; 16],
        head: CanonicalBytes::from_value(&head).unwrap(),
        recovery_seed: None,
        pages,
        retire_previous_day: 500,
        now_ms: 1000,
    }
}
#[test]
fn dead_candidates_are_replaced_atomically_without_rewriting_head_pages_or_retirement() {
    let (f, owner) = setup();
    let account = f.local.account();
    let revision = u64::from(f.local.manifest().id_body.generation);
    let pages = vec![vec![7; 100]];
    let first = f
        .store
        .mailbox()
        .persist_authority_candidate(
            candidate(&owner, &pages, 51),
            &f.local.authority,
            revision,
            false,
            None,
            [77; 32],
        )
        .unwrap();
    let anchor = publication_job(
        account,
        f.local.device.device_id(),
        f.local.device.generation(),
        owner.store(),
        hub_core::mailbox::records::RecordKind::ACCOUNT_AUTHORITY,
    );
    let exact = f.store.mailbox().publication_page(&first, 0).unwrap();
    assert!(
        f.store
            .mailbox()
            .persist_authority_candidate(
                candidate(&owner, &pages, 52),
                &f.local.authority,
                revision,
                false,
                Some(&first),
                [77; 32]
            )
            .is_err()
    );
    assert_eq!(
        f.store
            .mailbox()
            .current_publication(account, anchor)
            .unwrap()
            .unwrap()
            .job(),
        first.job()
    );
    f.store.mailbox().mark_candidate_dead(&first).unwrap();
    let second = f
        .store
        .mailbox()
        .persist_authority_candidate(
            candidate(&owner, &pages, 53),
            &f.local.authority,
            revision,
            false,
            Some(&first),
            [77; 32],
        )
        .unwrap();
    let retained = f
        .store
        .mailbox()
        .durable_publication(account, first.job())
        .unwrap()
        .unwrap();
    assert!(retained.dead());
    assert_eq!(retained.row.head.as_bytes(), exact.head.as_bytes());
    assert_eq!(retained.row.retire_previous_day, exact.retire_previous_day);
    assert_eq!(
        f.store
            .mailbox()
            .staged_record_page(account, first.job(), 0)
            .unwrap(),
        exact.page.as_slice()
    );
    assert!(f.store.mailbox().publication_page(&retained, 0).is_err());
    assert_eq!(
        f.store
            .mailbox()
            .current_publication(account, anchor)
            .unwrap()
            .unwrap()
            .job(),
        second.job()
    );
    assert_eq!(
        f.store
            .mailbox()
            .publication_for_record(account, anchor, exact.head.decode().unwrap().record_id)
            .unwrap()
            .unwrap()
            .job(),
        first.job()
    );
}
#[test]
fn adoption_is_confirmed_but_never_uploadable_and_a_record_id_cannot_acquire_another_head() {
    let (f, owner) = setup();
    let account = f.local.account();
    let revision = u64::from(f.local.manifest().id_body.generation);
    let pages = vec![vec![7; 100]];
    let mut input = candidate(&owner, &pages, 54);
    let mut head = input.head.decode().unwrap();
    head.publisher_slot = SlotId::from_bytes([99; 16]);
    head.revision = 100;
    input.head = CanonicalBytes::from_value(&head).unwrap();
    let adopted = f
        .store
        .mailbox()
        .persist_authority_candidate(input, &f.local.authority, revision, true, None, [77; 32])
        .unwrap();
    assert!(adopted.published());
    assert_eq!(adopted.snapshot_revision(), Some(revision));
    assert!(f.store.mailbox().publication_page(&adopted, 0).is_err());
    f.store.mailbox().mark_candidate_dead(&adopted).unwrap();
    assert!(
        f.store
            .mailbox()
            .durable_publication(account, adopted.job())
            .unwrap()
            .unwrap()
            .published()
    );
    let mut input = candidate(&owner, &pages, 55);
    let mut changed = input.head.decode().unwrap();
    changed.record_id = head.record_id;
    input.head = CanonicalBytes::from_value(&changed).unwrap();
    assert!(matches!(
        f.store.mailbox().persist_authority_candidate(
            input,
            &f.local.authority,
            revision,
            false,
            Some(&adopted),
            [77; 32]
        ),
        Err(MailboxError::ImmutableConflict)
    ));
    let anchor = publication_job(
        account,
        f.local.device.device_id(),
        f.local.device.generation(),
        owner.store(),
        hub_core::mailbox::records::RecordKind::ACCOUNT_AUTHORITY,
    );
    assert_eq!(
        f.store
            .mailbox()
            .current_publication(account, anchor)
            .unwrap()
            .unwrap()
            .job(),
        adopted.job()
    );
}
