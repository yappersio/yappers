//! Real recovery publisher pages remain usable after reopening, without resealing or changing their seed.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use hub_core::{bounded::BoundedVec, mailbox::authority::GovernancePage};
use hub_store::mailbox::test_support::{Entropy, Fixture, owner_image, owner_service};
#[test]
fn recovery_publication_is_frozen_before_any_record_put_and_reopens_exactly() {
    let f = Fixture::new();
    let account = f.local.account();
    let service = Fixture::stores()[0];
    let metadata = RecoveryMetadata {
        mailbox: CanonicalBytes::from_value(&owner_image(&f, 1, 1, 1)).unwrap(),
        manifest: BoundedBytes::new(encode_canonical_body(f.local.manifest()).unwrap()).unwrap(),
        governance_heads: BoundedVec::new(
            f.local
                .authority
                .governance_heads()
                .iter()
                .map(|id| id.into_bytes())
                .collect(),
        )
        .unwrap(),
        contacts: BoundedVec::new(Vec::new()).unwrap(),
        retired: BoundedVec::new(Vec::new()).unwrap(),
        ext: Default::default(),
    };
    let governance = vec![
        CanonicalBytes::from_value(&GovernancePage {
            index: 0,
            operations: BoundedVec::new(
                f.local
                    .authority
                    .operations()
                    .iter()
                    .map(|op| CanonicalBytes::from_value(op).unwrap())
                    .collect(),
            )
            .unwrap(),
            last: true,
            ext: Default::default(),
        })
        .unwrap(),
    ];
    let slot = MailboxSigningKey::from_seed([60; 32].into());
    let root = f.local.mnemonic.derive_mailbox_root(service).unwrap();
    let image = f
        .store
        .mailbox()
        .prepare_control_image(account, metadata.mailbox.decode().unwrap(), |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().install_control_image(image).unwrap();
    let ownership = f
        .store
        .mailbox()
        .publication_authority(
            account,
            service,
            &f.local.device,
            slot_id(slot.public_key(), service).unwrap(),
            RecordKind::RECOVERY,
        )
        .unwrap();
    let prepare = |entropy| {
        prepare_recovery_publication(
            RecoveryPublication {
                ownership: &ownership,
                account,
                metadata: &metadata,
                governance: &governance,
                certificate: CanonicalBytes::from_value(&f.local.certificate).unwrap(),
                store: service,
                allocation: root.allocation(),
                service_pin: owner_service().public_key(),
                record_id: [40; 32],
                revision: 1,
                expected_current: None,
                slot: &slot,
                recipient: root.recovery_encryption().public_key(),
            },
            &f.local.device,
            &mut Entropy(entropy),
        )
        .unwrap()
    };
    let prepared = prepare(41);
    assert!(prepared.head().kind == RecordKind::RECOVERY);
    assert!(
        f.store
            .mailbox()
            .durable_publication(account, [42; 16])
            .unwrap()
            .is_none()
    );
    let ready = prepared
        .persist(&f.store, account, service, [42; 16], 1000, None)
        .unwrap();
    let exact =
        encode_canonical_body(&f.store.mailbox().publication_page(&ready, 0).unwrap()).unwrap();
    assert_eq!(
        f.store
            .mailbox()
            .publication_page(&ready, 0)
            .unwrap()
            .page
            .as_slice(),
        prepared.pages()[0]
    );
    assert!(
        prepare(43)
            .persist(&f.store, account, service, [42; 16], 1100, None)
            .is_err()
    );
    drop(ready);
    drop(prepared);
    let path = f.directory.path().to_owned();
    drop(f.store);
    let reopened = hub_store::Store::open(Some(&path)).unwrap();
    let ready = reopened
        .mailbox()
        .durable_publication(account, [42; 16])
        .unwrap()
        .unwrap();
    assert_eq!(
        encode_canonical_body(&reopened.mailbox().publication_page(&ready, 0).unwrap()).unwrap(),
        exact
    );
    let candidate = read_recovery_staged(&reopened, account, [42; 16], &f.local.mnemonic, |_| {
        Some(owner_service().public_key())
    })
    .unwrap();
    assert_eq!(
        candidate.authority().fingerprint(),
        f.local.authority.fingerprint()
    );
}
