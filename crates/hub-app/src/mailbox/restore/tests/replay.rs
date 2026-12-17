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
    metadata.ext.newest_backup = (record.backup != 0).then_some(AccountBackupVersion {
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

#[test]
fn floor_003_later_revision_keeps_the_earlier_backup_version() {
    for later in [8, 0] {
        let f = Fixture::new();
        let account = f.local.account();
        let stage = |revision, marker, backup| {
            stage_signed(
                &f,
                Record {
                    source: 0,
                    revision,
                    marker,
                    backup,
                },
                f.local.authority.operations(),
            )
        };
        let first = stage(12, 12, 100);
        let newest = stage(13, 13, later);
        let Fixture {
            directory,
            store,
            local,
            ..
        } = f;
        drop(store);
        let app = crate::HubApp::open(Some(directory.path())).unwrap();
        let read = |job| {
            read_recovery_staged(app.store(), account, job, &local.mnemonic, |_| {
                Some(owner_service().public_key())
            })
            .unwrap()
        };
        let (picked, _, _) = app
            .verify_recovery_fixture(account, vec![read(first), read(newest)], &[], None, |job| {
                Ok(read(job))
            })
            .unwrap();
        assert_eq!(picked, [read(newest).recovery_head()]);
        drop(app);
        let app = crate::HubApp::open(Some(directory.path())).unwrap();
        let journal = app.store().account_backup_adoptions();
        let binding = journal.restore_identity(account).unwrap();
        assert_eq!(
            journal.restore_anchor(binding).unwrap().unwrap().counter,
            100
        );
    }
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
    let first_height = divergent
        .iter()
        .map(|op| op.unsigned.id_body.logical_height)
        .max()
        .unwrap()
        + 1;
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
                first_height + u64::from(marker - 3),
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
            |job| Ok(read(&app, job)),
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
            |job| Ok(read(&app, job)),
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
            |job| Ok(read(&app, job)),
        )
        .unwrap();
    assert!(candidates.is_empty());
    assert!(uncertain);
    drop(app);
    for _ in 0..2 {
        let app = open();
        let (candidates, approved, uncertain) = app
            .verify_recovery_fixture(account, vec![read(&app, replacement)], &[], None, |job| {
                Ok(read(&app, job))
            })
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
            |job| Ok(read(&app, job)),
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
            app.verify_recovery_fixture(
                account,
                Vec::new(),
                std::slice::from_ref(&friend),
                None,
                |_| Ok(opened()),
            )
            .unwrap();
        }
        let (candidates, _, uncertain) = app
            .verify_recovery_fixture(account, vec![opened()], &[friend], None, |_| Ok(opened()))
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

#[test]
fn floor_003_initialized_mailbox_only_removal_excludes_the_publisher() {
    let f = Fixture::new();
    let account = f.local.account();
    stage(&f, [55; 16], false, false);
    let removal = revoke(&f, f.local.device.device_id());
    let removal_id = removal.unsigned.governance_op_id;
    let closure = f
        .local
        .authority
        .operations()
        .iter()
        .cloned()
        .chain([removal])
        .collect();
    let repo = f.store.mailbox();
    let prepared = repo
        .prepare_control_authority(
            account,
            ValidatedMailboxAuthority::validate(account, closure).unwrap(),
        )
        .unwrap();
    repo.install_control_authority(prepared).unwrap();
    assert!(
        !f.store
            .governance()
            .load_page(account, None, 16)
            .unwrap()
            .operations
            .iter()
            .any(|op| op.unsigned.governance_op_id == removal_id)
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
    let read = |job| {
        read_recovery_staged(app.store(), account, job, &local.mnemonic, |_| {
            Some(owner_service().public_key())
        })
        .unwrap()
    };
    let candidate = read([55; 16]);
    let source = candidate.recovery_head().store;
    let (picked, signed, _) = app
        .verify_recovery_fixture(account, vec![candidate], &[], None, |job| Ok(read(job)))
        .unwrap();
    assert!(picked.is_empty());
    assert!(signed.contains(&removal_id));
    drop(app);
    let store = hub_store::Store::open(Some(directory.path())).unwrap();
    assert!(
        store
            .verified_recovery_witness(binding, Some(source))
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .recovery_backup_observation(binding)
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .account_backup_adoptions()
            .restore_anchor(binding)
            .unwrap()
            .is_none()
    );
}

#[test]
fn floor_003_exact_friend_can_restore_with_an_unavailable_secondary_pin() {
    let f = Fixture::new();
    let account = f.local.account();
    stage(&f, [55; 16], false, false);
    let source = Fixture::stores()[0];
    let pin = |store| (store == source).then(|| owner_service().public_key());
    let candidate =
        read_recovery_staged(&f.store, account, [55; 16], &f.local.mnemonic, pin).unwrap();
    let authority = candidate.authority().clone();
    let friend = f
        .store
        .prepare_mailbox_account_restore_history(
            &authority,
            f.local.endpoint.endpoint_id(),
            [23; 32],
        )
        .unwrap();
    let exact_history = friend.governance() == authority.operations();
    assert!(exact_history);
    let prepared =
        prepare_recovery_with_authority(&f.store, account, vec![candidate], authority, pin);
    assert!(prepared.as_ref().is_err_and(RestoreError::control_pending));
    assert!(
        recovery_control_or_friend(prepared, exact_history)
            .unwrap()
            .is_none()
    );
    assert!(
        f.store
            .mailbox()
            .current_control_image(account)
            .unwrap()
            .is_none()
    );
}

#[test]
fn floor_003_reopens_s13_when_only_the_lower_record_is_served_again() {
    let f = Fixture::new();
    let account = f.local.account();
    let stage = |source, revision, marker| {
        stage_signed(
            &f,
            Record {
                source,
                revision,
                marker,
                backup: 8,
            },
            f.local.authority.operations(),
        )
    };
    let old = stage(0, 12, 12);
    let newest = stage(0, 13, 13);
    let independent = stage(1, 1, 21);
    let binding = f
        .store
        .account_backup_adoptions()
        .restore_identity(account)
        .unwrap();
    // The verified download completed before the first promotion write failed.
    f.store
        .remember_opened_recovery_job(binding, newest)
        .unwrap();
    let Fixture {
        directory,
        store,
        local,
        ..
    } = f;
    drop(store);
    let app = crate::HubApp::open(Some(directory.path())).unwrap();
    let read = |job| {
        read_recovery_staged(app.store(), account, job, &local.mnemonic, |_| {
            Some(owner_service().public_key())
        })
        .unwrap()
    };
    let (picked, _, _) = app
        .verify_recovery_fixture(
            account,
            vec![read(old), read(independent)],
            &[],
            None,
            |job| Ok(read(job)),
        )
        .unwrap();
    assert!(!picked.contains(&read(old).recovery_head()));
    assert!(picked.contains(&read(newest).recovery_head()));
    assert!(picked.contains(&read(independent).recovery_head()));
}

#[test]
fn floor_003_pruned_reread_remembers_opened_jobs_and_waits_for_ancestry() {
    for compatible in [false, true] {
        let f = Fixture::new();
        let account = f.local.account();
        let removal = revoke(&f, f.sibling.device_id());
        let removal_id = removal.unsigned.governance_op_id;
        let mut s12 = f.local.authority.operations().to_vec();
        s12.push(removal);
        let mut bridge = if compatible {
            s12.clone()
        } else {
            f.local.authority.operations().to_vec()
        };
        let complete = hub_viewbase::validate_complete_governance(account, &bridge).unwrap();
        let extra = hub_crypto::DeviceKeyBundle::generate(
            1,
            &mut hub_store::mailbox::test_support::Entropy(99),
        )
        .unwrap();
        let height = bridge
            .iter()
            .map(|op| op.unsigned.id_body.logical_height)
            .max()
            .unwrap()
            + 1;
        bridge.push(
            f.local
                .root
                .authorize_device(
                    &extra,
                    hub_core::ids::IrohEndpointId::from_bytes([99; 32]),
                    GovernanceRefs::new(complete.reduction().governance_heads.clone()).unwrap(),
                    height,
                )
                .unwrap(),
        );
        let complete = hub_viewbase::validate_complete_governance(account, &bridge).unwrap();
        let checkpoint =
            hub_viewbase::sign_governance_checkpoint(&f.local.root, &complete).unwrap();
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
        let newest = stage_signed(
            &f,
            Record {
                source: 0,
                revision: 13,
                marker: 13,
                backup: 13,
            },
            &checkpoint,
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
        let binding = app
            .store()
            .account_backup_adoptions()
            .restore_identity(account)
            .unwrap();
        assert!(
            app.store()
                .observe_verified_recovery_head(binding, read(&app, first).recovery_head())
                .unwrap()
        );
        assert!(
            app.verify_recovery_fixture(
                account,
                vec![read(&app, first), read(&app, newest)],
                &[],
                None,
                |job| Ok(read(&app, job)),
            )
            .is_err()
        );
        assert_eq!(app.store().opened_recovery_jobs(binding).unwrap().len(), 2);
        drop(app);
        for _ in 0..2 {
            let app = open();
            assert!(
                app.verify_recovery_fixture(
                    account,
                    vec![read(&app, newest)],
                    &[],
                    None,
                    |job| Ok(read(&app, job)),
                )
                .is_err()
            );
            assert!(
                app.store()
                    .account_backup_adoptions()
                    .restore_anchor(binding)
                    .unwrap()
                    .is_none()
            );
        }
        let app = open();
        let bridge = ValidatedGovernanceClosure::validate(account, bridge).unwrap();
        let result = app.verify_recovery_fixture(
            account,
            vec![read(&app, newest)],
            &[bridge],
            None,
            |job| Ok(read(&app, job)),
        );
        if !compatible {
            if let Ok((picked, approved, _)) = result {
                assert!(picked.is_empty());
                assert!(approved.contains(&removal_id));
            }
            continue;
        }
        let (picked, approved, _) = result.unwrap();
        assert_eq!(picked, [read(&app, newest).recovery_head()]);
        assert!(approved.contains(&removal_id));
        let chosen = app
            .store()
            .verified_recovery_witness(binding, None)
            .unwrap()
            .unwrap();
        let verified = hub_viewbase::validate_complete_governance(account, &chosen).unwrap();
        let heads = verified.reduction().governance_heads.clone();
        let height = chosen
            .iter()
            .map(|op| op.unsigned.id_body.logical_height)
            .max()
            .unwrap()
            + 1;
        let restored = hub_crypto::DeviceKeyBundle::generate(
            1,
            &mut hub_store::mailbox::test_support::Entropy(97),
        )
        .unwrap();
        let signed = local
            .root
            .authorize_device(
                &restored,
                hub_core::ids::IrohEndpointId::from_bytes([97; 32]),
                GovernanceRefs::new(heads.clone()).unwrap(),
                height,
            )
            .unwrap();
        let holder_dir = tempfile::tempdir().unwrap();
        let holder = hub_store::Store::open(Some(holder_dir.path())).unwrap();
        holder
            .governance()
            .merge_closure(&checkpoint, &heads)
            .unwrap();
        holder.governance().append(&signed, &heads).unwrap();
    }
}
