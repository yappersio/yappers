//! Abandon through the public restore entry point clears private mailbox state in the same commit.
use super::*;
use crate::mailbox::{
    schema as mailbox_schema,
    test_support::{Fixture, TestAccount, owner_image_for, owner_service},
};
use hub_core::{
    codec::CanonicalBytes,
    mailbox::{
        ids::{SlotId, StoreId},
        records::{RecordHead, RecordKind},
    },
};
fn install(store: &Store, account: &TestAccount) {
    let delta = store
        .governance()
        .prepare_full_closure(
            account.authority.operations(),
            account.authority.governance_heads(),
        )
        .unwrap();
    store.governance().apply_prepared(&delta).unwrap();
    let authority = store
        .mailbox()
        .prepare_control_authority(account.account(), account.authority.clone())
        .unwrap();
    store
        .mailbox()
        .install_control_authority(authority)
        .unwrap();
    let state = owner_image_for(
        &account.mnemonic,
        &account.root,
        &account.certificate,
        1,
        1,
        1,
    );
    let image = store
        .mailbox()
        .prepare_control_image(account.account(), state, |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    store.mailbox().install_control_image(image).unwrap();
}
fn stage(store: &Store, account: hub_core::ids::AccountId, marker: u8) {
    let bytes = vec![marker; 100];
    let head = CanonicalBytes::from_value(&RecordHead {
        kind: RecordKind::RECOVERY,
        revision: 1,
        record_id: [marker; 32],
        page_count: 1,
        total_bytes: bytes.len() as u32,
        digest: hub_crypto::mailbox::record_digest([bytes.as_slice()]).unwrap(),
        plaintext_hash: [marker; 32],
        publisher_slot: SlotId::from_bytes([marker; 16]),
        expected_current: None,
        signature: hub_core::wire::Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    })
    .unwrap();
    store
        .mailbox()
        .begin_record_download(
            account,
            account,
            StoreId::from_bytes([1; 16]),
            [marker; 16],
            head,
            true,
            1000,
        )
        .unwrap();
    store
        .mailbox()
        .stage_record_page(account, [marker; 16], 0, &bytes, 1000)
        .unwrap();
}
pub(super) fn has_budget(
    store: &Store,
    account: hub_core::ids::AccountId,
    attempt: [u8; 16],
) -> bool {
    let read = store.database().begin_read().unwrap();
    read.open_table(mailbox_schema::MAILBOX_ACQUISITION_BUDGETS)
        .unwrap()
        .get(
            [&[2][..], account.as_bytes(), account.as_bytes(), &attempt]
                .concat()
                .as_slice(),
        )
        .unwrap()
        .is_some()
}
fn scene() -> (tempfile::TempDir, Store, Fixture) {
    let f = Fixture::with_accounts(40, 80, false);
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let (pending, _, _) = staged_restore(&store, 40);
    let account = pending.status().account_id;
    assert_eq!(account, f.local.account());
    let attempt = crate::mailbox::acquisition::recovery_attempt(&pending.nonce());
    store
        .mailbox()
        .reserve_acquisition_bytes(
            account,
            account,
            crate::mailbox::acquisition::AcquisitionMode::ExplicitRecovery(attempt),
            1000,
            1,
        )
        .unwrap();
    assert!(has_budget(&store, account, attempt));
    install(&store, &f.local);
    install(&store, &f.peer);
    stage(&store, account, 111);
    stage(&store, f.peer.account(), 112);
    (dir, store, f)
}
#[test]
fn abandonment_clears_committed_control_and_downloads_without_erasing_another_account() {
    let (dir, store, f) = scene();
    let account = f.local.account();
    assert!(
        store
            .mailbox()
            .current_control_image(account)
            .unwrap()
            .is_some()
    );
    store.abandon_account_restore().unwrap();
    assert!(!has_budget(
        &store,
        account,
        crate::mailbox::acquisition::recovery_attempt(&[40; 32])
    ));
    assert!(store.pending_account_restore().unwrap().is_none());
    assert!(
        store
            .mailbox()
            .current_control_image(account)
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .mailbox()
            .record_progress(account, [111; 16])
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .mailbox()
            .staged_record_page(account, [111; 16], 0)
            .is_err()
    );
    assert!(
        store
            .mailbox()
            .current_control_image(f.peer.account())
            .unwrap()
            .is_some()
    );
    assert!(
        store
            .mailbox()
            .record_progress(f.peer.account(), [112; 16])
            .unwrap()
            .is_some()
    );
    drop(store);
    let reopened = Store::open(Some(dir.path())).unwrap();
    assert!(
        reopened
            .mailbox()
            .current_control_image(account)
            .unwrap()
            .is_none()
    );
    assert!(
        reopened
            .mailbox()
            .current_control_image(f.peer.account())
            .unwrap()
            .is_some()
    );
    let read = reopened.database().begin_read().unwrap();
    assert!(
        read.open_table(mailbox_schema::MAILBOX_RESTORE_PAGES)
            .unwrap()
            .get(
                [
                    account.as_bytes().as_slice(),
                    &[111; 16],
                    &0_u32.to_be_bytes()
                ]
                .concat()
                .as_slice()
            )
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_failed_abandonment_commit_keeps_the_journal_control_and_staging_recoverable() {
    let (dir, store, f) = scene();
    let account = f.local.account();
    FAIL_BEFORE_ABANDON_COMMIT.with(|fail| fail.set(true));
    assert!(store.abandon_account_restore().is_err());
    assert!(store.pending_account_restore().unwrap().is_some());
    assert!(has_budget(
        &store,
        account,
        crate::mailbox::acquisition::recovery_attempt(&[40; 32])
    ));
    assert!(
        store
            .mailbox()
            .current_control_image(account)
            .unwrap()
            .is_some()
    );
    assert!(
        store
            .mailbox()
            .staged_record_page(account, [111; 16], 0)
            .is_ok()
    );
    drop(store);
    let reopened = Store::open(Some(dir.path())).unwrap();
    assert!(reopened.vault().has_any_records().unwrap());
    assert!(
        reopened
            .mailbox()
            .current_control_image(account)
            .unwrap()
            .is_some()
    );
    reopened.abandon_account_restore().unwrap();
    assert!(reopened.pending_account_restore().unwrap().is_none());
    assert!(
        reopened
            .mailbox()
            .current_control_image(account)
            .unwrap()
            .is_none()
    );
    assert!(
        reopened
            .mailbox()
            .current_control_image(f.peer.account())
            .unwrap()
            .is_some()
    );
}
