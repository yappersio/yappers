//! Real signed encrypted recovery keeps exact future evidence and rejects gathered publisher revocation.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBytes, encode_canonical_body},
    mailbox::{
        authority::GovernancePage,
        record_stream::{governance_summary, write_recovery_stream},
        records::{
            RecordHead, RecoveryContactState, RecoveryContactSummary, RetiredContact,
            RetiredContactState,
        },
    },
    wire::{Ed25519Signature, WireVersion},
};
use hub_crypto::mailbox::{MailboxSigningKey, seal_recovery_pages, slot_id};
use hub_store::mailbox::test_support::{Fixture, owner_image, owner_service};
mod history_sources;
mod root;
mod selection;
fn stage(f: &Fixture, job: [u8; 16], trailing: bool, critical_contact: bool) {
    stage_by(
        f,
        job,
        trailing,
        critical_contact,
        &f.local.device,
        &f.local.certificate,
    );
}
fn stage_by(
    f: &Fixture,
    job: [u8; 16],
    trailing: bool,
    critical_contact: bool,
    device: &hub_crypto::DeviceKeyBundle,
    certificate: &hub_core::mailbox::ticket::DeviceCertificate,
) {
    let account = f.local.account();
    let store = Fixture::stores()[0];
    let owner = owner_image(f, 1, 1, 1);
    let mut summary = encode_canonical_body(&RecoveryContactSummary {
        peer: f.peer.account(),
        name: BoundedBytes::new(b"Peer".to_vec()).unwrap(),
        bootstrap: None,
        state: RecoveryContactState::ACTIVE,
        ext: Default::default(),
    })
    .unwrap();
    summary.extend_from_slice(if critical_contact {
        &[3, 3, 1, 9]
    } else {
        &[3, 2, 1, 9]
    });
    let metadata = RecoveryMetadata {
        mailbox: CanonicalBytes::from_value(&owner).unwrap(),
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
        contacts: BoundedVec::new(vec![
            CanonicalBytes::from_bytes_preserving_unknown(summary).unwrap(),
        ])
        .unwrap(),
        retired: BoundedVec::new(vec![
            CanonicalBytes::from_value(&RetiredContact {
                account: f.peer.account(),
                grant_revision: 2,
                state: RetiredContactState::BLOCKED,
                ext: Default::default(),
            })
            .unwrap(),
        ])
        .unwrap(),
        ext: Default::default(),
    };
    let pages = vec![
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
    let summary = governance_summary(&pages).unwrap();
    let slot = MailboxSigningKey::from_seed([60; 32].into());
    let root = f.local.mnemonic.derive_mailbox_root(store).unwrap();
    let zero = Ed25519Signature::from_bytes([0; 64]);
    let mut head = RecordHead {
        kind: RecordKind::RECOVERY,
        revision: 1,
        record_id: [71; 32],
        page_count: 1,
        total_bytes: 1,
        digest: [0; 32],
        plaintext_hash: [0; 32],
        publisher_slot: slot_id(slot.public_key(), store).unwrap(),
        expected_current: None,
        signature: zero,
        ext: Default::default(),
    };
    let start = device
        .sign_mailbox_recovery_start(
            account,
            store,
            &head,
            RecoveryStart {
                metadata: BoundedBytes::new(encode_canonical_body(&metadata).unwrap()).unwrap(),
                governance_pages: summary.pages,
                governance_bytes: summary.bytes,
                governance_digest: summary.digest,
                publisher: CanonicalBytes::from_value(certificate).unwrap(),
                signature: zero,
                ext: Default::default(),
            },
        )
        .unwrap();
    let mut plaintext = Vec::new();
    write_recovery_stream(&start, &pages, &mut plaintext).unwrap();
    if trailing {
        plaintext.push(0);
    }
    let sealed = seal_recovery_pages(
        root.recovery_encryption().public_key(),
        store,
        &head.record_id,
        &plaintext,
        &[72; 32],
    )
    .unwrap();
    head.page_count = sealed.page_count;
    head.total_bytes = sealed.total_bytes;
    head.digest = sealed.digest;
    head.plaintext_hash = sealed.plaintext_hash;
    let head = slot
        .sign_record_head(store, root.allocation(), head)
        .unwrap();
    f.store
        .mailbox()
        .begin_record_download(
            account,
            account,
            store,
            job,
            CanonicalBytes::from_value(&head).unwrap(),
            true,
            1000,
        )
        .unwrap();
    for (index, page) in sealed.pages.iter().enumerate() {
        f.store
            .mailbox()
            .stage_record_page(account, job, index as u32, page, 1000)
            .unwrap();
    }
    f.store
        .mailbox()
        .complete_record_download(account, job)
        .unwrap();
}
#[test]
fn complete_paged_recovery_installs_components_and_exact_contact_retirement_evidence_atomically() {
    let f = Fixture::new();
    stage(&f, [1; 16], false, false);
    assert!(
        f.store
            .mailbox()
            .current_control_image(f.local.account())
            .unwrap()
            .is_none()
    );
    let candidate = read_recovery_staged(
        &f.store,
        f.local.account(),
        [1; 16],
        &f.local.mnemonic,
        |_| Some(owner_service().public_key()),
    )
    .unwrap();
    let prepared = prepare_recovery(
        &f.store,
        f.local.account(),
        vec![candidate],
        &[],
        false,
        |_| Some(owner_service().public_key()),
    )
    .unwrap();
    prepared.commit(&f.store).unwrap();
    assert!(
        f.store
            .mailbox()
            .current_control_image(f.local.account())
            .unwrap()
            .is_some()
    );
    let evidence = f
        .store
        .mailbox()
        .recovered_evidence(f.local.account(), None, 64)
        .unwrap();
    assert_eq!(evidence.entries.len(), 2);
    match &evidence.entries[0] {
        hub_store::mailbox::restore::RecoveredEvidence::Contact(row) => {
            assert!(row.summary.as_bytes().ends_with(&[3, 2, 1, 9]))
        }
        _ => unreachable!(),
    }
    assert!(
        f.store
            .mailbox()
            .record_progress(f.local.account(), [1; 16])
            .unwrap()
            .unwrap()
            .row()
            .state
            == hub_core::mailbox::storage_types::client_restore::RecordDownloadState::INSTALLED
    );
}
#[test]
fn unknown_signed_contact_child_remains_exact_without_contact_permission() {
    let f = Fixture::new();
    stage(&f, [2; 16], false, true);
    let candidate = read_recovery_staged(
        &f.store,
        f.local.account(),
        [2; 16],
        &f.local.mnemonic,
        |_| Some(owner_service().public_key()),
    )
    .unwrap();
    prepare_recovery(
        &f.store,
        f.local.account(),
        vec![candidate],
        &[],
        false,
        |_| Some(owner_service().public_key()),
    )
    .unwrap()
    .commit(&f.store)
    .unwrap();
    let evidence = f
        .store
        .mailbox()
        .recovered_evidence(f.local.account(), None, 64)
        .unwrap();
    match &evidence.entries[0] {
        hub_store::mailbox::restore::RecoveredEvidence::Contact(row) => assert!(matches!(
            row.summary.decode(),
            Err(CanonicalWireError::Unknown(_))
        )),
        _ => unreachable!(),
    }
}
#[test]
fn authenticated_trailing_plaintext_never_installs_and_keeps_raw_staging() {
    let f = Fixture::new();
    stage(&f, [3; 16], true, false);
    assert!(
        read_recovery_staged(
            &f.store,
            f.local.account(),
            [3; 16],
            &f.local.mnemonic,
            |_| Some(owner_service().public_key())
        )
        .is_err()
    );
    assert!(
        f.store
            .mailbox()
            .staged_record_page(f.local.account(), [3; 16], 0)
            .is_ok()
    );
    assert!(
        f.store
            .mailbox()
            .current_control_image(f.local.account())
            .unwrap()
            .is_none()
    );
}
#[test]
fn gathered_publisher_revocation_requires_fresh_secret_reconciliation() {
    use hub_core::{
        governance::{DeviceRevokedWithLanesPayload, GovernanceActionPayload, GovernanceRefs},
        governance::{
            GovernanceActionKind, GovernanceOpIdBody, GovernanceUnsigned, derive_governance_op_id,
        },
        wire::SparseMerkleRoot,
    };
    let f = Fixture::new();
    stage(&f, [4; 16], false, false);
    let candidate = read_recovery_staged(
        &f.store,
        f.local.account(),
        [4; 16],
        &f.local.mnemonic,
        |_| Some(owner_service().public_key()),
    )
    .unwrap();
    let body = GovernanceOpIdBody {
        version: WireVersion::new(),
        account_id: f.local.account(),
        parents: GovernanceRefs::new(f.local.authority.governance_heads().to_vec()).unwrap(),
        logical_height: 2,
        action_kind: GovernanceActionKind::REVOKE_WITH_LANES,
        action_schema_version: 1,
        action_payload: GovernanceActionPayload::new(
            encode_canonical_body(&DeviceRevokedWithLanesPayload {
                version: WireVersion::new(),
                device_id: f.local.device.device_id(),
                device_generation: 1,
                frozen_seq: 0,
                frozen_head: None,
                relationship_lane_map_root: SparseMerkleRoot::from_bytes([0; 32]),
                room_lane_map_root: None,
                ext: hub_core::governance::DeviceRevokedExt {
                    revoked_at_ms: Some(1),
                    ..Default::default()
                },
            })
            .unwrap(),
        )
        .unwrap(),
        ext: Default::default(),
    };
    let operation = f
        .local
        .root
        .sign_mailbox_governance(GovernanceUnsigned {
            version: WireVersion::new(),
            governance_op_id: derive_governance_op_id(&body).unwrap(),
            id_body: body,
        })
        .unwrap();
    let mut operations = f.local.authority.operations().to_vec();
    operations.push(operation);
    let gathered = ValidatedMailboxAuthority::validate(f.local.account(), operations).unwrap();
    assert!(matches!(
        prepare_recovery(
            &f.store,
            f.local.account(),
            vec![candidate],
            &[gathered],
            false,
            |_| Some(owner_service().public_key())
        ),
        Err(RestoreError::ResetRequired)
    ));
    assert!(
        f.store
            .mailbox()
            .current_control_image(f.local.account())
            .unwrap()
            .is_none()
    );
}
