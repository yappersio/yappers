//! Authenticated backup histories remain distinct from encrypted mailbox candidates.
use super::*;

fn binding(f: &Fixture) -> RecoveryHistoryBinding {
    RecoveryHistoryBinding {
        claimant: f.local.endpoint.endpoint_id(),
        nonce: [218; 32],
    }
}
fn history(f: &Fixture) -> hub_store::VerifiedAccountRestoreHistory {
    f.store
        .prepare_mailbox_account_restore_history(
            &f.local.authority,
            f.local.endpoint.endpoint_id(),
            [218; 32],
        )
        .unwrap()
}
fn select(
    f: &Fixture,
    sources: RestoreHistorySources,
) -> Result<SelectedRestoreHistory, RestoreError> {
    select_restore_history(
        &f.store,
        f.local.account(),
        sources,
        false,
        binding(f),
        |_| Some(owner_service().public_key()),
    )
}

#[test]
fn complete_backup_only_history_has_no_mailbox_control_or_fabricated_friend_snapshot() {
    let f = Fixture::new();
    let original = history(&f);
    let before = f.store.persisted_rows_fingerprint().unwrap();
    let selected = select(
        &f,
        RestoreHistorySources {
            mailbox: Vec::new(),
            histories: vec![original],
        },
    )
    .unwrap();
    assert!(selected.control.is_none());
    assert!(selected.history.friend_snapshot().is_none());
    assert_eq!(
        selected.history.governance(),
        f.local.authority.operations()
    );
    assert_eq!(f.store.persisted_rows_fingerprint().unwrap(), before);
}

#[test]
fn mailbox_and_backup_selection_prepares_both_capabilities_without_installing_either() {
    let f = Fixture::new();
    stage(&f, [219; 16], false, false);
    let candidate = read_recovery_staged(
        &f.store,
        f.local.account(),
        [219; 16],
        &f.local.mnemonic,
        |_| Some(owner_service().public_key()),
    )
    .unwrap();
    let before = f.store.persisted_rows_fingerprint().unwrap();
    let selected = select(
        &f,
        RestoreHistorySources {
            mailbox: vec![candidate],
            histories: vec![history(&f)],
        },
    )
    .unwrap();
    assert!(selected.control.is_some());
    assert_eq!(selected.history.snapshot().nonce, [218; 32]);
    assert_eq!(f.store.persisted_rows_fingerprint().unwrap(), before);
}

#[test]
fn a_foreign_backup_or_an_empty_gathered_set_is_not_a_local_activation_selection() {
    let f = Fixture::new();
    let foreign = f
        .store
        .prepare_mailbox_account_restore_history(
            &f.peer.authority,
            f.local.endpoint.endpoint_id(),
            [218; 32],
        )
        .unwrap();
    let before = f.store.persisted_rows_fingerprint().unwrap();
    assert!(matches!(
        select(
            &f,
            RestoreHistorySources {
                mailbox: Vec::new(),
                histories: vec![foreign]
            }
        ),
        Err(RestoreError::Sources)
    ));
    assert!(matches!(
        select(
            &f,
            RestoreHistorySources {
                mailbox: Vec::new(),
                histories: Vec::new()
            }
        ),
        Err(RestoreError::Sources)
    ));
    assert_eq!(f.store.persisted_rows_fingerprint().unwrap(), before);
}

#[test]
fn a_backup_revocation_of_the_record_publisher_blocks_both_selection_capabilities() {
    let f = Fixture::new();
    stage(&f, [220; 16], false, false);
    let candidate = read_recovery_staged(
        &f.store,
        f.local.account(),
        [220; 16],
        &f.local.mnemonic,
        |_| Some(owner_service().public_key()),
    )
    .unwrap();
    let mut operations = f.local.authority.operations().to_vec();
    let height = operations
        .iter()
        .map(|operation| operation.unsigned.id_body.logical_height)
        .max()
        .unwrap()
        + 1;
    operations.push(
        f.local
            .root
            .revoke_device_with_lanes(
                f.local.device.device_id(),
                1,
                0,
                None,
                hub_core::wire::SparseMerkleRoot::from_bytes([0; 32]),
                None,
                hub_core::governance::GovernanceRefs::new(
                    f.local.authority.governance_heads().to_vec(),
                )
                .unwrap(),
                height,
                1,
            )
            .unwrap(),
    );
    let current = ValidatedMailboxAuthority::validate(f.local.account(), operations).unwrap();
    let backup = f
        .store
        .prepare_mailbox_account_restore_history(
            &current,
            f.local.endpoint.endpoint_id(),
            [218; 32],
        )
        .unwrap();
    let before = f.store.persisted_rows_fingerprint().unwrap();
    assert!(matches!(
        select(
            &f,
            RestoreHistorySources {
                mailbox: vec![candidate],
                histories: vec![backup]
            }
        ),
        Err(RestoreError::ResetRequired)
    ));
    assert_eq!(f.store.persisted_rows_fingerprint().unwrap(), before);
}

#[test]
fn a_same_account_history_for_another_attempt_is_left_out_of_selection() {
    let f = Fixture::new();
    let other_attempt = f
        .store
        .prepare_mailbox_account_restore_history(
            &f.local.authority,
            f.peer.endpoint.endpoint_id(),
            [219; 32],
        )
        .unwrap();
    let selected = select(
        &f,
        RestoreHistorySources {
            mailbox: Vec::new(),
            histories: vec![other_attempt, history(&f)],
        },
    )
    .unwrap();
    assert_eq!(
        selected.history.snapshot().claimant_endpoint_id,
        f.local.endpoint.endpoint_id()
    );
    assert_eq!(selected.history.snapshot().nonce, [218; 32]);
}

/// RS-1: one unusable friend history (here another account's) is left out; the agreeing
/// history still selects, so a single bad answer never aborts the restore. With the mailbox's
/// publisher revoked, the friends' history alone still selects, without the mailbox control.
#[test]
fn an_unusable_friend_history_is_left_out_and_friends_alone_still_select() {
    let f = Fixture::new();
    let foreign = f
        .store
        .prepare_mailbox_account_restore_history(
            &f.peer.authority,
            f.local.endpoint.endpoint_id(),
            [218; 32],
        )
        .unwrap();
    let selected = select(
        &f,
        RestoreHistorySources {
            mailbox: Vec::new(),
            histories: vec![foreign, history(&f)],
        },
    )
    .unwrap();
    assert!(selected.control.is_none());
    assert_eq!(
        selected.history.governance(),
        f.local.authority.operations()
    );
}
