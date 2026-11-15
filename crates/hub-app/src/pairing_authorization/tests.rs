use std::{sync::Arc, time::Duration};

use hub_core::{
    bounded::BoundedString,
    codec::{decode_canonical_body, encode_canonical_body},
    governance::{DeviceAuthorizedPayload, GovernanceEnvelope, GovernanceRefs},
    ids::{GovernanceOpId, IrohEndpointId, PairingSessionId},
    limits::{ACTIVE_DEVICES, DIRECT_ADDRESS_STRING_BYTES},
    manifest::{GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes},
    pairing::{
        PairingApproverChallenge, PairingDirectAddresses, PairingPreAuthorizationTranscript,
        PairingRelayUrls, PairingSessionOffer,
    },
    wire::{PairingMode, PairingNonce, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey, UnlockThrottle,
    VaultPassword, VaultRecord, create_pairing_authorization_proposal,
    verify_pairing_authorization_proposal,
};
use hub_store::{GovernanceManifestCommitError, GovernanceStoreError, Store};
use hub_viewbase::{ManifestCatalog, validate_complete_governance};

use super::{
    AuthorizationPlan, PairingRootAuthorizationError, authorize_prepared_pairing_device,
    authorize_prepared_with_ttl, load_current_governance, plan_authorization,
    prepare_pairing_authorization,
};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

pub(crate) struct PatternEntropy(pub(crate) u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

#[test]
fn ceremony_uses_current_heads_height_and_mailbox_not_stale_pairing_proof() {
    let fixture = Fixture::new();
    let (_directory, store) = fixture.store();

    let ceremony = prepare_pairing_authorization(
        &fixture.verified,
        &store,
        &crate::pairing_comparison::unchecked_authority(),
    )
    .unwrap();
    let prepared =
        authorize_prepared_pairing_device(unlock_root_session(), ceremony, &store).unwrap();

    let operation = prepared.operation();
    assert_eq!(
        operation.unsigned.id_body.parents.as_slice(),
        &[fixture.current_head]
    );
    assert_eq!(operation.unsigned.id_body.logical_height, 2);
    assert_ne!(fixture.current_head, fixture.stale_head);
    let payload = decode_canonical_body::<DeviceAuthorizedPayload>(
        operation.unsigned.id_body.action_payload.as_slice(),
    )
    .unwrap();
    assert_eq!(
        payload.signing_public_key,
        fixture.new_device.signing_key().public_key()
    );
    assert_eq!(
        payload.encryption_public_key,
        fixture.new_device.encryption_key().public_key()
    );
    assert_eq!(payload.device_id, fixture.new_device.device_id());
    assert_eq!(prepared.session_id(), fixture.transcript.offer.session_id);
    assert_eq!(
        prepared.transcript_digest(),
        fixture.verified.proposal().transcript_digest
    );
    assert_eq!(operation.unsigned.id_body.action_schema_version, 2);
    assert!(
        prepared
            .governance()
            .complete()
            .reduction()
            .devices
            .iter()
            .any(|device| device.device_id == fixture.new_device.device_id()
                && device.generations.last().unwrap().pending)
    );
    assert!(
        !prepared
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| entry.device_id == fixture.new_device.device_id())
    );
    assert_eq!(
        store
            .manifests()
            .get_trusted(fixture.root.account_id(), prepared.manifest().manifest_id)
            .unwrap(),
        Some(prepared.manifest().clone())
    );
}

#[test]
fn wrong_root_and_expired_session_fail_before_authorization() {
    let fixture = Fixture::new();
    let (_directory, store) = fixture.store();
    let wrong_mnemonic = AccountMnemonic::import(
        "legal winner thank year wave sausage worth useful legal winner thank yellow",
    )
    .unwrap();
    let password = VaultPassword::new("wrong-root-test");
    let wrong_record =
        VaultRecord::seal_root_password(&wrong_mnemonic, &password, &mut PatternEntropy(90))
            .unwrap();
    let wrong_vault = wrong_record
        .unlock_root_password(&password, &mut UnlockThrottle::default(), 0)
        .unwrap();
    let wrong_ceremony = prepare_pairing_authorization(
        &fixture.verified,
        &store,
        &crate::pairing_comparison::unchecked_authority(),
    )
    .unwrap();
    assert!(matches!(
        authorize_prepared_pairing_device(wrong_vault, wrong_ceremony, &store),
        Err(PairingRootAuthorizationError::WrongRootAccount)
    ));

    let expired_ceremony = prepare_pairing_authorization(
        &fixture.verified,
        &store,
        &crate::pairing_comparison::unchecked_authority(),
    )
    .unwrap();
    assert!(matches!(
        authorize_prepared_with_ttl(
            unlock_root_session(),
            expired_ceremony,
            &store,
            Duration::ZERO,
            |_| None,
        ),
        Err(PairingRootAuthorizationError::Expired)
    ));
}

/// Authorizes `count` more devices on `store`'s current governance, after `head` at
/// `height`; returns them and the new head and next height.
fn authorize_more_devices(
    fixture: &Fixture,
    store: &Store,
    count: u8,
    mut head: GovernanceOpId,
    mut height: u64,
) -> (Vec<DeviceKeyBundle>, GovernanceOpId, u64) {
    let mut devices = Vec::new();
    for index in 0..count {
        let marker = 100_u8.wrapping_add(index.wrapping_mul(10));
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(marker)).unwrap();
        let operation = fixture
            .root
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes([marker; 32]),
                GovernanceRefs::new(vec![head]).unwrap(),
                height,
            )
            .unwrap();
        store.governance().append(&operation, &[head]).unwrap();
        head = operation.unsigned.governance_op_id;
        height += 1;
        devices.push(device);
    }
    (devices, head, height)
}

fn active_devices(fixture: &Fixture, store: &Store) -> usize {
    load_current_governance(store, fixture.root.account_id())
        .unwrap()
        .complete()
        .authority_snapshot()
        .unwrap()
        .manifest()
        .id_body
        .active_devices
        .len()
}

#[test]
fn pairing_after_five_active_devices_is_authorized_pending() {
    let fixture = Fixture::new();
    let (_directory, store) = fixture.store();
    authorize_more_devices(&fixture, &store, 5, fixture.current_head, 2);
    assert_eq!(active_devices(&fixture, &store), 7);
    let ceremony = prepare_pairing_authorization(
        &fixture.verified,
        &store,
        &crate::pairing_comparison::unchecked_authority(),
    )
    .unwrap();
    let pending =
        authorize_prepared_pairing_device(unlock_root_session(), ceremony, &store).unwrap();
    assert_eq!(pending.manifest().id_body.active_devices.len(), 7);
    assert!(
        pending
            .governance()
            .complete()
            .reduction()
            .devices
            .iter()
            .any(|device| device.device_id == fixture.new_device.device_id()
                && device.generations.last().unwrap().pending)
    );
}

#[test]
fn wire_capacity_is_refused_before_root_unlock_and_revocation_frees_a_slot() {
    let fixture = Fixture::new();
    let (_directory, store) = fixture.store();
    let (devices, head, height) = authorize_more_devices(
        &fixture,
        &store,
        (ACTIVE_DEVICES - 2) as u8,
        fixture.current_head,
        2,
    );
    assert_eq!(active_devices(&fixture, &store), ACTIVE_DEVICES);
    assert!(matches!(
        prepare_pairing_authorization(
            &fixture.verified,
            &store,
            &crate::pairing_comparison::unchecked_authority()
        ),
        Err(PairingRootAuthorizationError::DeviceLimitReached {
            active: ACTIVE_DEVICES,
            limit: ACTIVE_DEVICES
        })
    ));
    let revoke = fixture
        .root
        .revoke_device(
            devices[0].device_id(),
            devices[0].generation(),
            0,
            None,
            GovernanceRefs::new(vec![head]).unwrap(),
            height,
        )
        .unwrap();
    store.governance().append(&revoke, &[head]).unwrap();
    let ceremony = prepare_pairing_authorization(
        &fixture.verified,
        &store,
        &crate::pairing_comparison::unchecked_authority(),
    )
    .unwrap();
    let pending =
        authorize_prepared_pairing_device(unlock_root_session(), ceremony, &store).unwrap();
    assert_eq!(
        pending.manifest().id_body.active_devices.len(),
        ACTIVE_DEVICES - 1
    );
}

#[test]
fn pending_reserves_wire_capacity_and_its_exact_replay_needs_no_extra_slot() {
    let fixture = Fixture::new();
    let (_directory, store) = fixture.store();
    authorize_more_devices(
        &fixture,
        &store,
        (ACTIVE_DEVICES - 3) as u8,
        fixture.current_head,
        2,
    );
    let ceremony = prepare_pairing_authorization(
        &fixture.verified,
        &store,
        &crate::pairing_comparison::unchecked_authority(),
    )
    .unwrap();
    let first = authorize_prepared_pairing_device(unlock_root_session(), ceremony, &store).unwrap();
    assert_eq!(active_devices(&fixture, &store), ACTIVE_DEVICES - 1);
    let replay = prepare_pairing_authorization(
        &fixture.verified,
        &store,
        &crate::pairing_comparison::unchecked_authority(),
    )
    .unwrap();
    let replayed =
        authorize_prepared_pairing_device(unlock_root_session(), replay, &store).unwrap();
    assert_eq!(replayed.operation(), first.operation());
    let other = DeviceKeyBundle::generate(1, &mut PatternEntropy(201)).unwrap();
    let mut transcript = fixture.transcript.clone();
    transcript.offer.initiator_device_id = other.device_id();
    transcript.offer.signing_public_key = other.signing_key().public_key();
    transcript.offer.encryption_public_key = other.encryption_key().public_key();
    transcript.offer.initiator_endpoint_id = IrohEndpointId::from_bytes([202; 32]);
    let proposal = create_pairing_authorization_proposal(&other, &transcript, None).unwrap();
    let verified = verify_pairing_authorization_proposal(&proposal, &transcript).unwrap();
    assert!(matches!(
        prepare_pairing_authorization(
            &verified,
            &store,
            &crate::pairing_comparison::unchecked_authority()
        ),
        Err(PairingRootAuthorizationError::DeviceLimitReached {
            active: ACTIVE_DEVICES,
            limit: ACTIVE_DEVICES
        })
    ));
}

#[test]
fn current_active_identity_reuse_is_rejected() {
    let fixture = Fixture::new();
    let (_directory, store) = fixture.store();
    let mut transcript = fixture.transcript.clone();
    transcript.offer.initiator_endpoint_id = IrohEndpointId::from_bytes([21; 32]);
    let proposal =
        create_pairing_authorization_proposal(&fixture.new_device, &transcript, None).unwrap();
    let verified = verify_pairing_authorization_proposal(&proposal, &transcript).unwrap();

    let ceremony = prepare_pairing_authorization(
        &verified,
        &store,
        &crate::pairing_comparison::unchecked_authority(),
    )
    .unwrap();
    let result = authorize_prepared_pairing_device(unlock_root_session(), ceremony, &store);
    assert!(matches!(
        result,
        Err(PairingRootAuthorizationError::ActiveIdentityReuse)
    ));
}

#[test]
fn exact_authorization_replay_is_idempotent() {
    let fixture = Fixture::new();
    let (_directory, store) = fixture.store();
    let first_ceremony = prepare_pairing_authorization(
        &fixture.verified,
        &store,
        &crate::pairing_comparison::unchecked_authority(),
    )
    .unwrap();
    let first =
        authorize_prepared_pairing_device(unlock_root_session(), first_ceremony, &store).unwrap();
    let frontier = store
        .governance()
        .frontier(fixture.root.account_id())
        .unwrap();

    let replay_ceremony = prepare_pairing_authorization(
        &fixture.verified,
        &store,
        &crate::pairing_comparison::unchecked_authority(),
    )
    .unwrap();
    let replay =
        authorize_prepared_pairing_device(unlock_root_session(), replay_ceremony, &store).unwrap();

    assert_eq!(replay.operation(), first.operation());
    assert_eq!(replay.manifest(), first.manifest());
    assert_eq!(
        store
            .governance()
            .frontier(fixture.root.account_id())
            .unwrap(),
        frontier
    );
}

#[test]
fn durable_frontier_race_rejects_prepared_authorization() {
    let fixture = Fixture::new();
    let (_directory, store) = fixture.store();
    let first_ceremony = prepare_pairing_authorization(
        &fixture.verified,
        &store,
        &crate::pairing_comparison::unchecked_authority(),
    )
    .unwrap();
    authorize_prepared_pairing_device(unlock_root_session(), first_ceremony, &store).unwrap();
    let ceremony = prepare_pairing_authorization(
        &fixture.verified,
        &store,
        &crate::pairing_comparison::unchecked_authority(),
    )
    .unwrap();
    let frontier = store
        .governance()
        .frontier(fixture.root.account_id())
        .unwrap();
    let concurrent = DeviceKeyBundle::generate(1, &mut PatternEntropy(60)).unwrap();
    let operation = fixture
        .root
        .authorize_device(
            &concurrent,
            IrohEndpointId::from_bytes([61; 32]),
            GovernanceRefs::new(frontier.clone()).unwrap(),
            3,
        )
        .unwrap();
    store.governance().append(&operation, &frontier).unwrap();

    assert!(matches!(
        authorize_prepared_pairing_device(unlock_root_session(), ceremony, &store),
        Err(PairingRootAuthorizationError::Commit(
            GovernanceManifestCommitError::Governance(
                GovernanceStoreError::FrontierConflict { .. }
            )
        ))
    ));
}

#[test]
fn manifest_authority_mismatch_rolls_back_governance_append() {
    let fixture = Fixture::new();
    let (directory, store) = fixture.store();
    let snapshot = load_current_governance(&store, fixture.root.account_id()).unwrap();
    let output = match plan_authorization(&fixture.root, &fixture.verified, &snapshot).unwrap() {
        AuthorizationPlan::Append(output) => output,
        AuthorizationPlan::Existing(_) => panic!("new device unexpectedly existed"),
    };
    let current =
        validate_complete_governance(fixture.root.account_id(), &fixture.current_operations)
            .unwrap();
    let current_manifest = current.authority_snapshot().unwrap().manifest().clone();
    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(&current_manifest, &fixture.current_operations)
        .unwrap();
    let validated = catalog
        .validated_manifest(current_manifest.manifest_id)
        .unwrap();

    assert!(matches!(
        store.append_governance_with_manifest(
            output.operation(),
            &[fixture.current_head],
            &validated,
        ),
        Err(GovernanceManifestCommitError::AuthorityMismatch)
    ));
    drop(store);

    let reopened = Store::open(Some(directory.path())).unwrap();
    assert_eq!(
        reopened
            .governance()
            .frontier(fixture.root.account_id())
            .unwrap(),
        vec![fixture.current_head]
    );
    assert!(
        reopened
            .governance()
            .get(
                fixture.root.account_id(),
                output.operation().unsigned.governance_op_id,
            )
            .unwrap()
            .is_none()
    );
    assert!(
        reopened
            .manifests()
            .get_trusted(fixture.root.account_id(), current_manifest.manifest_id)
            .unwrap()
            .is_none()
    );
}

#[test]
fn authorization_and_manifest_survive_restart_together() {
    let fixture = Fixture::new();
    let (directory, store) = fixture.store();
    let ceremony = prepare_pairing_authorization(
        &fixture.verified,
        &store,
        &crate::pairing_comparison::unchecked_authority(),
    )
    .unwrap();
    let output =
        authorize_prepared_pairing_device(unlock_root_session(), ceremony, &store).unwrap();
    let operation_id = output.operation().unsigned.governance_op_id;
    let manifest = output.manifest().clone();
    drop(store);

    let reopened = Store::open(Some(directory.path())).unwrap();
    assert!(
        reopened
            .governance()
            .get(fixture.root.account_id(), operation_id)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        reopened
            .manifests()
            .get_trusted(fixture.root.account_id(), manifest.manifest_id)
            .unwrap(),
        Some(manifest)
    );
}

pub(crate) struct Fixture {
    root: RootSigningKey,
    approver: Arc<DeviceKeyBundle>,
    current_source: Arc<DeviceKeyBundle>,
    new_device: DeviceKeyBundle,
    transcript: PairingPreAuthorizationTranscript,
    verified: hub_crypto::VerifiedPairingAuthorizationProposal,
    current_operations: Vec<GovernanceEnvelope>,
    stale_head: hub_core::ids::GovernanceOpId,
    current_head: hub_core::ids::GovernanceOpId,
}

impl Fixture {
    pub(crate) fn new() -> Self {
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let approver = Arc::new(DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap());
        let approver_endpoint = IrohEndpointId::from_bytes([11; 32]);
        let authorize_approver = root
            .authorize_device(
                &approver,
                approver_endpoint,
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let stale_head = authorize_approver.unsigned.governance_op_id;
        let stale = validate_complete_governance(
            root.account_id(),
            std::slice::from_ref(&authorize_approver),
        )
        .unwrap();
        let stale_manifest = stale.authority_snapshot().unwrap().manifest().clone();
        let stale_proof = ManifestGovernanceProof {
            ext: Default::default(),
            version: WireVersion::new(),
            manifest: hub_core::codec::CanonicalBytes::from_value(&(stale_manifest.clone()))
                .expect("canonical manifest fixture"),
            governance_operations: GovernanceProofOperations::new(vec![authorize_approver.clone()])
                .unwrap(),
            checkpoint: None,
        };

        let current_source =
            Arc::new(DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap());
        let authorize_current = root
            .authorize_device(
                &current_source,
                IrohEndpointId::from_bytes([21; 32]),
                GovernanceRefs::new(vec![stale_head]).unwrap(),
                1,
            )
            .unwrap();
        let current_head = authorize_current.unsigned.governance_op_id;

        let new_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(40)).unwrap();
        let session_id = PairingSessionId::from_bytes([41; 16]);
        let offer = PairingSessionOffer {
            version: WireVersion::new(),
            mode: PairingMode::QR,
            session_id,
            expires_at_ms: 300_000,
            initiator_endpoint_id: IrohEndpointId::from_bytes([42; 32]),
            initiator_device_id: new_device.device_id(),
            proposed_device_generation: new_device.generation(),
            signing_public_key: new_device.signing_key().public_key(),
            encryption_public_key: new_device.encryption_key().public_key(),
            direct_addresses: PairingDirectAddresses::new(vec![
                BoundedString::<DIRECT_ADDRESS_STRING_BYTES>::new("127.0.0.1:4040".into()).unwrap(),
            ])
            .unwrap(),
            relay_urls: PairingRelayUrls::new(Vec::new()).unwrap(),
            initiator_nonce: PairingNonce::from_bytes([43; 32]),
        };
        let approver_entry = stale_manifest.id_body.active_devices.as_slice()[0].clone();
        let challenge = PairingApproverChallenge {
            version: WireVersion::new(),
            mode: PairingMode::QR,
            session_id,
            requested_account_id: root.account_id(),
            approver_endpoint_id: approver_endpoint,
            approver_device_id: approver.device_id(),
            approver_device_generation: approver.generation(),
            approver_manifest_id: stale_manifest.manifest_id,
            approver_encryption_public_key: approver_entry.encryption_public_key,
            approver_route: None,
            approver_nonce: PairingNonce::from_bytes([44; 32]),
            manifest_authority:
                hub_core::manifest_authority::ManifestAuthorityCarrier::inline_for_pairing(
                    ManifestProofBytes::new(encode_canonical_body(&stale_proof).unwrap()).unwrap(),
                    session_id,
                    approver.device_id(),
                    approver.generation(),
                    hub_core::wire::Ed25519Signature::from_bytes([45; 64]),
                )
                .unwrap(),

            ext: Default::default(),
        };
        let transcript = PairingPreAuthorizationTranscript {
            version: WireVersion::new(),
            offer,
            challenge,
        };
        let proposal =
            create_pairing_authorization_proposal(&new_device, &transcript, None).unwrap();
        let verified = verify_pairing_authorization_proposal(&proposal, &transcript).unwrap();

        Self {
            root,
            approver,
            current_source,
            new_device,
            transcript,
            verified,
            current_operations: vec![authorize_approver, authorize_current],
            stale_head,
            current_head,
        }
    }

    pub(crate) fn store(&self) -> (tempfile::TempDir, Store) {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let mut frontier = Vec::new();
        for operation in &self.current_operations {
            frontier = store.governance().append(operation, &frontier).unwrap();
        }
        assert_eq!(frontier, vec![self.current_head]);
        (directory, store)
    }

    pub(crate) fn root(&self) -> &RootSigningKey {
        &self.root
    }

    pub(crate) fn approver(&self) -> &Arc<DeviceKeyBundle> {
        &self.approver
    }

    pub(crate) fn new_device(&self) -> &DeviceKeyBundle {
        &self.new_device
    }

    pub(crate) fn current_source(&self) -> &Arc<DeviceKeyBundle> {
        &self.current_source
    }

    pub(crate) fn transcript(&self) -> &PairingPreAuthorizationTranscript {
        &self.transcript
    }

    pub(crate) fn verified(&self) -> &hub_crypto::VerifiedPairingAuthorizationProposal {
        &self.verified
    }

    pub(crate) const fn current_head(&self) -> hub_core::ids::GovernanceOpId {
        self.current_head
    }
}

pub(crate) fn unlock_root_session() -> hub_crypto::RootVaultSession {
    let mnemonic = AccountMnemonic::import(MNEMONIC).unwrap();
    let password = VaultPassword::new("pairing-root-test");
    let record =
        VaultRecord::seal_root_password(&mnemonic, &password, &mut PatternEntropy(80)).unwrap();
    record
        .unlock_root_password(&password, &mut UnlockThrottle::default(), 0)
        .unwrap()
}

#[test]
fn pending_authorization_survives_reopen_and_never_grants_manifest_membership() {
    let fixture = Fixture::new();
    let (directory, store) = fixture.store();
    let ceremony = prepare_pairing_authorization(
        &fixture.verified,
        &store,
        &crate::pairing_comparison::unchecked_authority(),
    )
    .unwrap();
    let output =
        authorize_prepared_pairing_device(unlock_root_session(), ceremony, &store).unwrap();
    let expected = output.manifest().clone();
    let expected_id = output.operation().unsigned.governance_op_id;
    drop(store);
    let reopened = Store::open(Some(directory.path())).unwrap();
    let current = load_current_governance(&reopened, fixture.root.account_id()).unwrap();
    assert_eq!(
        current.complete().authority_snapshot().unwrap().manifest(),
        &expected
    );
    let generation = &current
        .complete()
        .reduction()
        .devices
        .iter()
        .find(|device| device.device_id == fixture.new_device.device_id())
        .unwrap()
        .generations[0];
    assert!(generation.pending);
    assert!(!generation.active);
    assert_eq!(generation.selected_authorization_id, Some(expected_id));
    assert!(
        expected
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .all(|entry| entry.device_id != fixture.new_device.device_id())
    );
    assert!(
        super::super::pairing_activation::activate_installed_pairing(
            &reopened,
            fixture.root.account_id(),
            &fixture.new_device
        )
        .is_err()
    );
}

#[test]
fn activation_closure_is_sorted_before_commit_even_when_activation_id_is_not_last() {
    use hub_core::{governance::DeviceActivatedPayload, pairing_bootstrap::PairingBootstrapHash};
    let fixture = Fixture::new();
    let (_directory, store) = fixture.store();
    let ceremony = prepare_pairing_authorization(
        &fixture.verified,
        &store,
        &crate::pairing_comparison::unchecked_authority(),
    )
    .unwrap();
    let pending =
        authorize_prepared_pairing_device(unlock_root_session(), ceremony, &store).unwrap();
    let largest_id = pending
        .governance()
        .operations()
        .last()
        .unwrap()
        .unsigned
        .governance_op_id;
    let activation = (1..=255)
        .find_map(|marker| {
            let activation = fixture
                .new_device
                .signing_key()
                .activate_device(
                    DeviceActivatedPayload {
                        ext: Default::default(),
                        version: WireVersion::new(),
                        account_id: fixture.root.account_id(),
                        device_id: fixture.new_device.device_id(),
                        device_generation: fixture.new_device.generation(),
                        authorization_op_id: pending.operation().unsigned.governance_op_id,
                        bootstrap_hash: PairingBootstrapHash::from_bytes([marker; 32]),
                    },
                    GovernanceRefs::new(pending.governance().frontier().to_vec()).unwrap(),
                    3,
                )
                .unwrap();
            (activation.unsigned.governance_op_id < largest_id).then_some(activation)
        })
        .expect("fixture must exercise an activation ID before an existing ID");
    let authority =
        crate::pairing_activation::accept_pairing_activation(&store, &activation).unwrap();
    assert!(
        authority
            .operations()
            .windows(2)
            .all(|pair| pair[0].unsigned.governance_op_id < pair[1].unsigned.governance_op_id)
    );
    assert_eq!(
        store
            .governance()
            .frontier(fixture.root.account_id())
            .unwrap(),
        authority.governance().reduction().governance_heads
    );
    assert!(
        authority
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|device| device.device_id == fixture.new_device.device_id())
    );
}
