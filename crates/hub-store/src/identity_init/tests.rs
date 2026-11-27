use hub_core::{
    bounded::BoundedString,
    codec::encode_canonical_body,
    governance::GovernanceRefs,
    ids::{AccountId, IrohEndpointId, PairingSessionId},
    limits::DIRECT_ADDRESS_STRING_BYTES,
    manifest::{GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes},
    manifest_authority::{
        ManifestAuthorityBindingUnsigned, ManifestAuthorityCarrier, ManifestAuthorityCommitment,
        ManifestAuthoritySubject,
    },
    pairing::{
        PairingApproverChallenge, PairingDirectAddresses, PairingPreAuthorizationTranscript,
        PairingRelayUrls, PairingSessionOffer,
    },
    wire::{PairingMode, PairingNonce, WireVersion},
};
#[cfg(windows)]
use hub_crypto::create_pairing_authorization_proposal;
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
    VaultPassword, VaultRecord, VaultRecordKind,
};
use hub_viewbase::validate_complete_governance;

use super::*;

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const OTHER_MNEMONIC: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

#[test]
fn future_authorization_journal_is_read_only_and_retained_across_restart() {
    use hub_core::codec::UnknownPart;
    let directory = tempfile::tempdir().unwrap();
    let (mut identity, _) = identity(10);
    identity.authorization.unsigned.id_body.ext = postcard::from_bytes(&[3, 3, 1, 0xa5]).unwrap();
    identity.authorization.unsigned.governance_op_id =
        hub_core::governance::derive_governance_op_id(&identity.authorization.unsigned.id_body)
            .unwrap();
    let wire = JournalWire {
        version: 1,
        root_vault: identity.root_vault.encode().unwrap(),
        device_vault: identity.device_vault.encode().unwrap(),
        authorization: postcard::to_allocvec(&identity.authorization).unwrap(),
    };
    let mut encoded = JOURNAL_MAGIC.to_vec();
    encoded.extend_from_slice(&postcard::to_allocvec(&wire).unwrap());
    {
        let store = Store::open(Some(directory.path())).unwrap();
        stage_journal(store.data_dir(), &encoded).unwrap();
    }
    for _ in 0..2 {
        let error = Store::open(Some(directory.path()))
            .err()
            .expect("future journal is unavailable");
        assert!(
            matches!(
                error,
                StoreError::UnknownBody(UnknownPart::CriticalField(3))
            ),
            "{error:?}"
        );
        assert_eq!(error.failure_kind(), crate::StoreFailureKind::Other);
        assert_eq!(
            super::read_identity_file_for_test(&directory.path().join(JOURNAL_FILE)),
            encoded
        );
    }
}

#[test]
fn initial_identity_installs_vaults_and_authority_across_restart() {
    let directory = tempfile::tempdir().unwrap();
    let (identity, account_id) = identity(10);
    let operation_id = identity.authorization.unsigned.governance_op_id;
    let manifest_id;
    {
        let store = Store::open(Some(directory.path())).unwrap();
        let manifest = store.install_initial_identity(&identity).unwrap();
        manifest_id = manifest.manifest_id;
        assert!(!directory.path().join(JOURNAL_FILE).exists());
        assert_vaults(&store, account_id);
        assert_eq!(
            store.governance().frontier(account_id).unwrap(),
            vec![operation_id]
        );
        assert_eq!(
            store
                .manifests()
                .get_trusted(account_id, manifest_id)
                .unwrap(),
            Some(manifest.clone())
        );
        let local = store.local_identity().unwrap().unwrap();
        let device = manifest.id_body.active_devices.as_slice().first().unwrap();
        assert_eq!(local.account_id(), account_id);
        assert_eq!(local.device_id(), device.device_id);
        assert_eq!(local.device_generation(), device.device_generation);
        assert_eq!(local.governance_op_id(), operation_id);
        assert_eq!(local.manifest_id(), manifest_id);
        assert_eq!(local.iroh_endpoint_id(), device.iroh_endpoint_id);
    }
    let reopened = Store::open(Some(directory.path())).unwrap();
    assert_vaults(&reopened, account_id);
    assert_eq!(
        reopened.governance().frontier(account_id).unwrap(),
        vec![operation_id]
    );
    assert!(
        reopened
            .manifests()
            .get_trusted(account_id, manifest_id)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        reopened.local_identity().unwrap().unwrap().manifest_id(),
        manifest_id
    );
}

#[test]
fn restart_recovers_after_only_root_vault_was_published() {
    let directory = tempfile::tempdir().unwrap();
    let (identity, account_id) = identity(30);
    let operation_id = identity.authorization.unsigned.governance_op_id;
    {
        let store = Store::open(Some(directory.path())).unwrap();
        stage_journal(store.data_dir(), &encode_journal(&identity).unwrap()).unwrap();
        ensure_vault(&store, &identity.root_vault).unwrap();
        assert!(
            store
                .vault()
                .load(VaultKey::new(account_id, VaultRecordKind::Device))
                .is_err()
        );
    }
    let recovered = Store::open(Some(directory.path())).unwrap();
    assert!(!directory.path().join(JOURNAL_FILE).exists());
    assert_vaults(&recovered, account_id);
    assert_eq!(
        recovered.governance().frontier(account_id).unwrap(),
        vec![operation_id]
    );
}

#[test]
fn conflicting_initial_identity_fails_before_writing_journal() {
    let directory = tempfile::tempdir().unwrap();
    let (first, account_id) = identity(50);
    let (second, second_account) = identity(70);
    assert_eq!(second_account, account_id);
    let store = Store::open(Some(directory.path())).unwrap();
    store.install_initial_identity(&first).unwrap();
    assert!(matches!(
        store.install_initial_identity(&second),
        Err(StoreError::IdentityInitConflict)
    ));
    assert!(!directory.path().join(JOURNAL_FILE).exists());
}

#[test]
fn initialized_data_directory_rejects_a_different_account() {
    let directory = tempfile::tempdir().unwrap();
    let (first, first_account) = identity(72);
    let (second, second_account) = identity_with_mnemonic(82, OTHER_MNEMONIC);
    assert_ne!(first_account, second_account);
    let store = Store::open(Some(directory.path())).unwrap();
    store.install_initial_identity(&first).unwrap();
    assert!(matches!(
        store.install_initial_identity(&second),
        Err(StoreError::IdentityInitConflict)
    ));
    assert_eq!(
        store.local_identity().unwrap().unwrap().account_id(),
        first_account
    );
    assert!(!directory.path().join(JOURNAL_FILE).exists());
}

#[test]
fn corrupted_local_identity_marker_blocks_restart() {
    let directory = tempfile::tempdir().unwrap();
    let (identity, _) = identity(84);
    {
        let store = Store::open(Some(directory.path())).unwrap();
        store.install_initial_identity(&identity).unwrap();
    }
    let path = directory.path().join(marker::MARKER_FILE);
    let mut encoded = std::fs::read(&path).unwrap();
    let last = encoded.last_mut().unwrap();
    *last ^= 0xff;
    std::fs::write(path, encoded).unwrap();
    assert!(matches!(
        Store::open(Some(directory.path())),
        Err(StoreError::IdentityInitCorrupt(_))
    ));
}

/// A higher leading marker version is a newer app's data: the open asks for an update and
/// leaves it as it was.
#[test]
fn newer_local_identity_marker_asks_for_an_update_and_stays() {
    let directory = tempfile::tempdir().unwrap();
    let (identity, _) = identity(85);
    {
        let store = Store::open(Some(directory.path())).unwrap();
        store.install_initial_identity(&identity).unwrap();
    }
    let path = directory.path().join(marker::MARKER_FILE);
    let mut encoded = super::read_identity_file_for_test(&path);
    // The postcard varint of the version is one byte right after the magic.
    assert_eq!(encoded[8], 1);
    encoded[8] = 2;
    encoded.extend_from_slice(b"a newer field");
    super::write_identity_file_for_test(&path, &encoded);
    let sealed = std::fs::read(&path).unwrap();
    for _ in 0..2 {
        let error = Store::open(Some(directory.path())).err().unwrap();
        assert!(matches!(error, StoreError::NeedsNewerApp(_)), "{error:?}");
        assert_eq!(std::fs::read(&path).unwrap(), sealed);
    }
}

#[test]
fn missing_local_identity_marker_blocks_account_access_and_reinitialization() {
    let directory = tempfile::tempdir().unwrap();
    let (first, _) = identity(86);
    let (second, _) = identity_with_mnemonic(88, OTHER_MNEMONIC);
    {
        let store = Store::open(Some(directory.path())).unwrap();
        store.install_initial_identity(&first).unwrap();
    }
    std::fs::remove_file(directory.path().join(marker::MARKER_FILE)).unwrap();
    let reopened = Store::open(Some(directory.path())).unwrap();
    assert!(matches!(
        reopened.local_identity(),
        Err(StoreError::IdentityInitCorrupt(
            "local identity marker is missing"
        ))
    ));
    assert!(matches!(
        reopened.install_initial_identity(&second),
        Err(StoreError::IdentityInitConflict)
    ));
    assert!(!directory.path().join(JOURNAL_FILE).exists());
}

#[test]
fn corrupted_pending_journal_blocks_restart_without_partial_authority() {
    let directory = tempfile::tempdir().unwrap();
    let (identity, account_id) = identity(90);
    {
        let store = Store::open(Some(directory.path())).unwrap();
        stage_journal(store.data_dir(), &encode_journal(&identity).unwrap()).unwrap();
        let path = directory.path().join(JOURNAL_FILE);
        let mut encoded = std::fs::read(&path).unwrap();
        let last = encoded.last_mut().unwrap();
        *last ^= 0xff;
        std::fs::write(path, encoded).unwrap();
        assert!(store.governance().frontier(account_id).unwrap().is_empty());
    }
    assert!(matches!(
        Store::open(Some(directory.path())),
        Err(StoreError::IdentityInitCorrupt(_)) | Err(StoreError::VaultCodec(_))
    ));
}

#[cfg(windows)]
#[test]
fn paired_identity_staging_without_bootstrap_survives_restart_exactly() {
    let directory = tempfile::tempdir().unwrap();
    let initiator = DeviceKeyBundle::generate(2, &mut PatternEntropy(100)).unwrap();
    let endpoint_secret = IrohEndpointSecret::from_bytes([41; 32]);
    let transcript = pairing_transcript(&initiator);
    let proposal = create_pairing_authorization_proposal(&initiator, &transcript, None).unwrap();
    let vault = VaultRecord::seal_device_windows(
        proposal.requested_account_id,
        &initiator,
        &endpoint_secret,
        &mut PatternEntropy(110),
    )
    .unwrap();
    let paired = PairedIdentity::new(vault, transcript.clone(), proposal.clone()).unwrap();

    {
        let store = Store::open(Some(directory.path())).unwrap();
        store
            .begin_pairing_attempt(paired.transcript().offer.session_id)
            .unwrap();
        store.bind_pairing_attempt(&paired).unwrap();
        store.stage_paired_identity(&paired).unwrap();
        store.stage_paired_identity(&paired).unwrap();
        assert!(
            store
                .pairing_bootstraps()
                .get(proposal.requested_account_id)
                .unwrap()
                .is_none()
        );
    }

    let reopened = Store::open(Some(directory.path())).unwrap();
    let pending = reopened.pending_paired_identity().unwrap().unwrap();
    assert!(pending.matches_authorization(&transcript, &proposal));
    assert_eq!(
        pending.iroh_endpoint_id(),
        transcript.offer.initiator_endpoint_id
    );
    assert_eq!(pending.initial_route(), None);
    let unlocked = reopened
        .vault()
        .unlock_device_windows(VaultKey::new(
            proposal.requested_account_id,
            VaultRecordKind::Device,
        ))
        .unwrap();
    assert_eq!(unlocked.device().device_id(), initiator.device_id());
    assert_eq!(unlocked.device().generation(), initiator.generation());
    assert_eq!(
        unlocked.device().signing_key().public_key(),
        proposal.signing_public_key
    );
    assert_eq!(
        unlocked.device().encryption_key().public_key(),
        proposal.encryption_public_key
    );
    assert_eq!(&*unlocked.iroh_endpoint_secret().to_bytes(), &[41; 32]);
}

#[cfg(windows)]
#[test]
fn conflicting_paired_identity_staging_preserves_first_pending_identity() {
    let directory = tempfile::tempdir().unwrap();
    let initiator_a = DeviceKeyBundle::generate(2, &mut PatternEntropy(120)).unwrap();
    let transcript_a = pairing_transcript(&initiator_a);
    let proposal_a =
        create_pairing_authorization_proposal(&initiator_a, &transcript_a, None).unwrap();
    let vault_a = VaultRecord::seal_device_windows(
        proposal_a.requested_account_id,
        &initiator_a,
        &IrohEndpointSecret::from_bytes([44; 32]),
        &mut PatternEntropy(130),
    )
    .unwrap();
    let paired_a = PairedIdentity::new(vault_a, transcript_a.clone(), proposal_a.clone()).unwrap();

    let initiator_b = DeviceKeyBundle::generate(3, &mut PatternEntropy(140)).unwrap();
    let transcript_b = pairing_transcript(&initiator_b);
    let proposal_b =
        create_pairing_authorization_proposal(&initiator_b, &transcript_b, None).unwrap();
    let vault_b = VaultRecord::seal_device_windows(
        proposal_b.requested_account_id,
        &initiator_b,
        &IrohEndpointSecret::from_bytes([45; 32]),
        &mut PatternEntropy(150),
    )
    .unwrap();
    let paired_b = PairedIdentity::new(vault_b, transcript_b, proposal_b).unwrap();

    let store = Store::open(Some(directory.path())).unwrap();
    store
        .begin_pairing_attempt(paired_a.transcript().offer.session_id)
        .unwrap();
    store.bind_pairing_attempt(&paired_a).unwrap();
    store.stage_paired_identity(&paired_a).unwrap();
    let journal = directory.path().join("paired-identity.pending");
    let before = std::fs::read(&journal).unwrap();

    assert!(matches!(
        store.stage_paired_identity(&paired_b),
        Err(StoreError::IdentityInitConflict)
    ));
    assert_eq!(std::fs::read(journal).unwrap(), before);
    assert!(
        store
            .pending_paired_identity()
            .unwrap()
            .unwrap()
            .matches_authorization(&transcript_a, &proposal_a)
    );
}

fn identity(seed: u8) -> (InitialIdentity, AccountId) {
    identity_with_mnemonic(seed, MNEMONIC)
}

#[cfg(windows)]
pub(super) fn paired_attempt(marker: u8) -> PairedIdentity {
    let device = DeviceKeyBundle::generate(2, &mut PatternEntropy(marker)).unwrap();
    let endpoint = IrohEndpointSecret::from_bytes([41; 32]);
    let transcript =
        pairing_transcript_for_session(&device, PairingSessionId::from_bytes([marker; 16]));
    let proposal = create_pairing_authorization_proposal(&device, &transcript, None).unwrap();
    let record = VaultRecord::prepare_device_platform_user(
        proposal.requested_account_id,
        &device,
        &endpoint,
        &mut PatternEntropy(marker.wrapping_add(1)),
    )
    .unwrap();
    PairedIdentity::new(record.record().clone(), transcript, proposal).unwrap()
}

#[cfg(windows)]
#[test]
fn attempt_recovery_snapshot_distinguishes_missing_journal_vault_and_discarding() {
    for journal_present in [false, true] {
        for vault_present in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let store = Store::open(Some(directory.path())).unwrap();
            let paired = paired_attempt(170);
            let session = paired.transcript().offer.session_id;
            store.begin_pairing_attempt(session).unwrap();
            store.bind_pairing_attempt(&paired).unwrap();
            store.stage_paired_identity(&paired).unwrap();
            if !journal_present {
                std::fs::remove_file(directory.path().join("paired-identity.pending")).unwrap();
            }
            if !vault_present {
                let vault = std::fs::read_dir(directory.path().join("vault"))
                    .unwrap()
                    .map(|entry| entry.unwrap().path())
                    .find(|path| {
                        path.file_name()
                            .unwrap()
                            .to_string_lossy()
                            .ends_with(".device.vault")
                    })
                    .unwrap();
                std::fs::remove_file(vault).unwrap();
            }
            let snapshot = store.pairing_attempt_recovery_snapshot().unwrap().unwrap();
            assert_eq!(snapshot.session_id, session);
            assert_eq!(snapshot.account_id, Some(paired.account_id()));
            assert_eq!(snapshot.stage, None);
            assert_eq!(snapshot.resumable, journal_present && vault_present);
            assert!(!snapshot.discarding);
            store.request_pairing_discard(session).unwrap();
            let snapshot = store.pairing_attempt_recovery_snapshot().unwrap().unwrap();
            assert!(snapshot.discarding);
            assert!(!snapshot.resumable);
            assert_eq!(snapshot.account_id, Some(paired.account_id()));
        }
    }
}

#[cfg(windows)]
#[test]
fn attempt_recovery_snapshot_rejects_unrelated_vault_and_mismatched_journal_without_mutation() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let paired = paired_attempt(171);
    store
        .begin_pairing_attempt(paired.transcript().offer.session_id)
        .unwrap();
    store.bind_pairing_attempt(&paired).unwrap();
    store.stage_paired_identity(&paired).unwrap();
    let journal = directory.path().join("paired-identity.pending");
    let expected = std::fs::read(&journal).unwrap();
    let other = paired_attempt(172);
    let substituted = paired::encode(&other).unwrap();
    std::fs::write(&journal, &substituted).unwrap();
    assert!(store.pairing_attempt_recovery_snapshot().is_err());
    assert_eq!(std::fs::read(&journal).unwrap(), substituted);
    std::fs::write(&journal, &expected).unwrap();
    store
        .vault()
        .remove_exact_pairing_device(paired.device_vault())
        .unwrap();
    ensure_vault(&store, other.device_vault()).unwrap();
    assert!(store.pairing_attempt_recovery_snapshot().is_err());
    assert!(store.vault().contains_exact(other.device_vault()).unwrap());
    store
        .vault()
        .remove_exact_pairing_device(other.device_vault())
        .unwrap();
    ensure_vault(&store, paired.device_vault()).unwrap();
    let (foreign, _) = identity_with_mnemonic(173, OTHER_MNEMONIC);
    ensure_vault(&store, &foreign.root_vault).unwrap();
    assert!(store.pairing_attempt_recovery_snapshot().is_err());
    assert!(store.vault().contains_exact(&foreign.root_vault).unwrap());
    assert!(store.vault().contains_exact(paired.device_vault()).unwrap());
    assert_eq!(std::fs::read(&journal).unwrap(), expected);
}

#[test]
fn unbound_recovery_snapshot_is_discard_only_and_active_identity_is_preserved() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let session = PairingSessionId::from_bytes([174; 16]);
    store.begin_pairing_attempt(session).unwrap();
    let snapshot = store.pairing_attempt_recovery_snapshot().unwrap().unwrap();
    assert_eq!(snapshot.session_id, session);
    assert_eq!(snapshot.account_id, None);
    assert!(!snapshot.resumable);
    assert!(!snapshot.discarding);
    let (foreign, _) = identity_with_mnemonic(175, OTHER_MNEMONIC);
    ensure_vault(&store, &foreign.root_vault).unwrap();
    assert!(store.pairing_attempt_recovery_snapshot().is_err());
    assert!(store.vault().contains_exact(&foreign.root_vault).unwrap());

    let active_directory = tempfile::tempdir().unwrap();
    let active = Store::open(Some(active_directory.path())).unwrap();
    let (identity, _) = identity(176);
    active.install_initial_identity(&identity).unwrap();
    let before = active.local_identity().unwrap();
    assert_eq!(active.pairing_attempt_recovery_snapshot().unwrap(), None);
    assert_eq!(active.local_identity().unwrap(), before);
    assert!(
        active
            .vault()
            .contains_exact(&identity.device_vault)
            .unwrap()
    );
}

#[cfg(windows)]
fn finish_discard(store: &Store, session: PairingSessionId) -> StoreResult<()> {
    use std::{
        future::Future,
        task::{Context, Poll, Waker},
    };
    let mut future = std::pin::pin!(store.finish_pairing_discard(session));
    match future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    {
        Poll::Ready(result) => result,
        Poll::Pending => panic!("Windows DPAPI discard must not require an async executor"),
    }
}

#[cfg(windows)]
#[test]
fn bound_attempt_without_journal_survives_restart_and_requires_explicit_discard() {
    let directory = tempfile::tempdir().unwrap();
    let paired = paired_attempt(151);
    let session = paired.transcript().offer.session_id;
    {
        let store = Store::open(Some(directory.path())).unwrap();
        store.begin_pairing_attempt(session).unwrap();
        store.bind_pairing_attempt(&paired).unwrap();
        assert!(!directory.path().join("paired-identity.pending").exists());
    }
    let store = Store::open(Some(directory.path())).unwrap();
    let bound = store.bound_pairing_identity(session).unwrap().unwrap();
    assert_eq!(
        bound.device_vault().encode().unwrap(),
        paired.device_vault().encode().unwrap()
    );
    assert!(
        store
            .begin_pairing_attempt(PairingSessionId::from_bytes([152; 16]))
            .is_err()
    );
    store.request_pairing_discard(session).unwrap();
    drop(store);
    let store = Store::open(Some(directory.path())).unwrap();
    assert!(store.current_pairing_attempt().unwrap().unwrap().discarding);
    finish_discard(&store, session).unwrap();
    assert!(store.current_pairing_attempt().unwrap().is_none());
    assert!(store.stage_paired_identity(&paired).is_err());
}

#[cfg(windows)]
#[test]
fn publication_must_settle_before_discard_and_old_attempt_cannot_stage_into_new_attempt() {
    let directory = tempfile::tempdir().unwrap();
    let store = std::sync::Arc::new(Store::open(Some(directory.path())).unwrap());
    let paired = paired_attempt(153);
    let session = paired.transcript().offer.session_id;
    store.begin_pairing_attempt(session).unwrap();
    store.bind_pairing_attempt(&paired).unwrap();
    let publication = store.begin_pairing_publication(session).unwrap();
    assert!(store.begin_pairing_publication(session).is_err());
    store.request_pairing_discard(session).unwrap();
    assert!(finish_discard(&store, session).is_err());
    assert!(store.stage_paired_identity(&paired).is_err());
    assert!(store.finalize_paired_identity(session).is_err());
    drop(publication);
    finish_discard(&store, session).unwrap();
    let next = paired_attempt(154);
    store
        .begin_pairing_attempt(next.transcript().offer.session_id)
        .unwrap();
    store.bind_pairing_attempt(&next).unwrap();
    assert!(store.stage_paired_identity(&paired).is_err());
    assert!(store.finalize_paired_identity(session).is_err());
    assert!(store.request_pairing_discard(session).is_err());
    store.stage_paired_identity(&next).unwrap();
    assert_eq!(
        store
            .pending_paired_identity()
            .unwrap()
            .unwrap()
            .device_id(),
        next.device_id()
    );
}

#[cfg(windows)]
#[test]
fn discard_keeps_unrelated_vault_and_active_identity_is_never_discardable() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let paired = paired_attempt(155);
    let session = paired.transcript().offer.session_id;
    store.begin_pairing_attempt(session).unwrap();
    store.bind_pairing_attempt(&paired).unwrap();
    store.stage_paired_identity(&paired).unwrap();
    let (other, _) = identity_with_mnemonic(156, OTHER_MNEMONIC);
    ensure_vault(&store, &other.root_vault).unwrap();
    store.request_pairing_discard(session).unwrap();
    finish_discard(&store, session).unwrap();
    assert!(store.vault().contains_exact(&other.root_vault).unwrap());
    assert!(!store.vault().contains_exact(paired.device_vault()).unwrap());

    let active_directory = tempfile::tempdir().unwrap();
    let active = Store::open(Some(active_directory.path())).unwrap();
    let (identity, _) = identity(157);
    active.install_initial_identity(&identity).unwrap();
    let before = active.local_identity().unwrap();
    assert!(active.begin_pairing_attempt(session).is_err());
    assert!(active.request_pairing_discard(session).is_err());
    assert!(finish_discard(&active, session).is_err());
    assert_eq!(active.local_identity().unwrap(), before);
    assert!(
        active
            .vault()
            .contains_exact(&identity.device_vault)
            .unwrap()
    );
    assert!(active.vault().contains_exact(&identity.root_vault).unwrap());
}

#[test]
fn unbound_no_secret_attempt_is_cleared_on_restart() {
    let directory = tempfile::tempdir().unwrap();
    let session = PairingSessionId::from_bytes([158; 16]);
    {
        let store = Store::open(Some(directory.path())).unwrap();
        store.begin_pairing_attempt(session).unwrap();
    }
    let store = Store::open(Some(directory.path())).unwrap();
    assert!(store.current_pairing_attempt().unwrap().is_none());
    assert!(
        std::sync::Arc::new(store)
            .begin_pairing_publication(session)
            .is_err()
    );
}

#[test]
fn pairing_read_limits_cover_full_binding_and_reject_limit_plus_one() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("large-pairing-journal");
    for maximum in [paired::MAX_JOURNAL_BYTES, pairing_attempt::MAX_BYTES] {
        assert!(maximum > MAX_JOURNAL_BYTES);
        super::write_identity_file_for_test(&path, &vec![0; maximum]);
        assert_eq!(
            read_optional_with_limit(&path, maximum)
                .unwrap()
                .unwrap()
                .len(),
            maximum
        );
        assert!(read_optional(&path).is_err());
        super::write_identity_file_for_test(&path, &vec![0; maximum + 1]);
        assert!(read_optional_with_limit(&path, maximum).is_err());
    }
}

#[cfg(windows)]
#[test]
fn bound_temp_is_recovered_and_terminal_temp_failure_preserves_published_fence() {
    let directory = tempfile::tempdir().unwrap();
    let paired = paired_attempt(159);
    let session = paired.transcript().offer.session_id;
    let file = directory.path().join("pairing-attempt.current");
    let temp = directory.path().join("pairing-attempt.current.tmp");
    {
        let store = Store::open(Some(directory.path())).unwrap();
        store.begin_pairing_attempt(session).unwrap();
        let unbound = std::fs::read(&file).unwrap();
        store.bind_pairing_attempt(&paired).unwrap();
        let bound = std::fs::read(&file).unwrap();
        // Binding was synced to TEMP, but publication of the replacement was interrupted.
        std::fs::write(&file, unbound).unwrap();
        std::fs::write(&temp, bound).unwrap();
    }
    let store = Store::open(Some(directory.path())).unwrap();
    assert!(
        store
            .current_pairing_attempt()
            .unwrap()
            .unwrap()
            .authorization_bound
    );
    assert!(!temp.exists());
    store.request_pairing_discard(session).unwrap();
    let before = std::fs::read(&file).unwrap();
    std::fs::create_dir(&temp).unwrap();
    assert!(finish_discard(&store, session).is_err());
    assert_eq!(std::fs::read(&file).unwrap(), before);
    std::fs::remove_dir(&temp).unwrap();
    std::fs::write(&temp, &before).unwrap();
    finish_discard(&store, session).unwrap();
    assert!(!file.exists());
    assert!(!temp.exists());
}

#[cfg(windows)]
#[test]
fn attempt_owns_identity_workflow_until_successful_discard() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let paired = paired_attempt(160);
    let session = paired.transcript().offer.session_id;
    store.begin_pairing_attempt(session).unwrap();
    assert!(matches!(
        store.account_backup().begin(paired.account_id()),
        Err(StoreError::AccountBackupConflict)
    ));
    store.bind_pairing_attempt(&paired).unwrap();
    assert!(matches!(
        store.account_backup().begin(paired.account_id()),
        Err(StoreError::AccountBackupConflict)
    ));
    store.request_pairing_discard(session).unwrap();
    finish_discard(&store, session).unwrap();
    store.account_backup().begin(paired.account_id()).unwrap();
}

/// BE-07: the pairing writer creates and syncs `paired-identity.pending.tmp` under
/// `account_backup_guard`; a status read of the pending identity runs without it (the desktop's
/// `event_account_id`, background invalidation). Held between sync and publication, the writer
/// must survive any number of such reads, and restart and discard must still recover.
#[cfg(windows)]
#[test]
fn status_reads_during_staging_never_unlink_the_writers_temp_journal() {
    use std::sync::{Arc, mpsc};

    let directory = tempfile::tempdir().unwrap();
    let temp = directory.path().join("paired-identity.pending.tmp");
    let journal = directory.path().join("paired-identity.pending");
    let paired = paired_attempt(161);
    let session = paired.transcript().offer.session_id;
    let store = Arc::new(Store::open(Some(directory.path())).unwrap());
    store.begin_pairing_attempt(session).unwrap();
    store.bind_pairing_attempt(&paired).unwrap();

    let (synced_tx, synced_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let writer = {
        let store = Arc::clone(&store);
        let paired = paired.clone();
        std::thread::spawn(move || {
            store.stage_paired_identity_with(&paired, move || {
                synced_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            })
        })
    };
    synced_rx.recv().unwrap();
    // The writer's temp file is synced and unpublished: every read sees no journal yet.
    let reads = (0..8)
        .map(|_| {
            store
                .pending_paired_identity()
                .map(|pending| pending.is_none())
        })
        .collect::<Vec<_>>();
    let temp_survived = temp.is_file();
    release_tx.send(()).unwrap();
    let staged = writer.join().unwrap();
    assert!(
        reads.iter().all(|read| matches!(read, Ok(true))),
        "{reads:?}"
    );
    assert!(
        temp_survived && staged.is_ok(),
        "temp journal survived the status reads: {temp_survived}; publication: {staged:?}"
    );
    assert!(journal.is_file() && !temp.exists());
    assert!(
        store
            .pending_paired_identity()
            .unwrap()
            .unwrap()
            .matches_authorization(paired.transcript(), paired.proposal())
    );
    drop(store);

    // A temp file a crash left behind is still removed at restart, and the journal survives.
    std::fs::write(&temp, b"stale").unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    assert!(!temp.exists());
    assert!(
        store
            .pending_paired_identity()
            .unwrap()
            .unwrap()
            .matches_authorization(paired.transcript(), paired.proposal())
    );
    // Discard still clears the journal, the temp file and the attempt.
    super::write_identity_file_for_test(&temp, &paired::encode(&paired).unwrap());
    store.request_pairing_discard(session).unwrap();
    finish_discard(&store, session).unwrap();
    assert!(!journal.exists() && !temp.exists());
    assert!(store.pending_paired_identity().unwrap().is_none());
    assert!(store.current_pairing_attempt().unwrap().is_none());
}

/// Existing deterministic transcript shared with the adjacent actual-journal attack tests.
pub(super) fn pairing_transcript(initiator: &DeviceKeyBundle) -> PairingPreAuthorizationTranscript {
    pairing_transcript_for_session(initiator, PairingSessionId::from_bytes([40; 16]))
}

fn pairing_transcript_for_session(
    initiator: &DeviceKeyBundle,
    session_id: PairingSessionId,
) -> PairingPreAuthorizationTranscript {
    let root = AccountMnemonic::import(MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let account_id = root.account_id();
    let approver = DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap();
    let approver_endpoint_id = IrohEndpointId::from_bytes([31; 32]);
    let authorization = root
        .authorize_device(
            &approver,
            approver_endpoint_id,
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    let governance_operations = vec![authorization];
    let manifest = validate_complete_governance(account_id, &governance_operations)
        .unwrap()
        .authority_snapshot()
        .unwrap()
        .manifest()
        .clone();
    let proof = ManifestGovernanceProof {
        ext: Default::default(),
        version: WireVersion::new(),
        manifest: hub_core::codec::CanonicalBytes::from_value(&(manifest.clone()))
            .expect("canonical manifest fixture"),
        governance_operations: GovernanceProofOperations::new(governance_operations).unwrap(),
        checkpoint: None,
    };
    let proof_bytes = ManifestProofBytes::new(encode_canonical_body(&proof).unwrap()).unwrap();
    let commitment = ManifestAuthorityCommitment::from_manifest_and_envelopes(
        &proof.manifest.decode().unwrap(),
        proof.governance_operations.as_slice(),
    )
    .unwrap();
    let binding = approver
        .sign_manifest_authority_binding(ManifestAuthorityBindingUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            subject: ManifestAuthoritySubject::Pairing(session_id),
            signer_device_id: approver.device_id(),
            signer_device_generation: approver.generation(),
            commitment,
        })
        .unwrap();
    let manifest_authority = ManifestAuthorityCarrier {
        version: WireVersion::new(),
        binding,
        inline_manifest_proof: Some(proof_bytes),
    };
    PairingPreAuthorizationTranscript {
        version: WireVersion::new(),
        offer: PairingSessionOffer {
            version: WireVersion::new(),
            mode: PairingMode::QR,
            session_id,
            expires_at_ms: 300_000,
            initiator_endpoint_id: IrohEndpointId::from_bytes([41; 32]),
            initiator_device_id: initiator.device_id(),
            proposed_device_generation: initiator.generation(),
            signing_public_key: initiator.signing_key().public_key(),
            encryption_public_key: initiator.encryption_key().public_key(),
            direct_addresses: PairingDirectAddresses::new(vec![
                BoundedString::<DIRECT_ADDRESS_STRING_BYTES>::new("127.0.0.1:4040".into()).unwrap(),
            ])
            .unwrap(),
            relay_urls: PairingRelayUrls::new(Vec::new()).unwrap(),
            initiator_nonce: PairingNonce::from_bytes([42; 32]),
        },
        challenge: PairingApproverChallenge {
            version: WireVersion::new(),
            mode: PairingMode::QR,
            session_id,
            requested_account_id: account_id,
            approver_endpoint_id,
            approver_device_id: approver.device_id(),
            approver_device_generation: approver.generation(),
            approver_manifest_id: manifest.manifest_id,
            approver_encryption_public_key: approver.encryption_key().public_key(),
            approver_route: None,
            approver_nonce: PairingNonce::from_bytes([43; 32]),
            manifest_authority,

            ext: Default::default(),
        },
    }
}

fn identity_with_mnemonic(seed: u8, words: &str) -> (InitialIdentity, AccountId) {
    let mnemonic = AccountMnemonic::import(words).unwrap();
    let root = mnemonic.derive_root_signing_key().unwrap();
    let account_id = root.account_id();
    let mut entropy = PatternEntropy(seed);
    let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
    let endpoint_secret = IrohEndpointSecret::from_bytes([seed.wrapping_add(1); 32]);
    let authorization = root
        .authorize_device(
            &device,
            endpoint_secret.endpoint_id(),
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    let password = VaultPassword::new("identity-init-test");
    let root_vault = VaultRecord::seal_root_password(&mnemonic, &password, &mut entropy).unwrap();
    let device_vault = VaultRecord::seal_device_password(
        account_id,
        &device,
        &endpoint_secret,
        &password,
        &mut entropy,
    )
    .unwrap();
    (
        InitialIdentity::new(root_vault, device_vault, authorization).unwrap(),
        account_id,
    )
}

fn assert_vaults(store: &Store, account_id: AccountId) {
    for kind in [VaultRecordKind::Root, VaultRecordKind::Device] {
        let snapshot = store.vault().load(VaultKey::new(account_id, kind)).unwrap();
        assert_eq!(snapshot.revision(), 1);
        assert_eq!(snapshot.kind(), kind);
        assert_eq!(snapshot.throttle(), UnlockThrottle::default());
    }
}

/// SW-15 (the AS-2 fault schedule's half-written files): every identity, pairing and backup
/// journal writes its temp file, syncs it and only then renames it into place, so a temp file a
/// crash left empty, garbled or cut short was never published. None may keep the store from
/// opening, and none may change what is published.
fn torn_temp_contents(published: &[u8]) -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("empty", Vec::new()),
        (
            "garbage",
            (0..300_u32)
                .map(|index| u8::try_from(index * 37 % 251).unwrap())
                .collect(),
        ),
        ("truncated", published[..published.len() / 2].to_vec()),
    ]
}

const JOURNAL_TEMP_FILES: [&str; 5] = [
    "identity.current.tmp",
    "identity-init.pending.tmp",
    "paired-identity.pending.tmp",
    "pairing-attempt.current.tmp",
    "account-backup.pending.tmp",
];

#[test]
fn torn_journal_temp_files_never_block_the_open() {
    let (identity, account_id) = identity(31);
    for ready in [false, true] {
        for name in JOURNAL_TEMP_FILES {
            let published = {
                let directory = tempfile::tempdir().unwrap();
                let store = Store::open(Some(directory.path())).unwrap();
                store.install_initial_identity(&identity).unwrap();
                std::fs::read(directory.path().join("identity.current")).unwrap()
            };
            for (kind, torn) in torn_temp_contents(&published) {
                let label = format!("{kind} {name}, account ready: {ready}");
                let directory = tempfile::tempdir().unwrap();
                {
                    let store = Store::open(Some(directory.path())).unwrap();
                    if ready {
                        store.install_initial_identity(&identity).unwrap();
                    }
                }
                let marker = std::fs::read(directory.path().join("identity.current")).ok();
                let temp = directory.path().join(name);
                std::fs::write(&temp, &torn).unwrap();
                let store = Store::open(Some(directory.path()))
                    .unwrap_or_else(|error| panic!("{label}: the store did not open: {error:?}"));
                assert_eq!(
                    store
                        .local_identity()
                        .unwrap()
                        .map(|local| local.account_id()),
                    ready.then_some(account_id),
                    "{label}"
                );
                assert_eq!(
                    std::fs::read(directory.path().join("identity.current")).ok(),
                    marker,
                    "{label}"
                );
                assert!(
                    store.current_pairing_attempt().unwrap().is_none(),
                    "{label}"
                );
                // Only the marker's temp file waits for the marker's next write.
                if name != "identity.current.tmp" {
                    assert!(!temp.exists(), "{label}: the temp file was kept");
                }
            }
        }
    }
}

#[cfg(windows)]
#[test]
fn torn_attempt_temp_beside_a_bound_attempt_is_discarded_and_the_attempt_kept() {
    for index in 0..3_u8 {
        let directory = tempfile::tempdir().unwrap();
        let paired = paired_attempt(170 + index);
        let session = paired.transcript().offer.session_id;
        let file = directory.path().join("pairing-attempt.current");
        let temp = directory.path().join("pairing-attempt.current.tmp");
        {
            let store = Store::open(Some(directory.path())).unwrap();
            store.begin_pairing_attempt(session).unwrap();
            store.bind_pairing_attempt(&paired).unwrap();
        }
        let published = std::fs::read(&file).unwrap();
        let (kind, torn) = torn_temp_contents(&published).remove(usize::from(index));
        std::fs::write(&temp, &torn).unwrap();
        let store = Store::open(Some(directory.path()))
            .unwrap_or_else(|error| panic!("{kind}: the store did not open: {error:?}"));
        assert!(!temp.exists(), "{kind}");
        assert_eq!(std::fs::read(&file).unwrap(), published, "{kind}");
        let current = store.current_pairing_attempt().unwrap().unwrap();
        assert_eq!(current.session_id, session, "{kind}");
        assert!(current.authorization_bound && !current.discarding, "{kind}");
        assert!(
            store.bound_pairing_identity(session).unwrap().is_some(),
            "{kind}"
        );
        // A write that failed while the app ran leaves the same: the recovery view and the
        // next write go on as if it were not there.
        std::fs::write(&temp, &torn).unwrap();
        assert!(
            store.pairing_attempt_recovery_snapshot().unwrap().is_some(),
            "{kind}"
        );
        store.request_pairing_discard(session).unwrap();
        assert!(
            store.current_pairing_attempt().unwrap().unwrap().discarding,
            "{kind}"
        );
        assert!(!temp.exists(), "{kind}");
    }
}
