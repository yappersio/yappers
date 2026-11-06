//! Root activation history shares the gathered-publisher gate without control effects.
use super::*;
use hub_core::ids::IrohEndpointId;

fn binding(f: &Fixture) -> RecoveryHistoryBinding {
    RecoveryHistoryBinding {
        claimant: f.local.endpoint.endpoint_id(),
        nonce: [212; 32],
    }
}

fn candidate(f: &Fixture) -> RecoveryCandidate {
    stage(f, [213; 16], false, false);
    read_recovery_staged(
        &f.store,
        f.local.account(),
        [213; 16],
        &f.local.mnemonic,
        |_| Some(owner_service().public_key()),
    )
    .unwrap()
}

#[test]
fn data_only_selection_retains_exact_history_without_a_friend_snapshot_or_any_install() {
    let f = Fixture::new();
    let candidate = candidate(&f);
    let before = f.store.persisted_rows_fingerprint().unwrap();
    let history = prepare_recovery_history(
        &f.store,
        f.local.account(),
        &[candidate],
        &[],
        false,
        binding(&f),
    )
    .unwrap();
    assert_eq!(history.snapshot().account_id, f.local.account());
    assert_eq!(
        history.snapshot().claimant_endpoint_id,
        f.local.endpoint.endpoint_id()
    );
    assert_eq!(history.snapshot().nonce, [212; 32]);
    assert_eq!(&history.snapshot().manifest, f.local.manifest());
    assert_eq!(history.governance(), f.local.authority.operations());
    assert!(history.friend_snapshot().is_none());
    assert_eq!(f.store.persisted_rows_fingerprint().unwrap(), before);
}

#[test]
fn neutral_history_cannot_bypass_gathered_revocation_or_declared_lost_reset() {
    let f = Fixture::new();
    let candidate = candidate(&f);
    let mut operations = f.local.authority.operations().to_vec();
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
                f.local
                    .authority
                    .operations()
                    .iter()
                    .map(|operation| operation.unsigned.id_body.logical_height)
                    .max()
                    .unwrap()
                    + 1,
                1,
            )
            .unwrap(),
    );
    let gathered = ValidatedMailboxAuthority::validate(f.local.account(), operations).unwrap();
    let before = f.store.persisted_rows_fingerprint().unwrap();
    assert!(matches!(
        prepare_recovery_history(
            &f.store,
            f.local.account(),
            std::slice::from_ref(&candidate),
            &[gathered],
            false,
            binding(&f)
        ),
        Err(RestoreError::ResetRequired)
    ));
    assert!(matches!(
        prepare_recovery_history(
            &f.store,
            f.local.account(),
            &[candidate],
            &[],
            true,
            binding(&f)
        ),
        Err(RestoreError::ResetRequired)
    ));
    assert_eq!(f.store.persisted_rows_fingerprint().unwrap(), before);
}

#[test]
fn local_binding_and_foreign_account_fail_without_mutating_staging() {
    let f = Fixture::new();
    let candidate = candidate(&f);
    let before = f.store.persisted_rows_fingerprint().unwrap();
    assert!(
        prepare_recovery_history(
            &f.store,
            f.peer.account(),
            std::slice::from_ref(&candidate),
            &[],
            false,
            binding(&f)
        )
        .is_err()
    );
    assert!(
        prepare_recovery_history(
            &f.store,
            f.local.account(),
            std::slice::from_ref(&candidate),
            &[],
            false,
            RecoveryHistoryBinding {
                claimant: IrohEndpointId::from_bytes([0; 32]),
                nonce: [212; 32]
            }
        )
        .is_err()
    );
    assert!(
        prepare_recovery_history(
            &f.store,
            f.local.account(),
            &[candidate],
            &[],
            false,
            RecoveryHistoryBinding {
                claimant: f.local.endpoint.endpoint_id(),
                nonce: [0; 32]
            }
        )
        .is_err()
    );
    assert_eq!(f.store.persisted_rows_fingerprint().unwrap(), before);
}

#[test]
fn revoked_source_contributes_governance_but_current_sibling_supplies_recovery_control() {
    let f = Fixture::new();
    let old = candidate(&f);
    stage_by(
        &f,
        [214; 16],
        false,
        false,
        &f.sibling,
        &f.sibling_certificate,
    );
    let current = read_recovery_staged(
        &f.store,
        f.local.account(),
        [214; 16],
        &f.local.mnemonic,
        |_| Some(owner_service().public_key()),
    )
    .unwrap();
    let mut operations = f.local.authority.operations().to_vec();
    let height = operations
        .iter()
        .map(|op| op.unsigned.id_body.logical_height)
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
    let authority = ValidatedMailboxAuthority::validate(f.local.account(), operations).unwrap();
    let prepared = prepare_recovery(
        &f.store,
        f.local.account(),
        vec![old, current],
        std::slice::from_ref(&authority),
        false,
        |_| Some(owner_service().public_key()),
    )
    .unwrap();
    prepared.commit(&f.store).unwrap();
    let installed = f
        .store
        .mailbox()
        .load_control_authority(f.local.account(), f.local.account())
        .unwrap()
        .unwrap();
    assert!(installed.known_revoked(f.local.device.device_id(), 1));
    assert_eq!(installed.operations(), authority.operations());
    let old = f
        .store
        .mailbox()
        .record_progress(f.local.account(), [213; 16])
        .unwrap()
        .unwrap();
    let current = f
        .store
        .mailbox()
        .record_progress(f.local.account(), [214; 16])
        .unwrap()
        .unwrap();
    use hub_core::mailbox::storage_types::client_restore::RecordDownloadState;
    assert_ne!(old.row().state, RecordDownloadState::INSTALLED);
    assert_eq!(current.row().state, RecordDownloadState::INSTALLED);
}
