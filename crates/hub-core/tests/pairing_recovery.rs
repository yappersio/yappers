#[path = "support/region_growth.rs"]
mod region_growth;
#[path = "support/wire_pairing_activation.rs"]
mod wire_pairing_activation;
use region_growth::encode_canonical_body;

#[path = "pairing_recovery/targets.rs"]
mod targets;

use std::{collections::BTreeMap, fmt::Write as _};

use hub_core::{
    bounded::{BoundedBytes, LimitError},
    codec::{CanonicalBody, CanonicalWireError, UnknownPart, decode_canonical_body},
    ids::{DeviceId, GovernanceOpId, IrohEndpointId},
    limits::{PAIRING_RECOVERY_BOOTSTRAP_BYTES, PAIRING_RECOVERY_CIPHERTEXT_BYTES},
    pairing::{PairingAuthorizationProposal, PairingPreAuthorizationTranscript},
    pairing_bootstrap::PairingBootstrapHash,
    pairing_recovery::{
        PAIRING_RECOVERY_BOOTSTRAP_SIGNATURE_DOMAIN, PAIRING_RECOVERY_EXPORTER_DIGEST_DOMAIN,
        PAIRING_RECOVERY_EXPORTER_LABEL, PAIRING_RECOVERY_HPKE_AAD_DOMAIN,
        PAIRING_RECOVERY_HPKE_INFO_DOMAIN, PAIRING_RECOVERY_INSTALLED_SIGNATURE_DOMAIN,
        PAIRING_RECOVERY_PROPOSAL_HASH_DOMAIN, PAIRING_RECOVERY_REQUEST_SIGNATURE_DOMAIN,
        PairingRecoveryBootstrap, PairingRecoveryBootstrapEnvelopeMetadata,
        PairingRecoveryBootstrapUnsigned, PairingRecoveryDeviceSelector,
        PairingRecoveryExporterDigest, PairingRecoveryInstalled, PairingRecoveryInstalledUnsigned,
        PairingRecoveryNonce, PairingRecoveryProposalHash, PairingRecoveryRequest,
        PairingRecoveryRequestUnsigned, PairingRecoveryShapeError,
        derive_pairing_recovery_proposal_hash,
    },
    wire::{
        Ed25519Signature, HpkeEncapsulation, PairingCarrierKind, PairingRecoveryPurpose,
        PairingRecoveryRole, WireVersion,
    },
};

const PAIRING_GOLDEN: &str = include_str!("../../../testdata/wire-protocol/pairing-vectors.txt");
const RECOVERY_GOLDEN: &str =
    include_str!("../../../testdata/wire-protocol/pairing-recovery-vectors.txt");

#[test]
fn recovery_bodies_round_trip_canonically() {
    let request = request();
    let bootstrap = bootstrap(&request);
    let installed = installed(&bootstrap);

    assert_round_trip(&request.unsigned);
    assert_round_trip(&request);
    assert_round_trip(&bootstrap.unsigned.metadata);
    assert_round_trip(&bootstrap.unsigned);
    assert_round_trip(&bootstrap);
    assert_round_trip(&installed.unsigned);
    assert_round_trip(&installed);
    bootstrap.validate_for_request(&request).unwrap();
    installed.validate_for_bootstrap(&bootstrap).unwrap();

    let debug = format!("{bootstrap:?}");
    assert!(debug.contains("[REDACTED]"));
    assert!(!debug.contains("85, 85, 85"));
}

#[test]
fn recovery_wire_registries_and_domains_are_frozen() {
    assert_eq!(PairingRecoveryPurpose::POST_AUTHORIZATION.code(), 1);
    assert!(!PairingRecoveryPurpose::from_code(0).unwrap().is_known());
    assert!(!PairingRecoveryPurpose::from_code(2).unwrap().is_known());
    assert_eq!(PairingRecoveryRole::REQUESTER.code(), 1);
    assert_eq!(PairingRecoveryRole::SOURCE.code(), 2);
    assert!(PairingRecoveryRole::from_code(0).is_err());
    assert!(PairingRecoveryRole::from_code(3).is_err());
    assert_eq!(PairingCarrierKind::RECOVERY_REQUEST.code(), 10);
    assert_eq!(PairingCarrierKind::RECOVERY_BOOTSTRAP.code(), 11);
    assert_eq!(PairingCarrierKind::RECOVERY_INSTALLED.code(), 12);
    assert_eq!(
        PAIRING_RECOVERY_REQUEST_SIGNATURE_DOMAIN,
        b"hub.pairing-recovery-request-signature.v1"
    );
    assert_eq!(
        PAIRING_RECOVERY_BOOTSTRAP_SIGNATURE_DOMAIN,
        b"hub.pairing-recovery-bootstrap-signature.v1"
    );
    assert_eq!(
        PAIRING_RECOVERY_INSTALLED_SIGNATURE_DOMAIN,
        b"hub.pairing-recovery-installed-signature.v1"
    );
    assert_eq!(
        PAIRING_RECOVERY_HPKE_INFO_DOMAIN,
        b"hub.pairing-recovery-bootstrap-hpke-info.v1"
    );
    assert_eq!(
        PAIRING_RECOVERY_HPKE_AAD_DOMAIN,
        b"hub.pairing-recovery-bootstrap-aad.v1"
    );
    assert_eq!(
        PAIRING_RECOVERY_EXPORTER_LABEL,
        b"EXPORTER-hub-pairing-recovery-v1"
    );
    assert_eq!(
        PAIRING_RECOVERY_EXPORTER_DIGEST_DOMAIN,
        "hub.pairing-recovery-exporter-digest.v1"
    );
    assert_eq!(
        PAIRING_RECOVERY_PROPOSAL_HASH_DOMAIN,
        "hub.pairing-recovery-proposal-hash.v1"
    );
}

#[test]
fn recovery_limits_reject_overflow() {
    assert_eq!(
        BoundedBytes::<PAIRING_RECOVERY_CIPHERTEXT_BYTES>::new(vec![
            0;
            PAIRING_RECOVERY_CIPHERTEXT_BYTES
                + 1
        ]),
        Err(LimitError::Bytes {
            actual: PAIRING_RECOVERY_CIPHERTEXT_BYTES + 1,
            limit: PAIRING_RECOVERY_CIPHERTEXT_BYTES,
        })
    );
    assert!(matches!(
        decode_canonical_body::<PairingRecoveryBootstrap>(&vec![
            0;
            PAIRING_RECOVERY_BOOTSTRAP_BYTES + 1
        ]),
        Err(CanonicalWireError::BodyTooLarge {
            body_name: "pairing-recovery-bootstrap-v1",
            actual,
            max: PAIRING_RECOVERY_BOOTSTRAP_BYTES,
        }) if actual == PAIRING_RECOVERY_BOOTSTRAP_BYTES + 1
    ));
}

#[test]
fn recovery_validation_rejects_binding_tamper_and_zero_freshness() {
    let valid_request = request();
    let mut changed_bootstrap = bootstrap(&valid_request);
    changed_bootstrap.unsigned.metadata.requester_nonce =
        PairingRecoveryNonce::from_bytes([0x99; 32]);
    assert_eq!(
        changed_bootstrap.validate_for_request(&valid_request),
        Err(PairingRecoveryShapeError::RequestMismatch)
    );

    let mut changed_request = request();
    changed_request.unsigned.exporter_digest = PairingRecoveryExporterDigest::from_bytes([0; 32]);
    assert_eq!(
        changed_request.validate_shape(),
        Err(PairingRecoveryShapeError::InvalidFreshBinding)
    );

    let mut wrong_role = request();
    wrong_role.unsigned.role = PairingRecoveryRole::SOURCE;
    assert_eq!(
        wrong_role.validate_shape(),
        Err(PairingRecoveryShapeError::InvalidRole)
    );

    let valid_bootstrap = bootstrap(&request_with_valid_freshness());
    let mut installed = installed(&valid_bootstrap);
    installed.unsigned.bootstrap_hash = PairingBootstrapHash::from_bytes([0x98; 32]);
    assert_eq!(
        installed.validate_for_bootstrap(&valid_bootstrap),
        Err(PairingRecoveryShapeError::BootstrapMismatch)
    );
}

fn request_with_valid_freshness() -> PairingRecoveryRequest {
    request()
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

#[test]
fn a_later_recovery_purpose_is_unknown_not_malformed() {
    let mut later = request();
    later.unsigned.purpose = PairingRecoveryPurpose::from_code(2).unwrap();
    assert!(matches!(
        encode_canonical_body(&later),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(2)))
    ));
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

fn assert_round_trip<T>(value: &T)
where
    T: CanonicalBody + PartialEq + std::fmt::Debug,
{
    let encoded = encode_canonical_body(value).unwrap();
    assert!(encoded.len() <= T::MAX_BODY_BYTES);
    assert_eq!(decode_canonical_body::<T>(&encoded).unwrap(), *value);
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

#[test]
fn proposal_hash_is_fixed_width_and_nonzero() {
    let proposal = vector::<PairingAuthorizationProposal>("authorization-proposal");
    let hash = derive_pairing_recovery_proposal_hash(&proposal).unwrap();
    assert_eq!(PairingRecoveryProposalHash::BYTE_LEN, 32);
    assert_ne!(hash.as_bytes(), &[0; 32]);
}

#[test]
fn recovery_canonical_fingerprints_are_frozen() {
    assert_eq!(parse_recovery_vectors(RECOVERY_GOLDEN), recovery_vectors());
}

#[test]
#[ignore = "manual recovery vector regeneration"]
fn print_recovery_vectors() {
    let output = render_recovery_vectors();
    if let Ok(path) = std::env::var("HUB_GOLDEN_OUTPUT") {
        std::fs::write(path, output).unwrap();
    } else {
        print!("{output}");
    }
}

fn recovery_vectors() -> BTreeMap<&'static str, String> {
    let request = request();
    let bootstrap = bootstrap(&request);
    let installed = installed(&bootstrap);
    BTreeMap::from([
        ("bootstrap-blake3", canonical_fingerprint(&bootstrap)),
        (
            "bootstrap-metadata-blake3",
            canonical_fingerprint(&bootstrap.unsigned.metadata),
        ),
        (
            "bootstrap-unsigned-blake3",
            canonical_fingerprint(&bootstrap.unsigned),
        ),
        ("installed-blake3", canonical_fingerprint(&installed)),
        (
            "installed-unsigned-blake3",
            canonical_fingerprint(&installed.unsigned),
        ),
        (
            "proposal-hash",
            hex(
                derive_pairing_recovery_proposal_hash(&request.unsigned.authorization_proposal)
                    .unwrap()
                    .as_bytes(),
            ),
        ),
        ("request-blake3", canonical_fingerprint(&request)),
        (
            "request-unsigned-blake3",
            canonical_fingerprint(&request.unsigned),
        ),
    ])
}

fn canonical_fingerprint<T: CanonicalBody>(value: &T) -> String {
    hex(blake3::hash(&encode_canonical_body(value).unwrap()).as_bytes())
}

fn parse_recovery_vectors(input: &str) -> BTreeMap<&str, String> {
    input
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let (name, value) = line.split_once('=').expect("NAME=HEX");
            assert_eq!(
                value.len(),
                64,
                "{name} must be a 32-byte lowercase hex value"
            );
            assert!(
                value
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)),
                "{name} must be lowercase hex"
            );
            (name, value.to_owned())
        })
        .collect()
}

fn render_recovery_vectors() -> String {
    let mut output =
        String::from("# Pairing recovery canonical BLAKE3 fingerprints and proposal hash.\n");
    for (name, value) in recovery_vectors() {
        writeln!(output, "{name}={value}").unwrap();
    }
    output
}

fn hex(bytes: &[u8]) -> String {
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(output, "{byte:02x}").unwrap();
    }
    output
}
