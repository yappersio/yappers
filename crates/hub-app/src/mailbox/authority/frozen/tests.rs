//! A restart replicates the original signed snapshot, never the renewed live route.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::mailbox::{
    acquisition::tests::fixture::publication,
    authority::{AuthorityPublication, prepare_retained_authority_publication},
};
use hub_crypto::mailbox::{MailboxSigningKey, slot_id};
use hub_store::mailbox::{
    restore::PublicationInput,
    test_support::{Entropy, Fixture},
};

#[test]
fn a_frozen_authority_snapshot_reopens_and_reseals_the_same_plaintext_for_another_store() {
    let f = Fixture::new();
    let account = f.local.account();
    let (source, locator) = publication(&f);
    let service = source.id;
    let slot = source.head.decode().unwrap().publisher_slot;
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
    f.store
        .mailbox()
        .persist_publication(PublicationInput {
            ownership: &ownership,
            account,
            store: service,
            job: [41; 16],
            head: source.head.clone(),
            recovery_seed: None,
            pages: &source.pages,
            retire_previous_day: 0,
            now_ms: 1000,
        })
        .unwrap();
    let reopened = f
        .store
        .mailbox()
        .durable_publication(account, [41; 16])
        .unwrap()
        .unwrap();
    assert!(
        open_source(
            account,
            service,
            &source.head.decode().unwrap(),
            &[99; 32],
            |index| Ok(source.pages[index as usize].clone())
        )
        .is_err()
    );
    let reopened = f
        .store
        .mailbox()
        .record_authority_snapshot(
            &reopened,
            u64::from(f.local.manifest().id_body.generation),
            locator.seal_key,
        )
        .unwrap();
    let snapshot = read(&f.store, &reopened).unwrap();
    let target = Fixture::stores()[1];
    let signer = MailboxSigningKey::from_seed([61; 32].into());
    let ownership = f
        .store
        .mailbox()
        .publication_authority(
            account,
            target,
            &f.local.device,
            slot_id(signer.public_key(), target).unwrap(),
            RecordKind::ACCOUNT_AUTHORITY,
        )
        .unwrap();
    let card: HubCard = decode_canonical_body(snapshot.start().card.as_slice()).unwrap();
    let prepared = prepare_retained_authority_publication(
        AuthorityPublication {
            ownership: &ownership,
            account,
            manifest: snapshot.authority().manifest().unwrap(),
            card: &card,
            certificate: snapshot.start().publisher.clone(),
            governance: snapshot.governance(),
            store: target,
            allocation: f
                .local
                .mnemonic
                .derive_mailbox_root(target)
                .unwrap()
                .allocation(),
            record_id: [42; 32],
            revision: 100,
            expected_current: None,
            slot: &signer,
            seal_key: &locator.seal_key,
        },
        &snapshot,
        &f.local.device,
        &mut Entropy(50),
    )
    .unwrap();
    assert_eq!(
        prepared.head().plaintext_hash,
        source.head.decode().unwrap().plaintext_hash
    );
    assert_ne!(prepared.pages(), source.pages.as_slice());
    assert_eq!(prepared.head().revision, 100);
    assert_ne!(
        prepared.head().record_id,
        source.head.decode().unwrap().record_id
    );
    let durable = prepared
        .persist(&f.store, account, target, [42; 16], 1001)
        .unwrap();
    let second = read(&f.store, &durable).unwrap();
    assert_eq!(
        encode_canonical_body(second.start()).unwrap(),
        encode_canonical_body(snapshot.start()).unwrap()
    );
    assert!(second.governance() == snapshot.governance());
    assert_eq!(
        second.authority().fingerprint(),
        snapshot.authority().fingerprint()
    );
    assert_eq!(
        encode_canonical_body(second.authority().manifest().unwrap())
            .unwrap()
            .as_slice(),
        snapshot.start().manifest.as_slice()
    );

    // A current slot can copy another active account device's already signed
    // prefix. Unknown even prefix fields must survive byte-exact in that copy.
    let mut card = card.unsigned.clone();
    card.signer_device_id = f.sibling.device_id();
    card.signer_device_generation = f.sibling.generation();
    card.signer_public_key = f.sibling.signing_key().public_key();
    card.iroh_endpoint_id = f
        .local
        .manifest()
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| entry.device_id == f.sibling.device_id())
        .unwrap()
        .iroh_endpoint_id;
    let card = f.sibling.sign_hub_card(card).unwrap();
    let mut start = snapshot.start().clone();
    start.card =
        hub_core::bounded::BoundedBytes::new(encode_canonical_body(&card).unwrap()).unwrap();
    start.publisher = hub_core::codec::CanonicalBytes::from_value(&f.sibling_certificate).unwrap();
    let mut exact = encode_canonical_body(&start).unwrap();
    exact.extend_from_slice(&[3, 20, 1, 17]);
    let start = f
        .sibling
        .sign_mailbox_account_authority_start(decode_canonical_body(&exact).unwrap())
        .unwrap();
    let (start, authority) =
        validate_snapshot(account, start, snapshot.authority().operations().to_vec()).unwrap();
    let future = FrozenAuthoritySnapshot {
        start,
        governance: snapshot.governance().to_vec(),
        authority,
    };
    let receiving = Fixture::new();
    let _ = publication(&receiving);
    let ownership = receiving
        .store
        .mailbox()
        .publication_authority(
            account,
            target,
            &receiving.local.device,
            slot_id(signer.public_key(), target).unwrap(),
            RecordKind::ACCOUNT_AUTHORITY,
        )
        .unwrap();
    let prepared = prepare_retained_authority_publication(
        AuthorityPublication {
            ownership: &ownership,
            account,
            manifest: future.authority().manifest().unwrap(),
            card: &card,
            certificate: future.start().publisher.clone(),
            governance: future.governance(),
            store: target,
            allocation: f
                .local
                .mnemonic
                .derive_mailbox_root(target)
                .unwrap()
                .allocation(),
            record_id: [43; 32],
            revision: future.start().revision,
            expected_current: None,
            slot: &signer,
            seal_key: &locator.seal_key,
        },
        &future,
        &f.local.device,
        &mut Entropy(60),
    )
    .unwrap();
    let durable = prepared
        .persist(&receiving.store, account, target, [43; 16], 1002)
        .unwrap();
    let copied = read(&receiving.store, &durable).unwrap();
    assert_eq!(
        encode_canonical_body(copied.start()).unwrap(),
        encode_canonical_body(future.start()).unwrap()
    );
    assert!(!copied.start().ext.unknown.is_empty());
}
