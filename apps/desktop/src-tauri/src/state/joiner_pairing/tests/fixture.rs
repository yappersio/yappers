use std::{path::Path, sync::Arc};

use hub_core::{
    bounded::BoundedString,
    codec::encode_canonical_body,
    governance::GovernanceRefs,
    ids::PairingSessionId,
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
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, IrohEndpointSecret, OsEntropy, VaultRecord,
    create_pairing_authorization_proposal,
};
use hub_store::{PairedIdentity, Store};
use hub_viewbase::validate_complete_governance;

use super::TIMEOUT;

pub(in crate::state) async fn seed_attempt(
    directory: &Path,
    marker: u8,
    journal: bool,
    vault: bool,
    discarding: bool,
) -> PairingSessionId {
    let root = AccountMnemonic::import("abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about")
        .unwrap().derive_root_signing_key().unwrap();
    let approver = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let device = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let approver_endpoint = IrohEndpointSecret::generate(&mut OsEntropy).unwrap();
    let endpoint = IrohEndpointSecret::generate(&mut OsEntropy).unwrap();
    let authorization = root
        .authorize_device(
            &approver,
            approver_endpoint.endpoint_id(),
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    let operations = vec![authorization];
    let manifest = validate_complete_governance(root.account_id(), &operations)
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
        governance_operations: GovernanceProofOperations::new(operations).unwrap(),
        checkpoint: None,
    };
    let session_id = PairingSessionId::from_bytes([marker; 16]);
    let binding = approver
        .sign_manifest_authority_binding(ManifestAuthorityBindingUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            subject: ManifestAuthoritySubject::Pairing(session_id),
            signer_device_id: approver.device_id(),
            signer_device_generation: approver.generation(),
            commitment: ManifestAuthorityCommitment::from_manifest_and_envelopes(
                &manifest,
                proof.governance_operations.as_slice(),
            )
            .unwrap(),
        })
        .unwrap();
    let transcript = PairingPreAuthorizationTranscript {
        version: WireVersion::new(),
        offer: PairingSessionOffer {
            version: WireVersion::new(),
            mode: PairingMode::QR,
            session_id,
            expires_at_ms: 300_000,
            initiator_endpoint_id: endpoint.endpoint_id(),
            initiator_device_id: device.device_id(),
            proposed_device_generation: device.generation(),
            signing_public_key: device.signing_key().public_key(),
            encryption_public_key: device.encryption_key().public_key(),
            direct_addresses: PairingDirectAddresses::new(vec![
                BoundedString::<DIRECT_ADDRESS_STRING_BYTES>::new("127.0.0.1:4040".to_owned())
                    .unwrap(),
            ])
            .unwrap(),
            relay_urls: PairingRelayUrls::new(Vec::new()).unwrap(),
            initiator_nonce: PairingNonce::from_bytes([34; 32]),
        },
        challenge: PairingApproverChallenge {
            version: WireVersion::new(),
            mode: PairingMode::QR,
            session_id,
            requested_account_id: root.account_id(),
            approver_endpoint_id: approver_endpoint.endpoint_id(),
            approver_device_id: approver.device_id(),
            approver_device_generation: approver.generation(),
            approver_manifest_id: manifest.manifest_id,
            approver_encryption_public_key: approver.encryption_key().public_key(),
            approver_route: None,
            approver_nonce: PairingNonce::from_bytes([35; 32]),
            manifest_authority: ManifestAuthorityCarrier {
                version: WireVersion::new(),
                binding,
                inline_manifest_proof: Some(
                    ManifestProofBytes::new(encode_canonical_body(&proof).unwrap()).unwrap(),
                ),
            },

            ext: Default::default(),
        },
    };
    let proposal = create_pairing_authorization_proposal(&device, &transcript, None).unwrap();
    let prepared = VaultRecord::prepare_device_platform_user_async(
        root.account_id(),
        &device,
        &endpoint,
        &mut OsEntropy,
    )
    .await
    .unwrap();
    let paired = PairedIdentity::new_with_verified_approver_manifest(
        prepared.record().clone(),
        transcript,
        proposal,
        manifest,
    )
    .unwrap();
    let store = Arc::new(Store::open(Some(directory)).unwrap());
    store.begin_pairing_attempt(session_id).unwrap();
    store.bind_pairing_attempt(&paired).unwrap();
    let permit = store.begin_pairing_publication(session_id).unwrap();
    let publication = tokio::spawn(async move {
        let _permit = permit;
        prepared.publish().await
    });
    let _record = tokio::time::timeout(TIMEOUT, publication)
        .await
        .unwrap()
        .unwrap()
        .unwrap()
        .commit();
    store.stage_paired_identity(&paired).unwrap();
    if !journal {
        std::fs::remove_file(directory.join("paired-identity.pending")).unwrap();
    }
    if !vault {
        std::fs::remove_file(device_vault_path(directory)).unwrap();
    }
    if discarding {
        store.request_pairing_discard(session_id).unwrap();
    }
    session_id
}

pub(in crate::state) fn device_vault_path(directory: &Path) -> std::path::PathBuf {
    std::fs::read_dir(directory.join("vault"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .ends_with(".device.vault")
        })
        .unwrap()
}
