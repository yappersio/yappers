//! C4b: a mailbox that serves an older recovery record than the one the account's sibling
//! locator names is refused; the named record and anything newer stand.
use super::*;
use hub_core::{
    account_backup::AccountBackupVersion,
    governance::{GovernanceEnvelope, GovernanceRefs},
    wire::SparseMerkleRoot,
};
use hub_viewbase::ValidatedGovernanceClosure;

struct Record {
    source: usize,
    revision: u64,
    marker: u8,
    backup: u64,
}

fn stage_signed(f: &Fixture, record: Record, history: &[GovernanceEnvelope]) -> [u8; 16] {
    let account = f.local.account();
    let store = Fixture::stores()[record.source];
    let authority = ValidatedMailboxAuthority::validate(account, history.to_vec()).unwrap();
    let mut metadata = RecoveryMetadata {
        mailbox: CanonicalBytes::from_value(&owner_image(f, 1, 1, 1)).unwrap(),
        manifest: BoundedBytes::new(encode_canonical_body(authority.manifest().unwrap()).unwrap())
            .unwrap(),
        governance_heads: BoundedVec::new(
            authority
                .governance_heads()
                .iter()
                .map(|id| id.into_bytes())
                .collect(),
        )
        .unwrap(),
        contacts: BoundedVec::new(Vec::new()).unwrap(),
        ext: Default::default(),
    };
    metadata.ext.newest_backup = Some(AccountBackupVersion {
        counter: record.backup,
        author_device_id: f.local.device.device_id(),
    });
    let pages = vec![
        CanonicalBytes::from_value(&GovernancePage {
            index: 0,
            operations: BoundedVec::new(
                authority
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
    let slot = MailboxSigningKey::from_seed([60 + record.source as u8; 32].into());
    let root = f.local.mnemonic.derive_mailbox_root(store).unwrap();
    let zero = Ed25519Signature::from_bytes([0; 64]);
    let mut head = RecordHead {
        kind: RecordKind::RECOVERY,
        revision: record.revision,
        record_id: [record.marker; 32],
        page_count: 1,
        total_bytes: 1,
        digest: [0; 32],
        plaintext_hash: [0; 32],
        publisher_slot: slot_id(slot.public_key(), store).unwrap(),
        expected_current: None,
        signature: zero,
        ext: Default::default(),
    };
    let start = f
        .local
        .device
        .sign_mailbox_recovery_start(
            account,
            store,
            &head,
            RecoveryStart {
                metadata: BoundedBytes::new(encode_canonical_body(&metadata).unwrap()).unwrap(),
                governance_pages: summary.pages,
                governance_bytes: summary.bytes,
                governance_digest: summary.digest,
                publisher: CanonicalBytes::from_value(&f.local.certificate).unwrap(),
                signature: zero,
                ext: Default::default(),
            },
        )
        .unwrap();
    let mut plaintext = Vec::new();
    write_recovery_stream(&start, &pages, &mut plaintext).unwrap();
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
    let job = [record.marker; 16];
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
    job
}

fn revoke(f: &Fixture, device: hub_core::ids::DeviceId) -> GovernanceEnvelope {
    f.local
        .root
        .revoke_device_with_lanes(
            device,
            1,
            0,
            None,
            SparseMerkleRoot::from_bytes([0; 32]),
            None,
            GovernanceRefs::new(f.local.authority.governance_heads().to_vec()).unwrap(),
            2,
            1,
        )
        .unwrap()
}

#[tokio::test(start_paused = true)]
async fn floor_003_signed_reread_keeps_s12_and_retries_refuse_the_divergent_s13() {
    let f = Fixture::new();
    let account = f.local.account();
    let removal = revoke(&f, f.sibling.device_id());
    let removal_id = removal.unsigned.governance_op_id;
    let genesis = f.local.authority.operations().to_vec();
    let mut s12 = genesis.clone();
    s12.push(removal);
    let mut divergent = genesis;
    let mut parents = f.local.authority.governance_heads().to_vec();
    for marker in 3..=5u8 {
        let extra = hub_crypto::DeviceKeyBundle::generate(
            1,
            &mut hub_store::mailbox::test_support::Entropy(marker),
        )
        .unwrap();
        let operation = f
            .local
            .root
            .authorize_device(
                &extra,
                hub_core::ids::IrohEndpointId::from_bytes([marker; 32]),
                GovernanceRefs::new(parents).unwrap(),
                u64::from(marker),
            )
            .unwrap();
        parents = vec![operation.unsigned.governance_op_id];
        divergent.push(operation);
    }
    assert!(divergent.len() > s12.len());
    let first = stage_signed(
        &f,
        Record {
            source: 0,
            revision: 12,
            marker: 12,
            backup: 12,
        },
        &s12,
    );
    let old = stage_signed(
        &f,
        Record {
            source: 0,
            revision: 11,
            marker: 11,
            backup: 100,
        },
        &divergent,
    );
    let replacement = stage_signed(
        &f,
        Record {
            source: 0,
            revision: 13,
            marker: 13,
            backup: 101,
        },
        &divergent,
    );
    let other = stage_signed(
        &f,
        Record {
            source: 1,
            revision: 1,
            marker: 21,
            backup: 8,
        },
        &s12,
    );
    let fork = stage_signed(
        &f,
        Record {
            source: 0,
            revision: 12,
            marker: 14,
            backup: 102,
        },
        &s12,
    );
    let Fixture {
        directory,
        store,
        local,
        ..
    } = f;
    drop(store);
    let open = || crate::HubApp::open(Some(directory.path())).unwrap();
    let read = |app: &crate::HubApp, job| {
        read_recovery_staged(app.store(), account, job, &local.mnemonic, |_| {
            Some(owner_service().public_key())
        })
        .unwrap()
    };
    let app = open();
    let journal = app.store().account_backup_adoptions();
    let binding = journal.restore_identity(account).unwrap();
    let floor = read(&app, first).recovery_head();
    crate::account_restore::sibling_locator::floor_tests::seed_fixture_floor(
        &app, &local, binding, floor,
    )
    .await;
    let (candidates, approved, uncertain) = app
        .verify_recovery_fixture(
            account,
            vec![read(&app, first), read(&app, old), read(&app, other)],
            &[],
            None,
        )
        .unwrap();
    assert!(candidates.contains(&floor));
    assert!(approved.contains(&removal_id));
    assert!(uncertain);
    assert_eq!(
        journal.restore_anchor(binding).unwrap().unwrap().counter,
        12
    );
    // Fault in the final observation of S. A later successful read of S12
    // cannot make it eligible in this pass; T can still provide control.
    let (candidates, _, uncertain) = app
        .verify_recovery_fixture(
            account,
            vec![read(&app, first), read(&app, other)],
            &[],
            Some(floor.store),
        )
        .unwrap();
    assert_eq!(candidates, [read(&app, other).recovery_head()]);
    assert!(uncertain);
    // The divergent higher observation must fail now and after reopening.
    let (candidates, _, uncertain) = app
        .verify_recovery_fixture(
            account,
            vec![read(&app, first), read(&app, replacement)],
            &[],
            None,
        )
        .unwrap();
    assert!(candidates.is_empty());
    assert!(uncertain);
    drop(app);
    for _ in 0..2 {
        let app = open();
        let (candidates, approved, uncertain) = app
            .verify_recovery_fixture(account, vec![read(&app, replacement)], &[], None)
            .unwrap();
        assert!(candidates.is_empty());
        assert!(approved.contains(&removal_id));
        assert!(uncertain);
        assert_eq!(
            app.store()
                .account_backup_adoptions()
                .restore_anchor(binding)
                .unwrap()
                .unwrap()
                .counter,
            12
        );
    }
    let app = open();
    let (candidates, approved, uncertain) = app
        .verify_recovery_fixture(
            account,
            vec![read(&app, first), read(&app, fork), read(&app, other)],
            &[],
            None,
        )
        .unwrap();
    assert_eq!(candidates, [read(&app, other).recovery_head()]);
    assert!(approved.contains(&removal_id));
    assert!(uncertain);
    assert!(
        app.store()
            .verified_recovery_head_refuses(binding, floor)
            .unwrap()
    );
    assert_eq!(
        app.store()
            .account_backup_adoptions()
            .restore_anchor(binding)
            .unwrap()
            .unwrap()
            .counter,
        12
    );
}

#[test]
fn floor_003_revoked_publisher_cannot_raise_either_floor_in_both_arrival_orders() {
    for friend_first in [false, true] {
        let f = Fixture::new();
        let account = f.local.account();
        let mut revoked = f.local.authority.operations().to_vec();
        revoked.push(revoke(&f, f.local.device.device_id()));
        let friend = ValidatedGovernanceClosure::validate(account, revoked).unwrap();
        let raw = stage_signed(
            &f,
            Record {
                source: 0,
                revision: 13,
                marker: 13,
                backup: 101,
            },
            f.local.authority.operations(),
        );
        let Fixture {
            directory,
            store,
            local,
            ..
        } = f;
        drop(store);
        let app = crate::HubApp::open(Some(directory.path())).unwrap();
        let binding = app
            .store()
            .account_backup_adoptions()
            .restore_identity(account)
            .unwrap();
        let opened = || {
            read_recovery_staged(app.store(), account, raw, &local.mnemonic, |_| {
                Some(owner_service().public_key())
            })
            .unwrap()
        };
        let head = opened().recovery_head();
        if friend_first {
            app.verify_recovery_fixture(account, Vec::new(), std::slice::from_ref(&friend), None)
                .unwrap();
        }
        let (candidates, _, uncertain) = app
            .verify_recovery_fixture(account, vec![opened()], &[friend], None)
            .unwrap();
        assert!(candidates.is_empty());
        assert!(uncertain);
        drop(app);
        let app = crate::HubApp::open(Some(directory.path())).unwrap();
        assert!(
            app.store()
                .verified_recovery_witness(binding, Some(head.store))
                .unwrap()
                .is_none()
        );
        assert!(
            !app.store()
                .verified_recovery_head_refuses(
                    binding,
                    SiblingLocatorRecoveryHead {
                        revision: 12,
                        ..head
                    }
                )
                .unwrap()
        );
        assert!(
            app.store()
                .account_backup_adoptions()
                .restore_anchor(binding)
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn an_old_recovery_record_a_mailbox_serves_is_refused() {
    let f = Fixture::new();
    stage(&f, [214; 16], false, false);
    let candidate = read_recovery_staged(
        &f.store,
        f.local.account(),
        [214; 16],
        &f.local.mnemonic,
        |_| Some(owner_service().public_key()),
    )
    .unwrap();
    let binding = f
        .store
        .account_backup_adoptions()
        .restore_identity(f.local.account())
        .unwrap();
    let head = candidate.recovery_head();
    assert!(
        !f.store
            .verified_recovery_head_refuses(binding, head)
            .unwrap()
    );
    assert!(
        f.store
            .observe_verified_recovery_head(binding, head)
            .unwrap()
    );
    assert!(
        !f.store
            .verified_recovery_head_refuses(binding, head)
            .unwrap()
    );
    let fork = SiblingLocatorRecoveryHead {
        record_id: [0xee; 32],
        ..head
    };
    assert!(
        f.store
            .verified_recovery_head_refuses(binding, fork)
            .unwrap()
    );
    assert!(
        !f.store
            .observe_verified_recovery_head(binding, fork)
            .unwrap()
    );
    assert!(
        f.store
            .verified_recovery_head_refuses(binding, head)
            .unwrap()
    );
    let newer = SiblingLocatorRecoveryHead {
        revision: head.revision + 1,
        ..fork
    };
    assert!(
        f.store
            .observe_verified_recovery_head(binding, newer)
            .unwrap()
    );
    assert!(
        f.store
            .verified_recovery_head_refuses(binding, head)
            .unwrap()
    );
    assert!(
        !f.store
            .verified_recovery_head_refuses(binding, newer)
            .unwrap()
    );
}
