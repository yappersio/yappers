use hub_core::{
    bounded::BoundedString,
    codec::{CanonicalBody, decode_canonical_body, encode_canonical_body},
    device_sync::SyncHeads,
    document::SyncDocumentDescriptor,
    governance::{
        DocumentIdBody, GovernanceRefs, ScopeIdBody, derive_document_id, derive_scope_id,
    },
    ids::{GovernanceOpId, IrohEndpointId, MailboxInboxId, PairingSessionId},
    limits::{
        DIRECT_ADDRESS_STRING_BYTES, PAIRING_BOOTSTRAP_BUNDLE_BYTES,
        PAIRING_BOOTSTRAP_CIPHERTEXT_BYTES, PAIRING_BOOTSTRAP_CONFIRMATION_BYTES,
        PAIRING_BOOTSTRAP_ENVELOPE_BYTES,
    },
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, DirectAddresses,
        GovernanceProofOperations, ManifestGovernanceProof, ManifestIdBody, ManifestProofBytes,
        RelayUrls, TransportBindingUnsigned, derive_manifest_id,
    },
    pairing::{
        PairingApproverChallenge, PairingDirectAddresses, PairingPreAuthorizationTranscript,
        PairingRelayUrls, PairingSessionOffer, PairingSessionSecret,
        derive_pairing_transcript_digest,
    },
    pairing_bootstrap::{
        PairingBootstrapBundle, PairingBootstrapCatchUpPlan, PairingBootstrapCiphertext,
        PairingBootstrapConfirmation, PairingBootstrapDocumentHint, PairingBootstrapDocuments,
        PairingBootstrapEnvelope,
    },
    wire::{DocumentKind, PairingConfirmationCiphertext, PairingMode, PairingNonce, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, PairingExporterSecret,
    RootSigningKey, open_pairing_bootstrap, open_pairing_bootstrap_confirmation,
    seal_pairing_bootstrap, seal_pairing_bootstrap_confirmation,
};

const GOLDEN: &str = include_str!("../../../testdata/wire-protocol/pairing-bootstrap-vectors.txt");

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        self.0 = self.0.wrapping_add(1);
        destination.fill(self.0);
        Ok(())
    }
}

#[test]
fn bootstrap_and_open_confirmation_are_bound_and_root_free() {
    let fixture = Fixture::new();
    let secret = PairingSessionSecret::from_bytes([70; 32]);
    let exporter = PairingExporterSecret::try_from_bytes([71; 32]).unwrap();
    let envelope = seal_pairing_bootstrap(
        &secret,
        &exporter,
        &fixture.transcript,
        &fixture.bundle,
        &mut PatternEntropy(80),
    )
    .unwrap();
    let opened = open_pairing_bootstrap(
        fixture.initiator.encryption_key(),
        &secret,
        &exporter,
        &fixture.transcript,
        &envelope,
    )
    .unwrap();
    assert_eq!(opened.bundle(), &fixture.bundle);

    let confirmation = seal_pairing_bootstrap_confirmation(
        &secret,
        &exporter,
        &fixture.transcript,
        &opened,
        &mut PatternEntropy(90),
    )
    .unwrap();
    assert_ne!(confirmation.encapsulation, envelope.encapsulation);
    open_pairing_bootstrap_confirmation(
        fixture.approver.encryption_key(),
        &secret,
        &exporter,
        &fixture.transcript,
        &envelope,
        &confirmation,
    )
    .unwrap();
    assert!(
        open_pairing_bootstrap_confirmation(
            fixture.initiator.encryption_key(),
            &secret,
            &exporter,
            &fixture.transcript,
            &envelope,
            &confirmation,
        )
        .is_err()
    );

    let mut tampered = confirmation.clone();
    let mut bytes = *tampered.ciphertext.as_bytes();
    bytes[0] ^= 1;
    tampered.ciphertext = PairingConfirmationCiphertext::from_bytes(bytes);
    assert!(
        open_pairing_bootstrap_confirmation(
            fixture.approver.encryption_key(),
            &secret,
            &exporter,
            &fixture.transcript,
            &envelope,
            &tampered,
        )
        .is_err()
    );

    let vectors = parse_vectors(GOLDEN);
    assert_eq!(
        vectors["bootstrap-hash"],
        envelope.bootstrap_hash.as_bytes()
    );
    assert_eq!(
        vectors["bootstrap-encapsulation"],
        envelope.encapsulation.as_bytes()
    );
    assert_eq!(
        vectors["bootstrap-ciphertext-hash"],
        blake3::hash(envelope.ciphertext.as_slice()).as_bytes()
    );
    assert_eq!(
        vectors["bootstrap-envelope-hash"],
        blake3::hash(&encode_canonical_body(&envelope).unwrap()).as_bytes()
    );
    assert_eq!(
        vectors["confirmation-encapsulation"],
        confirmation.encapsulation.as_bytes()
    );
    assert_eq!(
        vectors["confirmation-ciphertext"],
        confirmation.ciphertext.as_bytes()
    );
    assert_eq!(
        vectors["confirmation-body-hash"],
        blake3::hash(&encode_canonical_body(&confirmation).unwrap()).as_bytes()
    );

    let encoded = encode_canonical_body(&fixture.bundle).unwrap();
    let mnemonic = bip39::Mnemonic::parse(MNEMONIC).unwrap();
    let seed = mnemonic.to_seed_normalized("");
    let (_, hkdf) = hkdf::Hkdf::<sha2::Sha256>::extract(Some(b"hub.account-root.v1"), &seed);
    let mut root_seed = [0_u8; 32];
    hkdf.expand(b"m/hub/1/account-root", &mut root_seed)
        .unwrap();
    assert!(
        !encoded
            .windows(MNEMONIC.len())
            .any(|window| window == MNEMONIC.as_bytes())
    );
    assert!(!encoded.windows(seed.len()).any(|window| window == seed));
    assert!(
        !encoded
            .windows(root_seed.len())
            .any(|window| window == root_seed)
    );
    assert!(!format!("{:?}", envelope).contains("ciphertext"));
}

#[test]
fn bootstrap_rejects_secret_exporter_binding_and_ciphertext_swaps() {
    let fixture = Fixture::new();
    let secret = PairingSessionSecret::from_bytes([70; 32]);
    let exporter = PairingExporterSecret::try_from_bytes([71; 32]).unwrap();
    let envelope = seal_pairing_bootstrap(
        &secret,
        &exporter,
        &fixture.transcript,
        &fixture.bundle,
        &mut PatternEntropy(80),
    )
    .unwrap();

    let wrong_secret = PairingSessionSecret::from_bytes([72; 32]);
    assert!(
        open_pairing_bootstrap(
            fixture.initiator.encryption_key(),
            &wrong_secret,
            &exporter,
            &fixture.transcript,
            &envelope
        )
        .is_err()
    );
    let wrong_exporter = PairingExporterSecret::try_from_bytes([73; 32]).unwrap();
    assert!(
        open_pairing_bootstrap(
            fixture.initiator.encryption_key(),
            &secret,
            &wrong_exporter,
            &fixture.transcript,
            &envelope
        )
        .is_err()
    );

    assert!(
        open_pairing_bootstrap(
            fixture.approver.encryption_key(),
            &secret,
            &exporter,
            &fixture.transcript,
            &envelope,
        )
        .is_err()
    );

    let mut wrong_transcript = fixture.transcript.clone();
    wrong_transcript.offer.initiator_nonce = PairingNonce::from_bytes([79; 32]);
    assert!(
        open_pairing_bootstrap(
            fixture.initiator.encryption_key(),
            &secret,
            &exporter,
            &wrong_transcript,
            &envelope,
        )
        .is_err()
    );

    let mut changed = envelope.clone();
    changed.authorization_operation_id = GovernanceOpId::from_bytes([74; 32]);
    assert!(
        open_pairing_bootstrap(
            fixture.initiator.encryption_key(),
            &secret,
            &exporter,
            &fixture.transcript,
            &changed
        )
        .is_err()
    );

    let mut changed_hash = envelope.clone();
    changed_hash.bootstrap_hash =
        hub_core::pairing_bootstrap::PairingBootstrapHash::from_bytes([75; 32]);
    assert!(
        open_pairing_bootstrap(
            fixture.initiator.encryption_key(),
            &secret,
            &exporter,
            &fixture.transcript,
            &changed_hash,
        )
        .is_err()
    );

    let mut changed_encapsulation = envelope.clone();
    changed_encapsulation.encapsulation = hub_core::wire::HpkeEncapsulation::from_bytes([76; 32]);
    assert!(
        open_pairing_bootstrap(
            fixture.initiator.encryption_key(),
            &secret,
            &exporter,
            &fixture.transcript,
            &changed_encapsulation,
        )
        .is_err()
    );

    let mut changed = envelope.clone();
    let mut ciphertext = changed.ciphertext.clone().into_inner();
    ciphertext[0] ^= 1;
    changed.ciphertext = PairingBootstrapCiphertext::new(ciphertext).unwrap();
    assert!(
        open_pairing_bootstrap(
            fixture.initiator.encryption_key(),
            &secret,
            &exporter,
            &fixture.transcript,
            &changed
        )
        .is_err()
    );

    let opened = open_pairing_bootstrap(
        fixture.initiator.encryption_key(),
        &secret,
        &exporter,
        &fixture.transcript,
        &envelope,
    )
    .unwrap();
    let confirmation = seal_pairing_bootstrap_confirmation(
        &secret,
        &exporter,
        &fixture.transcript,
        &opened,
        &mut PatternEntropy(90),
    )
    .unwrap();
    let mut reflected = confirmation.clone();
    reflected.encapsulation = envelope.encapsulation;
    assert!(
        open_pairing_bootstrap_confirmation(
            fixture.approver.encryption_key(),
            &secret,
            &exporter,
            &fixture.transcript,
            &envelope,
            &reflected,
        )
        .is_err()
    );
    let mut changed_confirmation_hash = confirmation;
    changed_confirmation_hash.bootstrap_hash =
        hub_core::pairing_bootstrap::PairingBootstrapHash::from_bytes([77; 32]);
    assert!(
        open_pairing_bootstrap_confirmation(
            fixture.approver.encryption_key(),
            &secret,
            &exporter,
            &fixture.transcript,
            &envelope,
            &changed_confirmation_hash,
        )
        .is_err()
    );
}

#[test]
fn bootstrap_requires_complete_bounded_catch_up_scans() {
    let fixture = Fixture::new();
    let mut incomplete = fixture.bundle.clone();
    incomplete.catch_up.require_complete_governance = false;
    assert!(incomplete.validate_shape().is_err());

    let mut oversized = fixture.bundle.clone();
    oversized.catch_up.governance_page_records = 513;
    assert!(oversized.validate_shape().is_err());

    let account = fixture.bundle.manifest.id_body.account_id;
    let id_body = DocumentIdBody {
        version: WireVersion::new(),
        scope_id: derive_scope_id(&ScopeIdBody::account(account)).unwrap(),
        document_kind: DocumentKind::ACCOUNT_CORE,
        partition: 0,
        generation: 1,
    };
    let hint = PairingBootstrapDocumentHint {
        document_id: derive_document_id(&id_body).unwrap(),
        document: SyncDocumentDescriptor::account(id_body),
        heads: SyncHeads::new(Vec::new()).unwrap(),
    };
    assert!(PairingBootstrapDocuments::new(vec![hint.clone(); 256]).is_ok());
    assert!(PairingBootstrapDocuments::new(vec![hint; 257]).is_err());

    assert_eq!(
        PairingBootstrapBundle::MAX_BODY_BYTES,
        PAIRING_BOOTSTRAP_BUNDLE_BYTES
    );
    assert_eq!(
        PairingBootstrapEnvelope::MAX_BODY_BYTES,
        PAIRING_BOOTSTRAP_ENVELOPE_BYTES
    );
    assert_eq!(
        PairingBootstrapConfirmation::MAX_BODY_BYTES,
        PAIRING_BOOTSTRAP_CONFIRMATION_BYTES
    );
    assert!(
        PairingBootstrapCiphertext::new(vec![0; PAIRING_BOOTSTRAP_CIPHERTEXT_BYTES + 1]).is_err()
    );
    assert!(
        decode_canonical_body::<PairingBootstrapBundle>(&vec![
            0;
            PAIRING_BOOTSTRAP_BUNDLE_BYTES + 1
        ])
        .is_err()
    );
    assert!(
        decode_canonical_body::<PairingBootstrapEnvelope>(&vec![
            0;
            PAIRING_BOOTSTRAP_ENVELOPE_BYTES
                + 1
        ])
        .is_err()
    );
}

#[test]
#[ignore = "manual pairing bootstrap vector regeneration"]
fn print_pairing_bootstrap_vectors() {
    let fixture = Fixture::new();
    let secret = PairingSessionSecret::from_bytes([70; 32]);
    let exporter = PairingExporterSecret::try_from_bytes([71; 32]).unwrap();
    let envelope = seal_pairing_bootstrap(
        &secret,
        &exporter,
        &fixture.transcript,
        &fixture.bundle,
        &mut PatternEntropy(80),
    )
    .unwrap();
    let opened = open_pairing_bootstrap(
        fixture.initiator.encryption_key(),
        &secret,
        &exporter,
        &fixture.transcript,
        &envelope,
    )
    .unwrap();
    let confirmation = seal_pairing_bootstrap_confirmation(
        &secret,
        &exporter,
        &fixture.transcript,
        &opened,
        &mut PatternEntropy(90),
    )
    .unwrap();
    println!("bootstrap-hash={}", hex(envelope.bootstrap_hash.as_bytes()));
    println!(
        "bootstrap-encapsulation={}",
        hex(envelope.encapsulation.as_bytes())
    );
    println!(
        "bootstrap-ciphertext-hash={}",
        hex(blake3::hash(envelope.ciphertext.as_slice()).as_bytes())
    );
    println!(
        "bootstrap-envelope-hash={}",
        hex(blake3::hash(&encode_canonical_body(&envelope).unwrap()).as_bytes())
    );
    println!(
        "confirmation-encapsulation={}",
        hex(confirmation.encapsulation.as_bytes())
    );
    println!(
        "confirmation-ciphertext={}",
        hex(confirmation.ciphertext.as_bytes())
    );
    println!(
        "confirmation-body-hash={}",
        hex(blake3::hash(&encode_canonical_body(&confirmation).unwrap()).as_bytes())
    );
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn parse_vectors(input: &str) -> std::collections::BTreeMap<&str, Vec<u8>> {
    input
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let (name, value) = line.split_once('=').unwrap();
            let bytes = (0..value.len())
                .step_by(2)
                .map(|index| u8::from_str_radix(&value[index..index + 2], 16).unwrap())
                .collect();
            (name, bytes)
        })
        .collect()
}

struct Fixture {
    approver: DeviceKeyBundle,
    initiator: DeviceKeyBundle,
    transcript: PairingPreAuthorizationTranscript,
    bundle: PairingBootstrapBundle,
}

impl Fixture {
    fn new() -> Self {
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let mailbox = MailboxInboxId::from_bytes([30; 32]);
        let approver = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
        let initiator = DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap();
        let approver_endpoint = IrohEndpointId::from_bytes([31; 32]);
        let initiator_endpoint = IrohEndpointId::from_bytes([32; 32]);
        let approver_binding = binding(&root, &approver, approver_endpoint);
        let authorize_approver = root
            .authorize_device(
                &approver,
                approver_binding.clone(),
                mailbox,
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let stale_manifest = manifest(
            &root,
            mailbox,
            1,
            authorize_approver.unsigned.governance_op_id,
            vec![entry(&approver, approver_binding)],
        );
        let stale_proof = ManifestGovernanceProof {
            version: WireVersion::new(),
            manifest: stale_manifest.clone(),
            governance_operations: GovernanceProofOperations::new(vec![authorize_approver.clone()])
                .unwrap(),
            checkpoint: None,
        };
        let offer = PairingSessionOffer {
            version: WireVersion::new(),
            mode: PairingMode::QR,
            session_id: PairingSessionId::from_bytes([33; 16]),
            expires_at_ms: 300_000,
            initiator_endpoint_id: initiator_endpoint,
            initiator_device_id: initiator.device_id(),
            proposed_device_generation: initiator.generation(),
            signing_public_key: initiator.signing_key().public_key(),
            encryption_public_key: initiator.encryption_key().public_key(),
            direct_addresses: PairingDirectAddresses::new(vec![
                BoundedString::<DIRECT_ADDRESS_STRING_BYTES>::new("127.0.0.1:4040".into()).unwrap(),
            ])
            .unwrap(),
            relay_urls: PairingRelayUrls::new(Vec::new()).unwrap(),
            initiator_nonce: PairingNonce::from_bytes([34; 32]),
        };
        let transcript = PairingPreAuthorizationTranscript {
            version: WireVersion::new(),
            challenge: PairingApproverChallenge {
                version: WireVersion::new(),
                mode: PairingMode::QR,
                session_id: offer.session_id,
                requested_account_id: root.account_id(),
                approver_endpoint_id: approver_endpoint,
                approver_device_id: approver.device_id(),
                approver_device_generation: approver.generation(),
                approver_manifest_id: stale_manifest.manifest_id,
                approver_encryption_public_key: approver.encryption_key().public_key(),
                approver_nonce: PairingNonce::from_bytes([35; 32]),
                manifest_governance_proof: ManifestProofBytes::new(
                    encode_canonical_body(&stale_proof).unwrap(),
                )
                .unwrap(),
            },
            offer,
        };
        let initiator_binding = initiator
            .sign_transport_binding(TransportBindingUnsigned {
                version: WireVersion::new(),
                account_id: root.account_id(),
                device_id: initiator.device_id(),
                device_generation: initiator.generation(),
                iroh_endpoint_id: initiator_endpoint,
                addressing_generation: 1,
                direct_addresses: DirectAddresses::new(
                    transcript.offer.direct_addresses.clone().into_inner(),
                )
                .unwrap(),
                relay_urls: RelayUrls::new(transcript.offer.relay_urls.clone().into_inner())
                    .unwrap(),
            })
            .unwrap();
        let authorization = root
            .authorize_device(
                &initiator,
                initiator_binding.clone(),
                mailbox,
                GovernanceRefs::new(vec![authorize_approver.unsigned.governance_op_id]).unwrap(),
                1,
            )
            .unwrap();
        let current_manifest = manifest(
            &root,
            mailbox,
            2,
            authorization.unsigned.governance_op_id,
            vec![
                entry(
                    &approver,
                    stale_manifest.id_body.active_devices.as_slice()[0]
                        .transport_binding
                        .clone(),
                ),
                entry(&initiator, initiator_binding),
            ],
        );
        let governance_heads = current_manifest.id_body.governance_heads.clone();
        let bundle = PairingBootstrapBundle {
            version: WireVersion::new(),
            session_id: transcript.offer.session_id,
            transcript_digest: derive_pairing_transcript_digest(&transcript).unwrap(),
            authorization_operation_id: authorization.unsigned.governance_op_id,
            authorization_operation: authorization,
            manifest: current_manifest,
            catch_up: PairingBootstrapCatchUpPlan {
                governance_heads,
                governance_page_records: 512,
                document_catalog_page_records: 256,
                require_complete_governance: true,
                require_complete_document_catalog: true,
            },
            document_hints: PairingBootstrapDocuments::new(Vec::new()).unwrap(),
        };
        Self {
            approver,
            initiator,
            transcript,
            bundle,
        }
    }
}

fn binding(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    endpoint: IrohEndpointId,
) -> hub_core::manifest::TransportBinding {
    device
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id: root.account_id(),
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: endpoint,
            addressing_generation: 1,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap()
}

fn entry(
    device: &DeviceKeyBundle,
    transport_binding: hub_core::manifest::TransportBinding,
) -> ActiveDeviceEntry {
    ActiveDeviceEntry {
        device_id: device.device_id(),
        device_generation: device.generation(),
        signing_public_key: device.signing_key().public_key(),
        encryption_public_key: device.encryption_key().public_key(),
        transport_binding,
    }
}

fn manifest(
    root: &RootSigningKey,
    mailbox: MailboxInboxId,
    generation: u32,
    head: GovernanceOpId,
    mut entries: Vec<ActiveDeviceEntry>,
) -> DeviceManifest {
    entries.sort_by_key(|value| value.device_id);
    let id_body = ManifestIdBody {
        version: WireVersion::new(),
        account_id: root.account_id(),
        generation,
        governance_heads: GovernanceRefs::new(vec![head]).unwrap(),
        active_devices: ActiveDevices::new(entries).unwrap(),
        mailbox_inbox_id: mailbox,
    };
    DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&id_body).unwrap(),
        id_body,
    }
}
