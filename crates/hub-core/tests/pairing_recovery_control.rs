#[path = "support/wire_pairing_activation.rs"]
mod wire_pairing_activation;
use hub_core::{
    bounded::BoundedBytes,
    codec::{CanonicalBody, decode_canonical_body},
    control::{PairingBody, PairingControlError},
    ids::{DeviceId, GovernanceOpId, IrohEndpointId},
    pairing::{PairingAuthorizationProposal, PairingPreAuthorizationTranscript},
    pairing_bootstrap::PairingBootstrapHash,
    pairing_recovery::{
        PairingRecoveryBootstrap, PairingRecoveryBootstrapEnvelopeMetadata,
        PairingRecoveryBootstrapUnsigned, PairingRecoveryDeviceSelector,
        PairingRecoveryExporterDigest, PairingRecoveryInstalled, PairingRecoveryInstalledUnsigned,
        PairingRecoveryNonce, PairingRecoveryRequest, PairingRecoveryRequestUnsigned,
        derive_pairing_recovery_proposal_hash,
    },
    wire::{
        Ed25519Signature, HpkeEncapsulation, PairingCarrierKind, PairingRecoveryPurpose,
        PairingRecoveryRole, WireVersion,
    },
};

const PAIRING_GOLDEN: &str = include_str!("../../../testdata/wire-protocol/pairing-vectors.txt");

#[test]
fn recovery_control_carriers_round_trip_with_exact_bindings() {
    let request = request();
    let bootstrap = bootstrap(&request);
    let installed = installed(&bootstrap);

    let request_body = PairingBody::from_recovery_request(&request).unwrap();
    assert_eq!(
        request_body.control_kind,
        PairingCarrierKind::RECOVERY_REQUEST
    );
    assert_eq!(request_body.decode_recovery_request().unwrap(), request);

    let bootstrap_body = PairingBody::from_recovery_bootstrap(&request, &bootstrap).unwrap();
    assert_eq!(
        bootstrap_body.control_kind,
        PairingCarrierKind::RECOVERY_BOOTSTRAP
    );
    assert_eq!(
        bootstrap_body
            .decode_recovery_bootstrap_for(&request)
            .unwrap(),
        bootstrap
    );

    let installed_body =
        PairingBody::from_recovery_installed(&request, &bootstrap, &installed).unwrap();
    assert_eq!(
        installed_body.control_kind,
        PairingCarrierKind::RECOVERY_INSTALLED
    );
    assert_eq!(
        installed_body
            .decode_recovery_installed_for(&request, &bootstrap)
            .unwrap(),
        installed
    );
}

#[test]
fn recovery_control_carriers_reject_mismatched_session_and_binding() {
    let request = request();
    let bootstrap = bootstrap(&request);
    let installed = installed(&bootstrap);

    let mut request_body = PairingBody::from_recovery_request(&request).unwrap();
    request_body.expires_at_ms += 1;
    assert_eq!(
        request_body.decode_recovery_request(),
        Err(PairingControlError::ExpiryMismatch)
    );

    let mut changed_request = request.clone();
    changed_request.unsigned.requester_nonce = PairingRecoveryNonce::from_bytes([0x99; 32]);
    let bootstrap_body = PairingBody::from_recovery_bootstrap(&request, &bootstrap).unwrap();
    assert_eq!(
        bootstrap_body.decode_recovery_bootstrap_for(&changed_request),
        Err(PairingControlError::InvalidPayload)
    );

    let mut changed_bootstrap = bootstrap.clone();
    changed_bootstrap.unsigned.metadata.source_nonce = PairingRecoveryNonce::from_bytes([0x98; 32]);
    assert_eq!(
        PairingBody::from_recovery_installed(&request, &changed_bootstrap, &installed),
        Err(PairingControlError::InvalidPayload)
    );
}

fn request() -> PairingRecoveryRequest {
    let transcript = vector::<PairingPreAuthorizationTranscript>("pre-authorization-transcript");
    let authorization_proposal = vector::<PairingAuthorizationProposal>("authorization-proposal");
    let account_id = authorization_proposal.requested_account_id;
    PairingRecoveryRequest {
        version: WireVersion::new(),
        unsigned: PairingRecoveryRequestUnsigned {
            ext: Default::default(),
            activation: None,
            version: WireVersion::new(),
            purpose: PairingRecoveryPurpose::POST_AUTHORIZATION,
            role: PairingRecoveryRole::REQUESTER,
            transcript,
            requester: PairingRecoveryDeviceSelector {
                account_id,
                device_id: authorization_proposal.initiator_device_id,
                device_generation: authorization_proposal.proposed_device_generation,
            },
            source: PairingRecoveryDeviceSelector {
                account_id,
                device_id: DeviceId::from_bytes([0x09; 32]),
                device_generation: 1,
            },
            requester_endpoint_id: IrohEndpointId::from_bytes([0x02; 32]),
            source_endpoint_id: IrohEndpointId::from_bytes([0x08; 32]),
            requester_nonce: PairingRecoveryNonce::from_bytes([0x41; 32]),
            exporter_digest: PairingRecoveryExporterDigest::from_bytes([0x42; 32]),
            authorization_proposal,
        },
        requester_signature: Ed25519Signature::from_bytes([0x43; 64]),
    }
}

fn bootstrap(request: &PairingRecoveryRequest) -> PairingRecoveryBootstrap {
    PairingRecoveryBootstrap {
        version: WireVersion::new(),
        unsigned: PairingRecoveryBootstrapUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            metadata: PairingRecoveryBootstrapEnvelopeMetadata {
                version: WireVersion::new(),
                purpose: PairingRecoveryPurpose::POST_AUTHORIZATION,
                role: PairingRecoveryRole::SOURCE,
                transcript_digest: request.unsigned.authorization_proposal.transcript_digest,
                proposal_hash: derive_pairing_recovery_proposal_hash(
                    &request.unsigned.authorization_proposal,
                )
                .unwrap(),
                requester: request.unsigned.requester,
                source: request.unsigned.source,
                requester_endpoint_id: request.unsigned.requester_endpoint_id,
                source_endpoint_id: request.unsigned.source_endpoint_id,
                requester_nonce: request.unsigned.requester_nonce,
                source_nonce: PairingRecoveryNonce::from_bytes([0x44; 32]),
                exporter_digest: request.unsigned.exporter_digest,
                authorization_operation_id: GovernanceOpId::from_bytes([0x45; 32]),
                bootstrap_hash: PairingBootstrapHash::from_bytes([0x46; 32]),
                encapsulation: HpkeEncapsulation::from_bytes([0x47; 32]),
            },
            ciphertext: BoundedBytes::new(vec![0x55; 96]).unwrap(),
        },
        source_signature: Ed25519Signature::from_bytes([0x48; 64]),
    }
}

fn installed(bootstrap: &PairingRecoveryBootstrap) -> PairingRecoveryInstalled {
    let metadata = &bootstrap.unsigned.metadata;
    PairingRecoveryInstalled {
        version: WireVersion::new(),
        unsigned: PairingRecoveryInstalledUnsigned {
            ext: Default::default(),
            activation: wire_pairing_activation::wire_activation(
                metadata.requester,
                metadata.authorization_operation_id,
                metadata.bootstrap_hash,
            ),
            version: WireVersion::new(),
            purpose: PairingRecoveryPurpose::POST_AUTHORIZATION,
            role: PairingRecoveryRole::REQUESTER,
            transcript_digest: metadata.transcript_digest,
            proposal_hash: metadata.proposal_hash,
            requester: metadata.requester,
            source: metadata.source,
            requester_endpoint_id: metadata.requester_endpoint_id,
            source_endpoint_id: metadata.source_endpoint_id,
            requester_nonce: metadata.requester_nonce,
            source_nonce: metadata.source_nonce,
            exporter_digest: metadata.exporter_digest,
            authorization_operation_id: metadata.authorization_operation_id,
            bootstrap_hash: metadata.bootstrap_hash,
        },
        requester_signature: Ed25519Signature::from_bytes([0x49; 64]),
    }
}

fn vector<T: CanonicalBody>(name: &str) -> T {
    let hex = PAIRING_GOLDEN
        .lines()
        .find_map(|line| line.strip_prefix(&format!("{name}=")))
        .unwrap();
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
        .collect::<Vec<_>>();
    decode_canonical_body(&bytes).unwrap()
}
