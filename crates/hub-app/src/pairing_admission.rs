use hub_core::{
    ids::DeviceId,
    manifest::{ActiveDeviceEntry, DeviceManifest},
    manifest_authority::ManifestAuthorityPage,
    pairing::PairingPreAuthorizationTranscript,
};
use hub_crypto::verify_transport_binding;
use hub_net::AuthenticatedTransportPeer;
use hub_viewbase::ValidatedManifest;

use crate::{PairingClaimToken, PairingSessionRegistry, PairingSessionRegistryError};

#[derive(Clone, Debug)]
/// Self-contained root-signed approver proof. It may be stale and does not
/// authorize the new device; final root authorization remains mandatory.
pub struct VerifiedPairingApproverProof {
    manifest: ValidatedManifest,
    device: ActiveDeviceEntry,
}

impl VerifiedPairingApproverProof {
    #[must_use]
    pub fn manifest(&self) -> &hub_core::manifest::DeviceManifest {
        self.manifest.manifest()
    }

    #[must_use]
    pub fn device(&self) -> &ActiveDeviceEntry {
        &self.device
    }
}

pub fn validate_pairing_approver(
    registry: &mut PairingSessionRegistry,
    transcript: &PairingPreAuthorizationTranscript,
    claim_token: PairingClaimToken,
    peer: AuthenticatedTransportPeer,
    now_wall_ms: u64,
    now_monotonic_ms: u64,
) -> Result<VerifiedPairingApproverProof, PairingApproverAdmissionError> {
    if transcript.challenge.manifest_authority.requires_pages() {
        return Err(PairingApproverAdmissionError::AuthorityPagesRequired);
    }
    validate_pairing_claim_offer(
        registry,
        transcript,
        claim_token,
        peer,
        now_wall_ms,
        now_monotonic_ms,
    )?;
    let result = verify_pairing_approver_proof(transcript, &[], peer);
    if result.is_err() {
        registry.record_failed_attempt(claim_token, now_wall_ms, now_monotonic_ms)?;
    } else {
        commit_verified_pairing_approver(registry, claim_token, now_wall_ms, now_monotonic_ms)?;
    }
    result
}

pub(crate) fn validate_pairing_claim_offer(
    registry: &mut PairingSessionRegistry,
    transcript: &PairingPreAuthorizationTranscript,
    claim_token: PairingClaimToken,
    peer: AuthenticatedTransportPeer,
    now_wall_ms: u64,
    now_monotonic_ms: u64,
) -> Result<(), PairingApproverAdmissionError> {
    let peer_endpoint_id = peer.endpoint_id();
    if peer_endpoint_id != transcript.challenge.approver_endpoint_id {
        return Err(PairingApproverAdmissionError::TransportPeerMismatch);
    }
    registry.validate_reserved_offer(
        transcript,
        claim_token,
        peer_endpoint_id,
        now_wall_ms,
        now_monotonic_ms,
    )?;
    Ok(())
}

pub(crate) fn verify_pairing_approver_proof(
    transcript: &PairingPreAuthorizationTranscript,
    authority_pages: &[ManifestAuthorityPage],
    peer: AuthenticatedTransportPeer,
) -> Result<VerifiedPairingApproverProof, PairingApproverAdmissionError> {
    if peer.endpoint_id() != transcript.challenge.approver_endpoint_id {
        return Err(PairingApproverAdmissionError::TransportPeerMismatch);
    }
    validate_approver_proof(transcript, authority_pages, peer.endpoint_id())
}

pub(crate) fn commit_verified_pairing_approver(
    registry: &mut PairingSessionRegistry,
    claim_token: PairingClaimToken,
    now_wall_ms: u64,
    now_monotonic_ms: u64,
) -> Result<(), PairingApproverAdmissionError> {
    registry.mark_proof_validated(claim_token, now_wall_ms, now_monotonic_ms)?;
    Ok(())
}

pub(crate) fn verified_staged_recovery_sources(
    transcript: &PairingPreAuthorizationTranscript,
    verified_approver_manifest: Option<&DeviceManifest>,
    requester_device_id: DeviceId,
    requester_device_generation: u32,
) -> Result<Vec<ActiveDeviceEntry>, PairingApproverAdmissionError> {
    let (manifest, approver) = if let Some(manifest) = verified_approver_manifest {
        let approver = validate_verified_recovery_manifest(transcript, manifest)?;
        (manifest.clone(), approver)
    } else {
        if transcript.challenge.manifest_authority.requires_pages() {
            return Err(PairingApproverAdmissionError::AuthorityPagesRequired);
        }
        let verified =
            validate_approver_proof(transcript, &[], transcript.challenge.approver_endpoint_id)?;
        (verified.manifest().clone(), verified.device().clone())
    };
    let is_requester = |entry: &ActiveDeviceEntry| {
        entry.device_id == requester_device_id
            && entry.device_generation == requester_device_generation
    };
    let is_approver = |entry: &ActiveDeviceEntry| {
        entry.device_id == approver.device_id
            && entry.device_generation == approver.device_generation
    };
    let active = manifest.id_body.active_devices.as_slice();
    let mut sources = Vec::with_capacity(active.len().saturating_sub(1));
    if !is_requester(&approver) {
        sources.push(approver.clone());
    }
    sources.extend(
        active
            .iter()
            .filter(|entry| !is_requester(entry) && !is_approver(entry))
            .cloned(),
    );
    Ok(sources)
}

fn validate_verified_recovery_manifest(
    transcript: &PairingPreAuthorizationTranscript,
    manifest: &DeviceManifest,
) -> Result<ActiveDeviceEntry, PairingApproverAdmissionError> {
    transcript
        .validate_shape()
        .map_err(|_| PairingApproverAdmissionError::InvalidTranscript)?;
    let challenge = &transcript.challenge;
    if manifest.validate_integrity().is_err()
        || manifest.id_body.account_id != challenge.requested_account_id
        || manifest.manifest_id != challenge.approver_manifest_id
    {
        return Err(PairingApproverAdmissionError::ManifestDoesNotMatchCompleteProof);
    }
    let device = manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == challenge.approver_device_id
                && entry.device_generation == challenge.approver_device_generation
        })
        .ok_or(PairingApproverAdmissionError::ApproverDeviceInactive)?;
    if device.encryption_public_key != challenge.approver_encryption_public_key
        || device.transport_binding.unsigned.iroh_endpoint_id != challenge.approver_endpoint_id
    {
        return Err(PairingApproverAdmissionError::ApproverBindingMismatch);
    }
    let binding = &challenge.approver_transport_binding;
    let unsigned = &binding.unsigned;
    if unsigned.account_id != challenge.requested_account_id
        || unsigned.device_id != device.device_id
        || unsigned.device_generation != device.device_generation
        || unsigned.iroh_endpoint_id != challenge.approver_endpoint_id
        || unsigned.addressing_generation < device.transport_binding.unsigned.addressing_generation
    {
        return Err(PairingApproverAdmissionError::ApproverBindingMismatch);
    }
    verify_transport_binding(device.signing_public_key, binding)?;
    Ok(ActiveDeviceEntry {
        transport_binding: binding.clone(),
        ..device.clone()
    })
}

fn validate_approver_proof(
    transcript: &PairingPreAuthorizationTranscript,
    authority_pages: &[ManifestAuthorityPage],
    peer_endpoint_id: hub_core::ids::IrohEndpointId,
) -> Result<VerifiedPairingApproverProof, PairingApproverAdmissionError> {
    transcript
        .validate_shape()
        .map_err(|_| PairingApproverAdmissionError::InvalidTranscript)?;

    let validated = crate::friend_ingress::validate_manifest_authority(
        &transcript.challenge.manifest_authority,
        authority_pages,
    )
    .map_err(|_| PairingApproverAdmissionError::ManifestDoesNotMatchCompleteProof)?;
    let manifest = validated.manifest;
    let challenge = &transcript.challenge;
    let mut device = manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == challenge.approver_device_id
                && entry.device_generation == challenge.approver_device_generation
        })
        .ok_or(PairingApproverAdmissionError::ApproverDeviceInactive)?
        .clone();
    if device.encryption_public_key != challenge.approver_encryption_public_key
        || device.transport_binding.unsigned.iroh_endpoint_id != peer_endpoint_id
    {
        return Err(PairingApproverAdmissionError::ApproverBindingMismatch);
    }
    let binding = &challenge.approver_transport_binding;
    let unsigned = &binding.unsigned;
    if unsigned.account_id != challenge.requested_account_id
        || unsigned.device_id != device.device_id
        || unsigned.device_generation != device.device_generation
        || unsigned.iroh_endpoint_id != peer_endpoint_id
        || unsigned.addressing_generation < device.transport_binding.unsigned.addressing_generation
    {
        return Err(PairingApproverAdmissionError::ApproverBindingMismatch);
    }
    verify_transport_binding(device.signing_public_key, binding)?;
    device.transport_binding = binding.clone();

    if manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .any(|entry| {
            entry.device_id == transcript.offer.initiator_device_id
                || entry.signing_public_key == transcript.offer.signing_public_key
                || entry.encryption_public_key == transcript.offer.encryption_public_key
                || entry.transport_binding.unsigned.iroh_endpoint_id
                    == transcript.offer.initiator_endpoint_id
        })
    {
        return Err(PairingApproverAdmissionError::ApproverBindingMismatch);
    }
    Ok(VerifiedPairingApproverProof {
        manifest: validated
            .catalog
            .validated_manifest(challenge.approver_manifest_id)
            .ok_or(PairingApproverAdmissionError::ManifestNotValidated)?,
        device,
    })
}

#[derive(Debug, thiserror::Error)]
pub enum PairingApproverAdmissionError {
    #[error("pairing authority pages are required for recovery")]
    AuthorityPagesRequired,
    #[error("pairing transcript is invalid")]
    InvalidTranscript,
    #[error("authenticated Iroh peer does not match the pairing approver")]
    TransportPeerMismatch,
    #[error("pairing manifest does not match its supplied complete governance proof")]
    ManifestDoesNotMatchCompleteProof,
    #[error("pairing manifest proof did not produce a validated manifest")]
    ManifestNotValidated,
    #[error("pairing approver device is not active in the trusted manifest")]
    ApproverDeviceInactive,
    #[error("pairing approver binding does not match the trusted manifest")]
    ApproverBindingMismatch,
    #[error(transparent)]
    Registry(#[from] PairingSessionRegistryError),
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    Governance(#[from] hub_viewbase::CompleteGovernanceError),
    #[error(transparent)]
    Manifest(#[from] hub_viewbase::ManifestError),
    #[error(transparent)]
    Catalog(#[from] hub_viewbase::ManifestCatalogError),
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use hub_core::{
        bounded::BoundedString,
        codec::encode_canonical_body,
        governance::GovernanceRefs,
        ids::{IrohEndpointId, MailboxInboxId, PairingSessionId},
        limits::DIRECT_ADDRESS_STRING_BYTES,
        manifest::{
            DirectAddresses, GovernanceProofOperations, ManifestGovernanceProof,
            ManifestProofBytes, RelayUrls, TransportBindingUnsigned,
        },
        pairing::{
            PairingApproverChallenge, PairingDirectAddresses, PairingPreAuthorizationTranscript,
            PairingRelayUrls, PairingSessionOffer,
        },
        wire::{PairingMode, PairingNonce, WireVersion},
    };
    use hub_crypto::{
        AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
        OsEntropy, RootSigningKey, VaultRecord, create_pairing_authorization_proposal,
    };
    use hub_net::EndpointMode;
    use hub_store::PairedIdentity;
    use hub_viewbase::validate_complete_governance;

    use super::{PairingApproverAdmissionError, verified_staged_recovery_sources};
    use crate::{HubApp, PendingPairingRecovery};

    const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    struct PatternEntropy(u8);

    impl EntropySource for PatternEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.fill(self.0);
            self.0 = self.0.wrapping_add(1);
            Ok(())
        }
    }

    struct Fixture {
        root: RootSigningKey,
        approver: DeviceKeyBundle,
        requester: DeviceKeyBundle,
        requester_endpoint: IrohEndpointSecret,
        proof: ManifestGovernanceProof,
    }

    impl Fixture {
        fn new() -> Self {
            let root = AccountMnemonic::import(MNEMONIC)
                .unwrap()
                .derive_root_signing_key()
                .unwrap();
            let mailbox = MailboxInboxId::from_bytes([90; 32]);
            let mut operations = Vec::new();
            let mut parents = Vec::new();
            let mut approver = None;
            for value in [20, 40, 60] {
                let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(value)).unwrap();
                let binding = device
                    .sign_transport_binding(TransportBindingUnsigned {
                        version: WireVersion::new(),
                        account_id: root.account_id(),
                        device_id: device.device_id(),
                        device_generation: device.generation(),
                        iroh_endpoint_id: IrohEndpointId::from_bytes([value + 1; 32]),
                        addressing_generation: 1,
                        direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                        relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                    })
                    .unwrap();
                let operation = root
                    .authorize_device(
                        &device,
                        binding,
                        mailbox,
                        GovernanceRefs::new(parents).unwrap(),
                        operations.len() as u64,
                    )
                    .unwrap();
                parents = vec![operation.unsigned.governance_op_id];
                operations.push(operation);
                if value == 60 {
                    approver = Some(device);
                }
            }
            let governance = validate_complete_governance(root.account_id(), &operations).unwrap();
            let manifest = governance.authority_snapshot().unwrap().manifest().clone();
            operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
            Self {
                root,
                approver: approver.unwrap(),
                requester: DeviceKeyBundle::generate(1, &mut PatternEntropy(80)).unwrap(),
                requester_endpoint: IrohEndpointSecret::from_bytes([81; 32]),
                proof: ManifestGovernanceProof {
                    version: WireVersion::new(),
                    manifest,
                    governance_operations: GovernanceProofOperations::new(operations).unwrap(),
                    checkpoint: None,
                },
            }
        }

        fn transcript(&self, proof: &ManifestGovernanceProof) -> PairingPreAuthorizationTranscript {
            let active = proof.manifest.id_body.active_devices.as_slice();
            let approver = active
                .iter()
                .find(|entry| entry.device_id == self.approver.device_id())
                .unwrap();
            let session_id = PairingSessionId::from_bytes([70; 16]);
            PairingPreAuthorizationTranscript {
                version: WireVersion::new(),
                offer: PairingSessionOffer {
                    version: WireVersion::new(),
                    mode: PairingMode::QR,
                    session_id,
                    expires_at_ms: 1,
                    initiator_endpoint_id: self.requester_endpoint.endpoint_id(),
                    initiator_device_id: self.requester.device_id(),
                    proposed_device_generation: self.requester.generation(),
                    signing_public_key: self.requester.signing_key().public_key(),
                    encryption_public_key: self.requester.encryption_key().public_key(),
                    direct_addresses: PairingDirectAddresses::new(vec![
                        BoundedString::<DIRECT_ADDRESS_STRING_BYTES>::new(
                            "127.0.0.1:4081".to_owned(),
                        )
                        .unwrap(),
                    ])
                    .unwrap(),
                    relay_urls: PairingRelayUrls::new(Vec::new()).unwrap(),
                    initiator_nonce: PairingNonce::from_bytes([71; 32]),
                },
                challenge: PairingApproverChallenge {
                    version: WireVersion::new(),
                    mode: PairingMode::QR,
                    session_id,
                    requested_account_id: self.root.account_id(),
                    approver_endpoint_id: approver.transport_binding.unsigned.iroh_endpoint_id,
                    approver_device_id: approver.device_id,
                    approver_device_generation: approver.device_generation,
                    approver_manifest_id: proof.manifest.manifest_id,
                    approver_encryption_public_key: approver.encryption_public_key,
                    approver_transport_binding: approver.transport_binding.clone(),
                    approver_nonce: PairingNonce::from_bytes([72; 32]),
                    manifest_authority:
                        hub_core::manifest_authority::ManifestAuthorityCarrier::inline_for_pairing(
                            ManifestProofBytes::new(encode_canonical_body(proof).unwrap()).unwrap(),
                            session_id,
                            approver.device_id,
                            approver.device_generation,
                            hub_core::wire::Ed25519Signature::from_bytes([73; 64]),
                        )
                        .unwrap(),
                },
            }
        }
    }

    #[test]
    fn staged_recovery_sources_put_qr_approver_first() {
        let fixture = Fixture::new();
        let transcript = fixture.transcript(&fixture.proof);
        let active = fixture.proof.manifest.id_body.active_devices.as_slice();
        let approver = active
            .iter()
            .find(|entry| entry.device_id == fixture.approver.device_id())
            .unwrap();

        let sources = verified_staged_recovery_sources(
            &transcript,
            None,
            fixture.requester.device_id(),
            fixture.requester.generation(),
        )
        .unwrap();

        assert_eq!(sources.first(), Some(approver));
        assert_eq!(sources.len(), active.len());
        assert_eq!(
            sources[1..],
            active
                .iter()
                .filter(|entry| entry.device_id != approver.device_id)
                .cloned()
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn staged_recovery_sources_use_signed_current_approver_route() {
        let fixture = Fixture::new();
        let mut transcript = fixture.transcript(&fixture.proof);
        let manifest_binding = transcript.challenge.approver_transport_binding.clone();
        let current_binding = fixture
            .approver
            .sign_transport_binding(TransportBindingUnsigned {
                version: WireVersion::new(),
                account_id: fixture.root.account_id(),
                device_id: fixture.approver.device_id(),
                device_generation: fixture.approver.generation(),
                iroh_endpoint_id: manifest_binding.unsigned.iroh_endpoint_id,
                addressing_generation: manifest_binding.unsigned.addressing_generation + 1,
                direct_addresses: DirectAddresses::new(vec![
                    BoundedString::<DIRECT_ADDRESS_STRING_BYTES>::new("127.0.0.1:5060".to_owned())
                        .unwrap(),
                ])
                .unwrap(),
                relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            })
            .unwrap();
        transcript.challenge.approver_transport_binding = current_binding.clone();

        let sources = verified_staged_recovery_sources(
            &transcript,
            None,
            fixture.requester.device_id(),
            fixture.requester.generation(),
        )
        .unwrap();

        assert_eq!(sources[0].transport_binding, current_binding);
        assert_ne!(sources[0].transport_binding, manifest_binding);
        for source in &sources[1..] {
            let manifest_source = fixture
                .proof
                .manifest
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .find(|entry| {
                    entry.device_id == source.device_id
                        && entry.device_generation == source.device_generation
                })
                .unwrap();
            assert_eq!(source.transport_binding, manifest_source.transport_binding);
        }
    }

    #[test]
    fn staged_recovery_sources_reject_tampered_current_binding_signature() {
        let fixture = Fixture::new();
        let mut transcript = fixture.transcript(&fixture.proof);
        let mut signature = transcript
            .challenge
            .approver_transport_binding
            .device_signature
            .into_bytes();
        signature[0] ^= 1;
        transcript
            .challenge
            .approver_transport_binding
            .device_signature = hub_core::wire::Ed25519Signature::from_bytes(signature);

        assert!(matches!(
            verified_staged_recovery_sources(
                &transcript,
                None,
                fixture.requester.device_id(),
                fixture.requester.generation(),
            ),
            Err(PairingApproverAdmissionError::Crypto(_))
        ));
    }

    #[test]
    fn staged_recovery_sources_reject_tampered_root_signature() {
        let fixture = Fixture::new();
        let mut proof = fixture.proof.clone();
        let mut operations = proof.governance_operations.into_inner();
        let mut signature = operations[0].root_signature.into_bytes();
        signature[0] ^= 1;
        operations[0].root_signature = hub_core::wire::Ed25519Signature::from_bytes(signature);
        proof.governance_operations = GovernanceProofOperations::new(operations).unwrap();
        let transcript = fixture.transcript(&proof);

        assert!(matches!(
            verified_staged_recovery_sources(
                &transcript,
                None,
                fixture.requester.device_id(),
                fixture.requester.generation(),
            ),
            Err(PairingApproverAdmissionError::Crypto(_))
        ));
    }

    #[test]
    fn proofless_staged_recovery_uses_durable_verified_manifest() {
        let fixture = Fixture::new();
        let mut transcript = fixture.transcript(&fixture.proof);
        transcript
            .challenge
            .manifest_authority
            .inline_manifest_proof = None;

        let sources = verified_staged_recovery_sources(
            &transcript,
            Some(&fixture.proof.manifest),
            fixture.requester.device_id(),
            fixture.requester.generation(),
        )
        .unwrap();

        assert_eq!(
            sources.first().map(|source| source.device_id),
            Some(fixture.approver.device_id())
        );
    }

    #[test]
    fn proofless_staged_recovery_without_verified_manifest_fails_closed() {
        let fixture = Fixture::new();
        let mut transcript = fixture.transcript(&fixture.proof);
        transcript
            .challenge
            .manifest_authority
            .inline_manifest_proof = None;

        assert!(matches!(
            verified_staged_recovery_sources(
                &transcript,
                None,
                fixture.requester.device_id(),
                fixture.requester.generation(),
            ),
            Err(PairingApproverAdmissionError::AuthorityPagesRequired)
        ));
    }

    #[tokio::test]
    async fn recovery_start_binds_pending_identity_without_bootstrap() {
        let fixture = Fixture::new();
        let transcript = fixture.transcript(&fixture.proof);
        let proposal =
            create_pairing_authorization_proposal(&fixture.requester, &transcript, 1).unwrap();
        let vault = VaultRecord::seal_device_windows(
            fixture.root.account_id(),
            &fixture.requester,
            &fixture.requester_endpoint,
            &mut OsEntropy,
        )
        .unwrap();
        let pending = PairedIdentity::new(vault, transcript, proposal).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        app.store().stage_paired_identity(&pending).unwrap();
        assert!(
            app.store()
                .pairing_bootstraps()
                .get(fixture.root.account_id())
                .unwrap()
                .is_none()
        );

        let recovery = PendingPairingRecovery::start(Arc::clone(&app), EndpointMode::LocalOnly)
            .await
            .unwrap();

        // Full exchange coverage needs AccountProtocolServer recovery handler wiring.
        let _ = recovery.complete_until(async {}, |_| {}).await;
        assert!(app.store().pending_paired_identity().unwrap().is_some());
    }
}
