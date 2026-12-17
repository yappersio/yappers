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

impl crate::HubApp {
    // Transfer a real encrypted record to a words-only profile without its sender's identity.
    pub(crate) fn stage_words_record(&self, f: &Fixture, revision: u8) -> [u8; 16] {
        let job = stage_signed(
            f,
            Record {
                source: 0,
                revision: revision.into(),
                marker: revision,
                backup: 0,
            },
            f.local.authority.operations(),
        );
        self.copy_staged_job(f, job);
        job
    }

    fn copy_staged_job(&self, f: &Fixture, job: [u8; 16]) {
        let account = f.local.account();
        let (progress, pages) = f.store.mailbox().staged_record_pages(account, job).unwrap();
        let repo = self.store().mailbox();
        repo.begin_record_download(
            account,
            account,
            progress.row().store,
            job,
            progress.row().head.clone(),
            true,
            1000,
        )
        .unwrap();
        for (i, page) in pages.iter().enumerate() {
            repo.stage_record_page(account, job, i as u32, page, 1000)
                .unwrap();
        }
        repo.complete_record_download(account, job).unwrap();
    }
}

#[test]
fn floor_003_record_order_is_preserved_without_a_locator() {
    for (reverse, interrupted) in [(false, false), (true, false), (false, true), (true, true)] {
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
        let low = stage(11, 1, 100);
        let high = stage(12, 2, 8);
        let (first, last) = if reverse { (low, high) } else { (high, low) };
        let binding = f
            .store
            .account_backup_adoptions()
            .restore_identity(account)
            .unwrap();
        if interrupted {
            f.store
                .remember_opened_recovery_job(binding, first)
                .unwrap();
            f.store.remember_opened_recovery_job(binding, last).unwrap();
        }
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
        let candidates = if interrupted {
            vec![]
        } else {
            vec![read(first), read(last)]
        };
        let (picked, _, uncertain) = app
            .verify_recovery_fixture(account, candidates, &[], None, |job| Ok(read(job)))
            .unwrap();
        assert_eq!(picked, [read(high).recovery_head()]);
        drop(app);
        let store = hub_store::Store::open(Some(directory.path())).unwrap();
        assert_eq!(
            store
                .account_backup_adoptions()
                .restore_anchor(binding)
                .unwrap()
                .unwrap()
                .counter,
            if reverse { 100 } else { 8 }
        );
        assert_eq!(uncertain, !reverse);
    }
}

#[test]
fn floor_003_conflicts_survive_offline_signing_and_yield_to_a_descendant() {
    conflict_retry(true);
}
#[test]
fn floor_003_offline_fork_cannot_be_signed_by_an_ancestor() {
    conflict_retry(false);
}

fn conflict_retry(locator: bool) {
    let f = Fixture::new();
    let account = f.local.account();
    let mut history = f.local.authority.operations().to_vec();
    let friend = ValidatedGovernanceClosure::validate(account, history.clone()).unwrap();
    history.push(revoke(&f, f.sibling.device_id()));
    let stage = |revision, marker| {
        stage_signed(
            &f,
            Record {
                source: 0,
                revision,
                marker,
                backup: if revision == 12 { 100 } else { 8 },
            },
            &history,
        )
    };
    let left = stage(12, 12);
    let right = stage(12, 14);
    let descendant = stage(13, 13);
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
    let id = app
        .store()
        .account_backup_adoptions()
        .restore_identity(account)
        .unwrap();
    let mut first = vec![read(&app, right)];
    if locator {
        app.store()
            .observe_verified_recovery_head(id, read(&app, left).recovery_head())
            .unwrap();
    } else {
        first.push(read(&app, left));
    }
    let (picked, _, uncertain) = app
        .verify_recovery_fixture(account, first, &[], None, |job| Ok(read(&app, job)))
        .unwrap();
    assert!(picked.is_empty() && uncertain);
    assert!(
        app.store()
            .account_backup_adoptions()
            .restore_anchor(id)
            .unwrap()
            .is_none()
    );
    drop(app);
    if !locator {
        let app = open();
        assert!(
            app.verify_recovery_fixture(account, vec![], &[friend], None, |job| Ok(read(
                &app, job
            )))
            .is_err(),
            "an ancestor cannot authorize conflicting heads"
        );
    }
    let app = open();
    let (picked, _, _) = app
        .verify_recovery_fixture(account, vec![read(&app, descendant)], &[], None, |job| {
            Ok(read(&app, job))
        })
        .unwrap();
    assert_eq!(picked, [read(&app, descendant).recovery_head()]);
    assert!(!app.store().verified_locator_conflicts(id).unwrap());
    assert!(app.store().opened_recovery_jobs(id).unwrap().is_empty());
    assert_eq!(
        app.store()
            .account_backup_adoptions()
            .restore_anchor(id)
            .unwrap()
            .unwrap()
            .counter,
        8
    );
}

#[test]
fn floor_003_maintenance_keeps_interrupted_initialized_evidence_until_settlement() {
    let f = Fixture::new();
    let account = f.local.account();
    let stage = |source, marker| {
        stage_signed(
            &f,
            Record {
                source,
                revision: 12,
                marker,
                backup: 0,
            },
            f.local.authority.operations(),
        )
    };
    let pending = stage(0, 12);
    let id = f
        .store
        .account_backup_adoptions()
        .restore_identity(account)
        .unwrap();
    for _ in 0..2 {
        f.store.remember_opened_recovery_job(id, pending).unwrap();
    }
    f.store
        .mailbox()
        .cleanup_record_downloads(account, 86_402_000, Default::default())
        .unwrap();
    let other = stage(1, 21);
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
    };
    let (picked, _, _) = app
        .verify_recovery_fixture(account, vec![read(other).unwrap()], &[], None, |job| {
            read(job).map_err(|_| hub_store::AccountRestoreJournalReason::MailboxUnavailable)
        })
        .unwrap();
    assert_eq!(picked.len(), 2);
    let repo = app.store().mailbox();
    let progress = repo.record_progress(account, pending).unwrap().unwrap();
    assert!(progress.complete());
    assert_eq!(progress.row().ext.references, None);
    repo.cleanup_record_downloads(account, 86_403_000, Default::default())
        .unwrap();
    assert!(repo.record_progress(account, pending).unwrap().is_none());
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
    signed_reread(true).await;
    signed_reread(false).await;
}

async fn signed_reread(with_locator: bool) {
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
    if with_locator {
        crate::account_restore::sibling_locator::floor_tests::seed_fixture_floor(
            &app, &local, binding, floor,
        )
        .await;
    }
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
    pruned_reread(false, false);
    pruned_reread(false, true);
}

#[test]
fn floor_003_only_the_offline_friend_had_the_removal() {
    pruned_reread(true, false);
    pruned_reread(true, true);
}

#[test]
fn floor_003_unavailable_floor_does_not_reopen_the_same_backlog_for_a_second_store() {
    let f = Fixture::new();
    let account = f.local.account();
    let stage = |source, marker| {
        stage_signed(
            &f,
            Record {
                source,
                revision: u64::from(marker),
                marker,
                backup: u64::from(100 - marker),
            },
            f.local.authority.operations(),
        )
    };
    let healthy = stage(1, 90);
    let waiting: Vec<_> = (1..=8).map(|marker| stage(0, marker)).collect();
    let Fixture {
        directory,
        store,
        local,
        ..
    } = f;
    drop(store);
    let read = |app: &crate::HubApp, job| {
        read_recovery_staged(app.store(), account, job, &local.mnemonic, |_| {
            Some(owner_service().public_key())
        })
        .unwrap()
    };
    let mut reopened = 0;
    for &job in &waiting {
        let app = crate::HubApp::open(Some(directory.path())).unwrap();
        let pending = read(&app, job);
        let source = pending.recovery_head().store;
        let (chosen, _, uncertain) = app
            .verify_recovery_fixture(
                account,
                vec![pending, read(&app, healthy)],
                &[],
                Some(source),
                |job| {
                    reopened += 1;
                    Ok(read(&app, job))
                },
            )
            .unwrap();
        assert!(uncertain);
        assert_eq!(chosen, [read(&app, healthy).recovery_head()]);
    }
    assert_eq!(reopened, 0);
    let app = crate::HubApp::open(Some(directory.path())).unwrap();
    let (chosen, _, _) = app
        .verify_recovery_fixture(account, vec![], &[], None, |job| {
            reopened += 1;
            Ok(read(&app, job))
        })
        .unwrap();
    assert_eq!(chosen, [read(&app, waiting[7]).recovery_head()]);
    assert_eq!(reopened, waiting.len());
    let journal = app.store().account_backup_adoptions();
    let id = journal.restore_identity(account).unwrap();
    assert_eq!(journal.restore_anchor(id).unwrap().unwrap().counter, 99);
    assert!(app.store().opened_recovery_jobs(id).unwrap().is_empty());
}

#[test]
fn floor_003_failed_two_read_retries_charge_new_records_once() {
    let measure = |n: u8| {
        let f = Fixture::new();
        let account = f.local.account();
        let mut bridge = f.local.authority.operations().to_vec();
        let removed = revoke(&f, f.sibling.device_id());
        bridge.push(removed);
        let prior = ValidatedGovernanceClosure::validate(account, bridge.clone()).unwrap();
        let extra = hub_crypto::DeviceKeyBundle::generate(
            1,
            &mut hub_store::mailbox::test_support::Entropy(52),
        )
        .unwrap();
        bridge.push(
            f.local
                .root
                .authorize_device(
                    &extra,
                    hub_core::ids::IrohEndpointId::from_bytes([52; 32]),
                    GovernanceRefs::new(
                        prior
                            .complete_governance()
                            .reduction()
                            .governance_heads
                            .clone(),
                    )
                    .unwrap(),
                    3,
                )
                .unwrap(),
        );
        let complete = hub_viewbase::validate_complete_governance(account, &bridge).unwrap();
        let checkpoint =
            hub_viewbase::sign_governance_checkpoint(&f.local.root, &complete).unwrap();
        let jobs: Vec<_> = (1..=2 * n)
            .map(|marker| {
                stage_signed(
                    &f,
                    Record {
                        source: 0,
                        revision: marker.into(),
                        marker,
                        backup: 0,
                    },
                    &checkpoint,
                )
            })
            .collect();
        let Fixture {
            directory,
            store,
            local,
            ..
        } = f;
        drop(store);
        let mut visits = 0;
        let mut bytes = 0;
        let mut peak = 0;
        for pair in jobs.chunks_exact(2) {
            let app = crate::HubApp::open(Some(directory.path())).unwrap();
            let mut live = 0;
            let mut read = |job| {
                visits += 1;
                live += 1;
                bytes += app
                    .store()
                    .mailbox()
                    .record_progress(account, job)
                    .unwrap()
                    .unwrap()
                    .row()
                    .received_bytes;
                read_recovery_staged(app.store(), account, job, &local.mnemonic, |_| {
                    Some(owner_service().public_key())
                })
                .unwrap()
            };
            let fresh = vec![read(pair[0]), read(pair[1])];
            assert!(
                app.verify_recovery_fixture(
                    account,
                    fresh,
                    std::slice::from_ref(&prior),
                    None,
                    |job| Ok(read(job))
                )
                .is_err()
            );
            peak = peak.max(live);
        }
        eprintln!("{n} two-read retries: {visits} streams, {bytes} bytes, {peak} peak candidates");
        (visits, bytes, peak)
    };
    let (visits, bytes, peak) = measure(4);
    let (twice, larger, max) = measure(8);
    assert!(twice <= 2 * visits + 2 && larger <= bytes * 21 / 10 && max <= peak + 1);
}

fn pruned_reread(friend_only: bool, compatible: bool) {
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
    let checkpoint = hub_viewbase::sign_governance_checkpoint(&f.local.root, &complete).unwrap();
    let first = (!friend_only).then(|| {
        stage_signed(
            &f,
            Record {
                source: 0,
                revision: 12,
                marker: 12,
                backup: 12,
            },
            &s12,
        )
    });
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
    let words_dir = tempfile::tempdir().unwrap();
    if friend_only {
        let app = crate::HubApp::open(Some(words_dir.path())).unwrap();
        app.import_account(
            &f.local.mnemonic.expose_words(),
            crate::InitialVaultProtector::Password(&hub_crypto::VaultPassword::new(
                "J9 offline removal",
            )),
        )
        .unwrap();
        app.copy_staged_job(&f, newest);
    }
    let Fixture {
        directory,
        store,
        local,
        ..
    } = f;
    drop(store);
    let directory = if friend_only { words_dir } else { directory };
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
    let mut inputs = Vec::new();
    let mut friends = Vec::new();
    if let Some(first) = first {
        let first = read(&app, first);
        app.store()
            .observe_verified_recovery_head(binding, first.recovery_head())
            .unwrap();
        inputs.push(first);
    } else {
        friends.push(ValidatedGovernanceClosure::validate(account, s12).unwrap());
    }
    inputs.push(read(&app, newest));
    assert!(
        app.verify_recovery_fixture(account, inputs, &friends, None, |job| Ok(read(&app, job)),)
            .is_err()
    );
    assert_eq!(
        app.store().opened_recovery_jobs(binding).unwrap().len(),
        if friend_only { 1 } else { 2 }
    );
    if !friend_only {
        assert!(app.account_restore_freshness_uncertain());
    }
    drop(app);
    for _ in 0..2 {
        let app = open();
        assert!(
            app.verify_recovery_fixture(account, vec![read(&app, newest)], &[], None, |job| Ok(
                read(&app, job)
            ),)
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
    let result =
        app.verify_recovery_fixture(account, vec![read(&app, newest)], &[bridge], None, |job| {
            Ok(read(&app, job))
        });
    if !compatible {
        if let Ok((picked, approved, _)) = result {
            assert!(picked.is_empty());
            assert!(approved.contains(&removal_id));
        }
        return;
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
