use hub_core::{
    bounded::{BoundedString, BoundedVec},
    codec::encode_canonical_body,
    governance::GovernanceRefs,
    ids::{AccountId, IrohEndpointId, MailboxInboxId, PairingSessionId},
    limits::DIRECT_ADDRESS_STRING_BYTES,
    manifest_authority::{
        ManifestAuthorityBindingUnsigned, ManifestAuthorityCarrier, ManifestAuthorityCommitment,
        ManifestAuthoritySubject,
    },
    manifest::{
        DirectAddresses, GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes,
        RelayUrls, TransportBindingUnsigned,
    },
    pairing::{
        PairingApproverChallenge, PairingDirectAddresses, PairingPreAuthorizationTranscript,
        PairingRelayUrls, PairingSessionOffer,
    },
    wire::{PairingMode, PairingNonce, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
    VaultPassword, VaultRecord, VaultRecordKind, create_pairing_authorization_proposal,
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
        assert_eq!(
            local.iroh_endpoint_id(),
            device.transport_binding.unsigned.iroh_endpoint_id
        );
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
    let proposal = create_pairing_authorization_proposal(&initiator, &transcript, 1).unwrap();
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
        pending.transport_binding(),
        &proposal.initial_transport_binding
    );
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
    let proposal_a = create_pairing_authorization_proposal(&initiator_a, &transcript_a, 1).unwrap();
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
    let proposal_b = create_pairing_authorization_proposal(&initiator_b, &transcript_b, 1).unwrap();
    let vault_b = VaultRecord::seal_device_windows(
        proposal_b.requested_account_id,
        &initiator_b,
        &IrohEndpointSecret::from_bytes([45; 32]),
        &mut PatternEntropy(150),
    )
    .unwrap();
    let paired_b = PairedIdentity::new(vault_b, transcript_b, proposal_b).unwrap();

    let store = Store::open(Some(directory.path())).unwrap();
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

fn pairing_transcript(initiator: &DeviceKeyBundle) -> PairingPreAuthorizationTranscript {
    let root = AccountMnemonic::import(MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let account_id = root.account_id();
    let approver = DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap();
    let approver_endpoint_id = IrohEndpointId::from_bytes([31; 32]);
    let transport_binding = approver
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id,
            device_id: approver.device_id(),
            device_generation: approver.generation(),
            iroh_endpoint_id: approver_endpoint_id,
            addressing_generation: 1,
            direct_addresses: BoundedVec::new(Vec::new()).unwrap(),
            relay_urls: BoundedVec::new(Vec::new()).unwrap(),
        })
        .unwrap();
    let authorization = root
        .authorize_device(
            &approver,
            transport_binding,
            MailboxInboxId::from_bytes([33; 32]),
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
        version: WireVersion::new(),
        manifest: manifest.clone(),
        governance_operations: GovernanceProofOperations::new(governance_operations).unwrap(),
        checkpoint: None,
    };
    let session_id = PairingSessionId::from_bytes([40; 16]);
    let proof_bytes = ManifestProofBytes::new(encode_canonical_body(&proof).unwrap()).unwrap();
    let commitment = ManifestAuthorityCommitment::from_manifest_and_envelopes(
        &proof.manifest,
        proof.governance_operations.as_slice(),
    )
    .unwrap();
    let binding = approver
        .sign_manifest_authority_binding(ManifestAuthorityBindingUnsigned {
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
            approver_transport_binding: manifest.id_body.active_devices.as_slice()[0]
                .transport_binding
                .clone(),
            approver_nonce: PairingNonce::from_bytes([43; 32]),
            manifest_authority,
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
    let binding = device
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([seed.wrapping_add(2); 32]),
            addressing_generation: 1,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();
    let authorization = root
        .authorize_device(
            &device,
            binding,
            MailboxInboxId::from_bytes([seed.wrapping_add(3); 32]),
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
