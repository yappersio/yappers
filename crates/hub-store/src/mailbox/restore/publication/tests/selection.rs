//! Frozen-head selection preserves read access and never implies remote custody.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;

fn frozen(f: &Fixture, index: usize, snapshot: u8) -> DurablePublication {
    let account = f.local.account();
    let service = Fixture::stores()[index];
    let signer = hub_crypto::mailbox::MailboxSigningKey::from_seed([60 + index as u8; 32].into());
    let slot = hub_crypto::mailbox::slot_id(signer.public_key(), service).unwrap();
    let ownership = f
        .store
        .mailbox()
        .publication_authority(
            account,
            service,
            &f.local.device,
            slot,
            RecordKind::ACCOUNT_AUTHORITY,
        )
        .unwrap();
    let pages = vec![vec![7; 100]];
    let mut value = head(&pages).decode().unwrap();
    value.record_id = [70 + index as u8; 32];
    value.publisher_slot = slot;
    value.revision = 100 + index as u64;
    value.plaintext_hash = [snapshot; 32];
    let publication = f
        .store
        .mailbox()
        .persist_publication(PublicationInput {
            ownership: &ownership,
            account,
            store: service,
            job: [30 + index as u8; 16],
            head: CanonicalBytes::from_value(&value).unwrap(),
            recovery_seed: None,
            pages: &pages,
            retire_previous_day: 0,
            now_ms: 1,
        })
        .unwrap();
    f.store
        .mailbox()
        .record_authority_snapshot(
            &publication,
            u64::from(f.local.manifest().id_body.generation),
            owner_publication_image(f, 1, 1, 1)
                .own_authority
                .decode()
                .unwrap()
                .seal_key,
        )
        .unwrap()
}

#[test]
fn select_frozen_authority_preserves_access_and_keeps_original_page_handles_valid() {
    let (f, _) = setup();
    let account = f.local.account();
    let certificate = f
        .store
        .mailbox()
        .preferred_device_certificate(account, f.local.device.device_id())
        .unwrap()
        .unwrap();
    assert!(certificate.decode().unwrap() == f.local.certificate);
    assert!(
        f.store
            .mailbox()
            .preferred_device_certificate(account, f.peer.device.device_id())
            .unwrap()
            .is_none()
    );
    let first = frozen(&f, 0, 2);
    let second = frozen(&f, 1, 2);
    let before = f
        .store
        .mailbox()
        .current_control_image(account)
        .unwrap()
        .unwrap();
    let old = before.row().own_authority.decode().unwrap();
    assert!(matches!(
        f.store
            .mailbox()
            .select_authority_publications(account, &[&first, &second]),
        Err(MailboxError::PendingAuthority)
    ));
    for publication in [&first, &second] {
        f.store
            .mailbox()
            .record_publication_result(publication, 0, true)
            .unwrap();
    }
    let selected = f
        .store
        .mailbox()
        .select_authority_publications(account, &[&first, &second])
        .unwrap();
    assert_eq!(
        selected.manifest_id,
        f.local.manifest().manifest_id.into_bytes()
    );
    assert_eq!(selected.revision, 2);
    assert_eq!(selected.plaintext_hash, [2; 32]);
    assert_eq!(selected.seal_key, old.seal_key);
    for (index, exact) in selected.routes.as_slice().iter().enumerate() {
        let route = exact.decode().unwrap();
        let mut prior = old.routes.as_slice()[index].decode().unwrap();
        prior.record_id = [70 + index as u8; 32];
        assert!(route == prior);
    }
    let after = f
        .store
        .mailbox()
        .current_control_image(account)
        .unwrap()
        .unwrap();
    assert_eq!(
        after.row().publisher_revision,
        before.row().publisher_revision + 1
    );
    assert!(!first.published());
    for publication in [&first, &second] {
        assert!(f.store.mailbox().publication_page(publication, 0).is_ok());
        f.store
            .mailbox()
            .record_publication_result(publication, 0, true)
            .unwrap();
    }
    f.store
        .mailbox()
        .select_authority_publications(account, &[&first, &second])
        .unwrap();
    let replay = f
        .store
        .mailbox()
        .current_control_image(account)
        .unwrap()
        .unwrap();
    assert_eq!(replay.fingerprint(), after.fingerprint());
}

#[test]
fn partial_confirmation_keeps_replication_targets_and_rejects_mixed_snapshots() {
    let (f, _) = setup();
    let account = f.local.account();
    let first = frozen(&f, 0, 2);
    let other = frozen(&f, 1, 3);
    for publication in [&first, &other] {
        f.store
            .mailbox()
            .record_publication_result(publication, 0, true)
            .unwrap();
    }
    let before = f
        .store
        .mailbox()
        .current_control_image(account)
        .unwrap()
        .unwrap()
        .fingerprint();
    let usable = f
        .store
        .mailbox()
        .select_authority_publications(account, &[&first])
        .unwrap();
    assert_eq!(usable.routes.len(), 1);
    assert_eq!(
        f.store
            .mailbox()
            .current_control_image(account)
            .unwrap()
            .unwrap()
            .fingerprint(),
        before
    );
    assert_eq!(
        f.store
            .mailbox()
            .current_control_image(account)
            .unwrap()
            .unwrap()
            .row()
            .own_authority
            .decode()
            .unwrap()
            .routes
            .len(),
        2
    );
    for publications in [vec![&first, &first], vec![&first, &other]] {
        assert!(
            f.store
                .mailbox()
                .select_authority_publications(account, &publications)
                .is_err()
        );
        assert_eq!(
            f.store
                .mailbox()
                .current_control_image(account)
                .unwrap()
                .unwrap()
                .fingerprint(),
            before
        );
    }
}

#[test]
fn select_frozen_authority_rechecks_current_key_ownership_before_changing_a_locator() {
    let (f, _) = setup();
    let account = f.local.account();
    let first = frozen(&f, 0, 2);
    let second = frozen(&f, 1, 2);
    for publication in [&first, &second] {
        f.store
            .mailbox()
            .record_publication_result(publication, 0, true)
            .unwrap();
    }
    let changed = f
        .store
        .mailbox()
        .prepare_control_image(account, owner_publication_image(&f, 1, 2, 1), |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().install_control_image(changed).unwrap();
    let before = f
        .store
        .mailbox()
        .current_control_image(account)
        .unwrap()
        .unwrap()
        .fingerprint();
    assert!(
        f.store
            .mailbox()
            .select_authority_publications(account, &[&first, &second])
            .is_err()
    );
    assert_eq!(
        f.store
            .mailbox()
            .current_control_image(account)
            .unwrap()
            .unwrap()
            .fingerprint(),
        before
    );
}
