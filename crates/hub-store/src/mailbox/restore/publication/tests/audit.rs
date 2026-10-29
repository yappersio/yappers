//! Publication ownership and contiguous progress remain closed across changes, cancellation and partial cleanup.
use super::*;
use hub_core::{
    bounded::BoundedBytes,
    mailbox::{
        allocation_binding::AllocationBindingExtensions,
        grants::{Grant, GrantKind, GrantState, GrantUpdate},
    },
};
fn input<'a>(
    ownership: &'a PublicationAuthority,
    pages: &'a [Vec<u8>],
    job: u8,
) -> PublicationInput<'a> {
    let mut head = head(pages).decode().unwrap();
    head.kind = ownership.kind();
    head.record_id = [job; 32];
    PublicationInput {
        ownership,
        account: ownership.account(),
        store: ownership.store(),
        job: [job; 16],
        head: CanonicalBytes::from_value(&head).unwrap(),
        recovery_seed: if ownership.kind() == RecordKind::RECOVERY {
            Some([20; 32])
        } else {
            None
        },
        pages,
        retire_previous_day: 9,
        now_ms: 1,
    }
}
#[test]
fn acknowledgment_gaps_are_rejected_and_final_incomplete_replays_original_pages() {
    let (f, ownership) = setup();
    let pages = vec![vec![7; 100], vec![8; 100], vec![9; 100]];
    let ready = f
        .store
        .mailbox()
        .persist_publication(input(&ownership, &pages, 10))
        .unwrap();
    let original =
        encode_canonical_body(&f.store.mailbox().publication_page(&ready, 0).unwrap()).unwrap();
    assert!(matches!(
        f.store
            .mailbox()
            .record_publication_result(&ready, 1, false),
        Err(MailboxError::StateChanged)
    ));
    for index in 0..3 {
        f.store
            .mailbox()
            .record_publication_result(&ready, index, false)
            .unwrap();
    }
    let retry = f
        .store
        .mailbox()
        .durable_publication(f.local.account(), [10; 16])
        .unwrap()
        .unwrap();
    assert_eq!(retry.next_page(), 0);
    assert!(!retry.published());
    assert_eq!(
        encode_canonical_body(&f.store.mailbox().publication_page(&retry, 0).unwrap()).unwrap(),
        original
    );
    for index in 0..3 {
        f.store
            .mailbox()
            .record_publication_result(&retry, index, index == 2)
            .unwrap();
    }
    f.store
        .mailbox()
        .record_publication_result(&retry, 0, false)
        .unwrap();
    let complete = f
        .store
        .mailbox()
        .durable_publication(f.local.account(), [10; 16])
        .unwrap()
        .unwrap();
    assert!(complete.published());
    assert_eq!(complete.next_page(), 3);
}
#[test]
fn first_discard_commit_disables_even_later_pages_not_yet_physically_removed() {
    let (f, ownership) = setup();
    let pages = vec![vec![7; 100]; 65];
    let ready = f
        .store
        .mailbox()
        .persist_publication(input(&ownership, &pages, 11))
        .unwrap();
    assert!(
        !f.store
            .mailbox()
            .discard_record_turn(f.local.account(), [11; 16])
            .unwrap()
    );
    assert!(
        f.store
            .mailbox()
            .staged_record_page(f.local.account(), [11; 16], 64)
            .is_ok()
    );
    assert!(
        !f.store
            .mailbox()
            .record_progress(f.local.account(), [11; 16])
            .unwrap()
            .unwrap()
            .complete()
    );
    assert!(
        f.store
            .mailbox()
            .durable_publication(f.local.account(), [11; 16])
            .unwrap()
            .is_none()
    );
    assert!(f.store.mailbox().publication_page(&ready, 64).is_err());
}
#[test]
fn current_control_mutation_fences_captured_sealing_and_already_ready_publication() {
    let (f, ownership) = setup_kind(RecordKind::RECOVERY);
    let pages = vec![vec![7; 100]];
    let ready = f
        .store
        .mailbox()
        .persist_publication(input(&ownership, &pages, 12))
        .unwrap();
    let authority = f
        .store
        .mailbox()
        .publication_authority(
            f.local.account(),
            ownership.store(),
            &f.local.device,
            slot(),
            RecordKind::ACCOUNT_AUTHORITY,
        )
        .unwrap();
    let published = f
        .store
        .mailbox()
        .persist_publication(input(&authority, &pages, 18))
        .unwrap();
    f.store
        .mailbox()
        .record_publication_result(&published, 0, true)
        .unwrap();
    let owner_before = f
        .store
        .mailbox()
        .current_control_image(f.local.account())
        .unwrap()
        .unwrap()
        .fingerprint();
    let service = ownership.store();
    let state = owner_image(&f, 1, 1, 1);
    let secret = hub_crypto::mailbox::MailboxSecret::from_bytes(state.mrs.into());
    let allocation = f
        .local
        .mnemonic
        .derive_mailbox_root(service)
        .unwrap()
        .allocation();
    let id = secret
        .grant_id(service, allocation, f.peer.account())
        .unwrap();
    let grant = Grant {
        id,
        write_key: secret
            .grant_write_key(service, f.peer.account(), 1)
            .unwrap()
            .public_key()
            .into_bytes(),
        revision: 1,
        max_items: 5,
        max_bytes: 4096,
        message_wakes_per_hour: 1,
        call_wakes_per_hour: 1,
        state: GrantState::ACTIVE,
        ext: Default::default(),
    };
    f.store
        .mailbox()
        .bind_owned_grant(
            f.local.account(),
            f.peer.account(),
            service,
            CanonicalBytes::from_value(&GrantUpdate {
                kind: GrantKind::WRITE,
                id,
                payload: BoundedBytes::new(encode_canonical_body(&grant).unwrap()).unwrap(),
                ext: AllocationBindingExtensions::new(
                    *secret.grant_tag(service, f.peer.account()).unwrap(),
                ),
            })
            .unwrap(),
        )
        .unwrap();
    assert_eq!(
        owner_before,
        f.store
            .mailbox()
            .current_control_image(f.local.account())
            .unwrap()
            .unwrap()
            .fingerprint()
    );
    assert!(matches!(
        f.store.mailbox().publication_page(&ready, 0),
        Err(MailboxError::StateChanged)
    ));
    assert!(
        f.store
            .mailbox()
            .durable_publication(f.local.account(), [18; 16])
            .unwrap()
            .unwrap()
            .published()
    );
    assert!(f.store.mailbox().publication_page(&published, 0).is_ok());
    assert!(matches!(
        f.store
            .mailbox()
            .persist_publication(input(&ownership, &pages, 13)),
        Err(MailboxError::StateChanged)
    ));
    let fresh = f
        .store
        .mailbox()
        .publication_authority(
            f.local.account(),
            service,
            &f.local.device,
            slot(),
            RecordKind::RECOVERY,
        )
        .unwrap();
    f.store
        .mailbox()
        .persist_publication(input(&fresh, &pages, 14))
        .unwrap();
}
#[test]
fn changed_own_authority_cannot_be_relabelled_as_a_fresh_source() {
    let (f, ownership) = setup();
    let pages = vec![vec![7; 100]];
    let mut wrong = input(&ownership, &pages, 15);
    wrong.store = Fixture::stores()[1];
    assert!(f.store.mailbox().persist_publication(wrong).is_err());
    let ready = f
        .store
        .mailbox()
        .persist_publication(input(&ownership, &pages, 16))
        .unwrap();
    let device =
        hub_crypto::DeviceKeyBundle::generate(1, &mut crate::mailbox::test_support::Entropy(123))
            .unwrap();
    let op = crate::mailbox::test_support::authorize(
        &f.local.root,
        &device,
        hub_crypto::IrohEndpointSecret::from_bytes([124; 32]).endpoint_id(),
        f.local.authority.governance_heads().to_vec(),
        2,
    );
    let mut operations = f.local.authority.operations().to_vec();
    operations.push(op);
    let authority =
        hub_viewbase::ValidatedMailboxAuthority::validate(f.local.account(), operations).unwrap();
    let prepared = f
        .store
        .mailbox()
        .prepare_control_authority(f.local.account(), authority)
        .unwrap();
    f.store
        .mailbox()
        .install_control_authority(prepared)
        .unwrap();
    assert!(f.store.mailbox().publication_page(&ready, 0).is_err());
    let fresh = f
        .store
        .mailbox()
        .publication_authority(
            f.local.account(),
            ownership.store(),
            &f.local.device,
            slot(),
            RecordKind::ACCOUNT_AUTHORITY,
        )
        .unwrap();
    assert_ne!(fresh.manifest_id(), ownership.manifest_id());
    assert!(!fresh.permits(
        f.local.account(),
        ownership.store(),
        f.local.device.device_id(),
        f.local.device.generation(),
        slot(),
        ownership.manifest_id()
    ));
    f.store
        .mailbox()
        .persist_publication(input(&fresh, &pages, 17))
        .unwrap();
}
