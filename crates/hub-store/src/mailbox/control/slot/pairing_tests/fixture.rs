//! Real PSK-opened bootstrap, platform vault, pending journal, seed and accepted activation.
use super::*;
use crate::mailbox::test_support::{TestAccount, owner_image};
use hub_core::{
    bounded::BoundedVec,
    governance::{DeviceActivatedPayload, GovernanceRefs},
    mailbox::{
        bootstrap::{MailboxBootstrapSeed, PairingBootstrapAccountRoute},
        provisioning::{ActivationRule, RosterSlot},
        ticket::DeviceCertificate,
    },
    manifest::ManifestGovernanceProof,
    pairing::{PairingSessionSecret, derive_pairing_transcript_digest},
    pairing_bootstrap::{
        PairingBootstrapBundle, PairingBootstrapCatchUpPlan, PairingBootstrapDocuments,
        derive_pairing_bootstrap_hash,
    },
    wire::WireVersion,
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, IrohEndpointSecret, PairingExporterSecret, VaultRecord,
};
use hub_viewbase::{ManifestCatalog, ValidatedMailboxAuthority};

/// Actual installed pairing whose broader catalog catch-up has not been finalized.
pub(super) struct Pending {
    /// Isolated current-format account store.
    pub(super) store: crate::Store,
    /// Root account authorized by its durable governance.
    pub(super) account: AccountId,
    /// Joiner-held credentials matching the platform-protected vault.
    pub(super) device: DeviceKeyBundle,
    /// Exact bound pairing workflow.
    pub(super) session: hub_core::ids::PairingSessionId,
    /// Root-selected pending authorization.
    pub(super) authorization: GovernanceOpId,
    /// Self-activation for the exact installed bootstrap hash.
    pub(super) activation: CanonicalBytes<GovernanceEnvelope, 2048>,
    _directory: tempfile::TempDir,
}
impl Pending {
    /// Installs and self-activates through the actual durable repository APIs.
    pub(super) fn new() -> Self {
        Self::build(true)
    }
    /// Installs credentials but leaves the prepared activation out of accepted authority.
    pub(super) fn before_activation() -> Self {
        Self::build(false)
    }
    fn build(commit_activation: bool) -> Self {
        let device = DeviceKeyBundle::generate(1, &mut Entropy(181)).unwrap();
        let endpoint = IrohEndpointSecret::from_bytes([41; 32]);
        let mut transcript = super::transcript::transcript(
            &device,
            hub_core::ids::PairingSessionId::from_bytes([40; 16]),
        );
        transcript.offer.initiator_endpoint_id = endpoint.endpoint_id();
        let session = transcript.offer.session_id;
        let proposal =
            hub_crypto::create_pairing_authorization_proposal(&device, &transcript, None).unwrap();
        let proof: ManifestGovernanceProof = decode_canonical_body(
            transcript
                .challenge
                .manifest_authority
                .inline_manifest_proof
                .as_ref()
                .unwrap()
                .as_slice(),
        )
        .unwrap();
        let words = AccountMnemonic::import("abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about").unwrap();
        let root = words.derive_root_signing_key().unwrap();
        let account = root.account_id();
        let approver = DeviceKeyBundle::generate(1, &mut Entropy(20)).unwrap();
        let authority = ValidatedMailboxAuthority::validate(
            account,
            proof.governance_operations.as_slice().to_vec(),
        )
        .unwrap();
        let approver_certificate = root
            .sign_mailbox_device_certificate(DeviceCertificate {
                device_id: approver.device_id(),
                device_generation: approver.generation(),
                signing_key: approver.signing_key().public_key().into_bytes(),
                encryption_key: approver.encryption_key().public_key().into_bytes(),
                pending: false,
                authorization_id: proof
                    .governance_operations
                    .as_slice()
                    .first()
                    .unwrap()
                    .unsigned
                    .governance_op_id
                    .into_bytes(),
                root_signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            })
            .unwrap();
        let mut owner_fixture = Fixture::new();
        owner_fixture.local = TestAccount {
            mnemonic: words,
            root,
            device: approver,
            endpoint: IrohEndpointSecret::from_bytes([31; 32]),
            authority,
            certificate: approver_certificate,
        };
        let root = &owner_fixture.local.root;
        let operation = root
            .authorize_pending_device(
                &device,
                endpoint.endpoint_id(),
                GovernanceRefs::new(
                    proof
                        .manifest
                        .decode()
                        .unwrap()
                        .id_body
                        .governance_heads
                        .as_slice()
                        .to_vec(),
                )
                .unwrap(),
                1,
            )
            .unwrap();
        let authorization = operation.unsigned.governance_op_id;
        let certificate = root
            .sign_mailbox_device_certificate(DeviceCertificate {
                device_id: device.device_id(),
                device_generation: device.generation(),
                signing_key: device.signing_key().public_key().into_bytes(),
                encryption_key: device.encryption_key().public_key().into_bytes(),
                pending: true,
                authorization_id: authorization.into_bytes(),
                root_signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            })
            .unwrap();
        let mut state = owner_image(&owner_fixture, 1, 1, 1);
        let rule = CanonicalBytes::from_value(&ActivationRule {
            account,
            device: device.device_id(),
            generation: device.generation(),
            signing_key: certificate.signing_key,
            authorization_id: authorization.into_bytes(),
            ext: Default::default(),
        })
        .unwrap();
        state.rosters = BoundedVec::new(
            state
                .rosters
                .as_slice()
                .iter()
                .map(|exact| {
                    let mut roster = exact.decode().unwrap();
                    let key = device
                        .derive_mailbox_slot(roster.store_id, roster.allocation)
                        .unwrap();
                    let mut slots = roster.slots.as_slice().to_vec();
                    slots.push(
                        CanonicalBytes::from_value(&RosterSlot {
                            slot: slot_id(key.public_key(), roster.store_id).unwrap(),
                            slot_key: key.public_key().into_bytes(),
                            pending: true,
                            activation_rule: Some(rule.clone()),
                            ext: Default::default(),
                        })
                        .unwrap(),
                    );
                    slots.sort_by_key(|slot| slot.decode().unwrap().slot);
                    roster.slots = BoundedVec::new(slots).unwrap();
                    roster.revision += 1;
                    let secrets = owner_fixture
                        .local
                        .mnemonic
                        .derive_mailbox_root(roster.store_id)
                        .unwrap();
                    CanonicalBytes::from_value(
                        &secrets
                            .recovery_signing()
                            .sign_root_slot_roster(owner_service().public_key(), roster)
                            .unwrap(),
                    )
                    .unwrap()
                })
                .collect(),
        )
        .unwrap();
        state.certificates =
            BoundedVec::new(vec![CanonicalBytes::from_value(&certificate).unwrap()]).unwrap();
        let seed = MailboxBootstrapSeed {
            mrs: state.mrs,
            epoch: state.epoch,
            authority_epoch: state.authority_epoch,
            request_epoch: state.request_epoch,
            rosters: BoundedVec::new(state.rosters.as_slice().to_vec()).unwrap(),
            certificate: CanonicalBytes::from_value(&certificate).unwrap(),
            root_bootstrap: state.root_bootstrap.clone(),
            own_authority: state.own_authority.clone(),
            ext: Default::default(),
        };
        let mut operations = proof.governance_operations.into_inner();
        operations.push(operation.clone());
        let pending = ValidatedMailboxAuthority::validate(account, operations.clone()).unwrap();
        let manifest = pending.manifest().unwrap();
        let bundle = PairingBootstrapBundle {
            version: WireVersion::new(),
            session_id: session,
            transcript_digest: derive_pairing_transcript_digest(&transcript).unwrap(),
            authorization_operation_id: authorization,
            authorization_operation: operation,
            manifest: CanonicalBytes::from_value(manifest).unwrap(),
            source_device_id: transcript.challenge.approver_device_id,
            source_device_generation: 1,
            source_endpoint_id: transcript.challenge.approver_endpoint_id,
            source_route: None,
            account_route: Some(
                CanonicalBytes::from_value(&PairingBootstrapAccountRoute {
                    mailbox: CanonicalBytes::from_value(&seed).unwrap(),
                    ext: Default::default(),
                })
                .unwrap(),
            ),
            catch_up: PairingBootstrapCatchUpPlan {
                governance_heads: manifest.id_body.governance_heads.clone(),
                governance_page_records: 512,
                document_catalog_page_records: 256,
                require_complete_governance: true,
                require_complete_document_catalog: true,
            },
            document_hints: PairingBootstrapDocuments::new(Vec::new()).unwrap(),
            ext: Default::default(),
        };
        let directory = tempfile::tempdir().unwrap();
        let store = crate::Store::open(Some(directory.path())).unwrap();
        let vault =
            VaultRecord::seal_device_windows(account, &device, &endpoint, &mut Entropy(201))
                .unwrap();
        let paired = crate::PairedIdentity::new(vault, transcript.clone(), proposal).unwrap();
        store.begin_pairing_attempt(session).unwrap();
        store.bind_pairing_attempt(&paired).unwrap();
        store.stage_paired_identity(&paired).unwrap();
        let secret = PairingSessionSecret::from_bytes([70; 32]);
        let exporter = PairingExporterSecret::try_from_bytes([71; 32]).unwrap();
        let envelope = hub_crypto::seal_pairing_bootstrap(
            &secret,
            &exporter,
            &transcript,
            &bundle,
            &mut Entropy(211),
        )
        .unwrap();
        let opened = hub_crypto::open_pairing_bootstrap(
            device.encryption_key(),
            &secret,
            &exporter,
            &transcript,
            &envelope,
        )
        .unwrap();
        store
            .pairing_bootstraps()
            .install_opened_for_pending_identity(&opened, &operations)
            .unwrap();
        let prepared = store
            .mailbox()
            .prepare_control_authority(account, pending)
            .unwrap();
        let image = store
            .mailbox()
            .prepare_control_image(account, state, |_| Some(owner_service().public_key()))
            .unwrap();
        store
            .install_pairing_mailbox(prepared, Some(image))
            .unwrap();
        let activation = device
            .signing_key()
            .activate_device(
                DeviceActivatedPayload {
                    version: WireVersion::new(),
                    account_id: account,
                    device_id: device.device_id(),
                    device_generation: device.generation(),
                    authorization_op_id: authorization,
                    bootstrap_hash: derive_pairing_bootstrap_hash(&bundle).unwrap(),
                    ext: Default::default(),
                },
                GovernanceRefs::new(vec![authorization]).unwrap(),
                2,
            )
            .unwrap();
        operations.push(activation.clone());
        let active = ValidatedMailboxAuthority::validate(account, operations.clone()).unwrap();
        let mut catalog = ManifestCatalog::new();
        catalog
            .validate_and_insert(active.manifest().unwrap(), &operations)
            .unwrap();
        let manifest = catalog
            .validated_manifest(active.manifest().unwrap().manifest_id)
            .unwrap();
        let prepared = store
            .mailbox()
            .prepare_control_authority(account, active)
            .unwrap();
        if commit_activation {
            store
                .commit_pairing_activation(
                    &activation,
                    bundle.catch_up.governance_heads.as_slice(),
                    &manifest,
                    prepared,
                )
                .unwrap();
        }
        Self {
            store,
            account,
            device,
            session,
            authorization,
            activation: CanonicalBytes::from_value(&activation).unwrap(),
            _directory: directory,
        }
    }
}
