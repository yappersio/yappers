//! Complete closures, rather than generation counters, gate every supersession.
#![allow(clippy::unwrap_used)]
use super::*;
use crate::mailbox::authority::{frozen::FrozenAuthoritySnapshot, publish::signed_snapshot};
use hub_core::{
    codec::CanonicalBytes, hub_card::HubCardUnsigned, mailbox::ticket::DeviceCertificate,
    wire::WireVersion,
};
use hub_store::mailbox::test_support::{Entropy, Fixture, authorize};
use hub_viewbase::ValidatedMailboxAuthority;

fn snapshot(
    f: &Fixture,
    authority: &ValidatedMailboxAuthority,
    device: &DeviceKeyBundle,
    certificate: CanonicalBytes<DeviceCertificate, 262>,
) -> FrozenAuthoritySnapshot {
    let manifest = authority.manifest().unwrap();
    let entry = manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| entry.device_id == device.device_id())
        .unwrap();
    let card = device
        .sign_hub_card(HubCardUnsigned {
            version: WireVersion::new(),
            account_id: f.local.account(),
            rotation_epoch: 1,
            signer_device_id: device.device_id(),
            signer_device_generation: device.generation(),
            signer_public_key: device.signing_key().public_key(),
            iroh_endpoint_id: entry.iroh_endpoint_id,
            route: None,
            manifest_id: manifest.manifest_id,
            manifest_generation: manifest.id_body.generation,
            inline_manifest_proof: None,
            ext: Default::default(),
        })
        .unwrap();
    signed_snapshot(
        f.local.account(),
        manifest,
        &card,
        certificate,
        &governance_pages(authority.operations()).unwrap(),
        device,
    )
    .unwrap()
}
fn root_snapshot(f: &Fixture, authority: &ValidatedMailboxAuthority) -> FrozenAuthoritySnapshot {
    snapshot(
        f,
        authority,
        &f.local.device,
        CanonicalBytes::from_value(&f.local.certificate).unwrap(),
    )
}

#[test]
fn equal_generation_forks_cannot_supersede_before_union_and_a_newer_closure_cannot_regress() {
    let f = Fixture::new();
    let old = root_snapshot(&f, &f.local.authority);
    let x = DeviceKeyBundle::generate(1, &mut Entropy(171)).unwrap();
    let y = DeviceKeyBundle::generate(1, &mut Entropy(181)).unwrap();
    let parents = f.local.authority.governance_heads().to_vec();
    let mut x_operations = f.local.authority.operations().to_vec();
    x_operations.push(authorize(
        &f.local.root,
        &x,
        hub_core::ids::IrohEndpointId::from_bytes([172; 32]),
        parents.clone(),
        2,
    ));
    let mut y_operations = f.local.authority.operations().to_vec();
    y_operations.push(authorize(
        &f.local.root,
        &y,
        hub_core::ids::IrohEndpointId::from_bytes([182; 32]),
        parents,
        2,
    ));
    let x_authority =
        ValidatedMailboxAuthority::validate(f.local.account(), x_operations.clone()).unwrap();
    let y_authority =
        ValidatedMailboxAuthority::validate(f.local.account(), y_operations.clone()).unwrap();
    assert_eq!(
        x_authority.manifest().unwrap().id_body.generation,
        y_authority.manifest().unwrap().id_body.generation
    );
    let x_snapshot = root_snapshot(&f, &x_authority);
    let y_snapshot = root_snapshot(&f, &y_authority);
    assert!(!contains(&x_snapshot, &y_snapshot).unwrap());
    assert!(!contains(&y_snapshot, &x_snapshot).unwrap());
    assert!(!contains(&old, &x_snapshot).unwrap());
    assert!(contains(&x_snapshot, &old).unwrap());
    let mut union = x_operations;
    union.extend(y_operations);
    union.sort_by_key(|operation| operation.unsigned.governance_op_id);
    union.dedup();
    let union = ValidatedMailboxAuthority::validate(f.local.account(), union).unwrap();
    let union = root_snapshot(&f, &union);
    assert!(contains(&union, &x_snapshot).unwrap());
    assert!(contains(&union, &y_snapshot).unwrap());
    assert!(!contains(&x_snapshot, &union).unwrap());
    assert!(!contains(&y_snapshot, &union).unwrap());
}

#[test]
fn rejected_or_unknown_prefixes_never_become_relay_capabilities() {
    let f = Fixture::new();
    let snapshot = root_snapshot(&f, &f.local.authority);
    let mut rejected = snapshot.start().clone();
    rejected.signature = hub_core::wire::Ed25519Signature::from_bytes([0; 64]);
    assert!(
        crate::mailbox::authority::validate_snapshot(
            f.local.account(),
            rejected,
            f.local.authority.operations().to_vec()
        )
        .is_err()
    );
    let mut bytes = hub_core::codec::encode_canonical_body(snapshot.start()).unwrap();
    bytes.extend_from_slice(&[3, 3, 1, 7]);
    let (unknown, future) = hub_core::codec::decode_canonical_body_preserving_unknown::<
        hub_core::mailbox::authority::AccountAuthorityStart,
    >(&bytes)
    .unwrap();
    assert!(future.is_some());
    let error = crate::mailbox::authority::validate_snapshot(
        f.local.account(),
        unknown,
        f.local.authority.operations().to_vec(),
    )
    .err()
    .unwrap();
    assert!(error.is_unknown());
}

#[test]
fn a_relay_cannot_use_another_manifest_or_a_publisher_revoked_in_current_local_authority() {
    use crate::mailbox::authority::{AuthorityPublication, prepare_retained_authority_publication};
    use hub_crypto::mailbox::{MailboxSigningKey, slot_id};
    for revoke in [false, true] {
        let f = Fixture::new();
        let (source, locator) = crate::mailbox::acquisition::tests::fixture::publication(&f);
        let old = snapshot(
            &f,
            &f.local.authority,
            &f.sibling,
            CanonicalBytes::from_value(&f.sibling_certificate).unwrap(),
        );
        let mut operations = f.local.authority.operations().to_vec();
        let operation = if revoke {
            let lanes = hub_core::relationship_smt::RelationshipLaneMap::from_heads(&[]).unwrap();
            f.local
                .root
                .revoke_device_with_lanes(
                    f.sibling.device_id(),
                    f.sibling.generation(),
                    0,
                    None,
                    lanes.root(),
                    None,
                    hub_core::governance::GovernanceRefs::new(
                        f.local.authority.governance_heads().to_vec(),
                    )
                    .unwrap(),
                    2,
                    1,
                )
                .unwrap()
        } else {
            let another = DeviceKeyBundle::generate(1, &mut Entropy(191)).unwrap();
            authorize(
                &f.local.root,
                &another,
                hub_core::ids::IrohEndpointId::from_bytes([192; 32]),
                f.local.authority.governance_heads().to_vec(),
                2,
            )
        };
        operations.push(operation);
        let current = ValidatedMailboxAuthority::validate(f.local.account(), operations).unwrap();
        assert_eq!(
            current.known_revoked(f.sibling.device_id(), f.sibling.generation()),
            revoke
        );
        let prepared = f
            .store
            .mailbox()
            .prepare_control_authority(f.local.account(), current)
            .unwrap();
        f.store
            .mailbox()
            .install_control_authority(prepared)
            .unwrap();
        let signer = MailboxSigningKey::from_seed([60; 32].into());
        let owner = f
            .store
            .mailbox()
            .publication_authority(
                f.local.account(),
                source.id,
                &f.local.device,
                slot_id(signer.public_key(), source.id).unwrap(),
                hub_core::mailbox::records::RecordKind::ACCOUNT_AUTHORITY,
            )
            .unwrap();
        let card = hub_core::codec::decode_canonical_body(old.start().card.as_slice()).unwrap();
        let result = prepare_retained_authority_publication(
            AuthorityPublication {
                ownership: &owner,
                account: f.local.account(),
                manifest: old.authority().manifest().unwrap(),
                card: &card,
                certificate: old.start().publisher.clone(),
                governance: old.governance(),
                store: source.id,
                allocation: f
                    .local
                    .mnemonic
                    .derive_mailbox_root(source.id)
                    .unwrap()
                    .allocation(),
                record_id: [42; 32],
                revision: 100,
                expected_current: Some(source.head.decode().unwrap().record_id),
                slot: &signer,
                seal_key: &locator.seal_key,
            },
            &old,
            &f.local.device,
            &mut Entropy(200),
        );
        assert!(result.is_err());
    }
}
