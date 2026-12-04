//! Current authorization schemas, proof/card bindings and pairing CB vectors.
//!
//! These tests exercise shape and hash contracts; cryptographic signatures are
//! deliberately test bytes, and account authority is never inferred from them.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::bounded::BoundedVec;
use crate::codec::CanonicalBytes;
use crate::codec::CanonicalWireError;
use crate::codec::UnknownPart;
use crate::codec::decode_canonical_body;
use crate::codec::encode_canonical_body;
use crate::governance::GovernanceActionPayload;
use crate::governance::GovernanceRefs;
use crate::governance::GovernanceSigner;
use crate::ids::AccountId;
use crate::ids::DeviceId;
use crate::ids::IrohEndpointId;
use crate::ids::PairingSessionId;
use crate::manifest::ActiveDeviceEntry;
use crate::manifest::ActiveDevices;
use crate::manifest::ManifestProofBytes;
use crate::pairing_bootstrap::PairingBootstrapCatchUpPlan;
use crate::wire::Ed25519PublicKey;
use crate::wire::Ed25519Signature;
use crate::wire::PairingTranscriptDigest;
use crate::wire::WireVersion;
use crate::wire::X25519PublicKey;

fn authorization(schema: u16) -> GovernanceEnvelope {
    let payload = DeviceAuthorizedPayload {
        version: WireVersion::new(),
        device_id: DeviceId::from_bytes([2; 32]),
        device_generation: 1,
        signing_public_key: Ed25519PublicKey::from_bytes([3; 32]),
        encryption_public_key: X25519PublicKey::from_bytes([4; 32]),
        iroh_endpoint_id: IrohEndpointId::from_bytes([5; 32]),
        ext: Default::default(),
    };
    let body = GovernanceOpIdBody {
        version: WireVersion::new(),
        account_id: AccountId::from_bytes([1; 32]),
        parents: GovernanceRefs::new(Vec::new()).unwrap(),
        logical_height: 0,
        action_kind: GovernanceActionKind::AUTHORIZE,
        action_schema_version: schema,
        action_payload: GovernanceActionPayload::new(encode_canonical_body(&payload).unwrap())
            .unwrap(),
        ext: Default::default(),
    };
    GovernanceEnvelope {
        signer: GovernanceSigner::Root,
        unsigned: GovernanceUnsigned {
            version: WireVersion::new(),
            governance_op_id: derive_governance_op_id(&body).unwrap(),
            id_body: body,
        },
        signature: Ed25519Signature::from_bytes([9; 64]),
    }
}

fn manifest() -> DeviceManifest {
    let body = ManifestIdBody {
        version: WireVersion::new(),
        account_id: AccountId::from_bytes([1; 32]),
        generation: 1,
        governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
        active_devices: ActiveDevices::new(vec![ActiveDeviceEntry {
            device_id: DeviceId::from_bytes([10; 32]),
            device_generation: 1,
            signing_public_key: Ed25519PublicKey::from_bytes([11; 32]),
            encryption_public_key: X25519PublicKey::from_bytes([12; 32]),
            iroh_endpoint_id: IrohEndpointId::from_bytes([13; 32]),
        }])
        .unwrap(),
        ext: Default::default(),
    };
    DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&body).unwrap(),
        id_body: body,
    }
}

fn bootstrap(schema: u16) -> PairingBootstrap {
    let authorization = authorization(schema);
    PairingBootstrap {
        version: WireVersion::new(),
        session_id: PairingSessionId::from_bytes([1; 16]),
        transcript_digest: PairingTranscriptDigest::from_bytes([2; 32]),
        authorization_operation_id: authorization.unsigned.governance_op_id,
        authorization_operation: authorization,
        manifest: CanonicalBytes::from_value(&manifest()).unwrap(),
        source_device_id: DeviceId::from_bytes([10; 32]),
        source_device_generation: 1,
        source_endpoint_id: IrohEndpointId::from_bytes([13; 32]),
        source_route: None,
        account_route: None,
        catch_up: PairingBootstrapCatchUpPlan {
            governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
            governance_page_records: 512,
            document_catalog_page_records: 256,
            require_complete_governance: true,
            require_complete_document_catalog: true,
        },
        document_hints: BoundedVec::new(Vec::new()).unwrap(),
        ext: Default::default(),
    }
}

#[test]
fn both_authorize_schemas_roundtrip_and_device_signer_cannot_authorize() {
    for schema in [1, 2] {
        let envelope = authorization(schema);
        let bytes = encode_canonical_body(&envelope).unwrap();
        let decoded = decode_canonical_body::<GovernanceEnvelope>(&bytes).unwrap();
        assert_eq!(decoded, envelope);
        let mut invalid = envelope;
        invalid.signer = GovernanceSigner::Device {
            signing_public_key: Ed25519PublicKey::from_bytes([3; 32]),
        };
        assert!(encode_canonical_body(&invalid).is_err());
    }
    assert_ne!(
        authorization(1).unsigned.governance_op_id,
        authorization(2).unsigned.governance_op_id
    );
}

#[test]
fn current_pairing_accepts_pending_authorization_before_target_activation() {
    let bundle = bootstrap(2);
    bundle.validate_pairing_shape().unwrap();
    assert!(bundle.authorized_target().unwrap().device_id != bundle.source_device_id);
    let bytes = encode_canonical_body(&bundle).unwrap();
    let decoded = decode_canonical_body::<PairingBootstrap>(&bytes).unwrap();
    assert!(decoded == bundle);
    assert_eq!(
        derive_pairing_bootstrap_hash(&decoded).unwrap(),
        derive_pairing_bootstrap_hash(&bundle).unwrap()
    );
    assert!(bootstrap(1).validate_shape().is_ok());
    assert!(bootstrap(1).validate_pairing_shape().is_err());
}

#[test]
fn pairing_manifest_extensions_keep_own_boundary_and_signature_bytes() {
    let mut bundle = bootstrap(2);
    let mut value = bundle.manifest.decode().unwrap();
    value.id_body.ext.unknown.push(2, vec![7; 32]);
    value.manifest_id = derive_manifest_id(&value.id_body).unwrap();
    bundle.manifest = CanonicalBytes::from_value(&value).unwrap();
    bundle.ext.unknown.push(4, vec![8; 32]);
    let bytes = encode_canonical_body(&bundle).unwrap();
    let decoded = decode_canonical_body::<PairingBootstrap>(&bytes).unwrap();
    assert_eq!(encode_canonical_body(&decoded).unwrap(), bytes);
    assert_eq!(decoded.source_device_id, bundle.source_device_id);
    assert_eq!(
        decoded.authorization_operation.signature,
        bundle.authorization_operation.signature
    );
    assert_eq!(decoded.manifest.as_bytes(), bundle.manifest.as_bytes());
}

#[test]
fn unsigned_card_preserves_signer_binding_to_current_manifest_proof() {
    let manifest = manifest();
    let proof = ManifestGovernanceProof {
        version: WireVersion::new(),
        manifest: CanonicalBytes::from_value(&manifest).unwrap(),
        governance_operations: GovernanceProofOperations::new(Vec::new()).unwrap(),
        checkpoint: None,
        ext: Default::default(),
    };
    let mut card = HubCardUnsigned {
        version: WireVersion::new(),
        account_id: manifest.id_body.account_id,
        rotation_epoch: 1,
        signer_device_id: DeviceId::from_bytes([10; 32]),
        signer_device_generation: 1,
        signer_public_key: Ed25519PublicKey::from_bytes([11; 32]),
        iroh_endpoint_id: IrohEndpointId::from_bytes([13; 32]),
        route: None,
        manifest_id: manifest.manifest_id,
        manifest_generation: 1,
        inline_manifest_proof: Some(
            ManifestProofBytes::new(encode_canonical_body(&proof).unwrap()).unwrap(),
        ),
        ext: Default::default(),
    };
    let bytes = encode_canonical_body(&card).unwrap();
    assert!(decode_canonical_body::<HubCardUnsigned>(&bytes).is_ok());
    card.signer_public_key = Ed25519PublicKey::from_bytes([99; 32]);
    assert!(encode_canonical_body(&card).is_err());
    card.inline_manifest_proof = None;
    assert!(encode_canonical_body(&card).is_ok());
    card.signer_device_generation = 0;
    assert!(encode_canonical_body(&card).is_err());
    card.signer_device_generation = 1;
    card.signer_public_key = Ed25519PublicKey::from_bytes([0; 32]);
    assert!(encode_canonical_body(&card).is_err());
}

#[test]
fn unknown_authorization_extension_remains_unknown_in_governance() {
    let envelope = authorization(2);
    let mut body = envelope.unsigned.id_body;
    let mut payload =
        decode_canonical_body::<DeviceAuthorizedPayload>(body.action_payload.as_slice()).unwrap();
    payload.ext.unknown.push(3, vec![1]);
    body.action_payload =
        GovernanceActionPayload::new(encode_canonical_body(&payload).unwrap()).unwrap();
    assert!(matches!(
        encode_canonical_body(&body),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
    ));
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
struct FutureGovernanceBody {
    current: GovernanceOpIdBody,
}
crate::codec::canonical_body!(FutureGovernanceBody, "future-governance-test-body",
    crate::limits::GOVERNANCE_SIGNED_OP_BODY_BYTES; forward_ext = current, 256);

#[test]
fn future_governance_action_is_unknown_with_its_raw_code_preserved() {
    let mut body = authorization(1).unsigned.id_body;
    body.action_kind = GovernanceActionKind::from_code(9).unwrap();
    body.action_schema_version = 7;
    let bytes = encode_canonical_body(&FutureGovernanceBody { current: body }).unwrap();
    assert!(matches!(
        decode_canonical_body::<GovernanceOpIdBody>(&bytes),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(9)))
    ));
}

#[test]
fn retired_governance_action_is_a_hard_decode_error() {
    assert!(GovernanceActionKind::from_code(2).is_none());
    assert!(postcard::from_bytes::<GovernanceActionKind>(&[2]).is_err());
    let body = authorization(1).unsigned.id_body;
    let prefix = postcard::to_allocvec(&(
        &body.version,
        &body.account_id,
        &body.parents,
        body.logical_height,
    ))
    .unwrap();
    let mut bytes = encode_canonical_body(&FutureGovernanceBody { current: body }).unwrap();
    bytes[prefix.len()] = 2;
    let error = decode_canonical_body::<GovernanceOpIdBody>(&bytes).unwrap_err();
    assert!(!matches!(error, CanonicalWireError::Unknown(_)));
}

#[test]
fn governance_signer_golden_vectors() {
    let key = Ed25519PublicKey::from_bytes([0xab; 32]);
    let device = GovernanceSigner::Device {
        signing_public_key: key,
    };
    // Device and Root keep their v1 bytes: the code implies the key.
    let mut device_bytes = vec![0x00];
    device_bytes.extend([0xab; 32]);
    let unknown_keyed = GovernanceSigner::Unknown {
        code: 300,
        key: Some(key),
    };
    let mut unknown_keyed_bytes = vec![0xac, 0x02, 0x01];
    unknown_keyed_bytes.extend([0xab; 32]);
    let vectors = [
        (device, device_bytes),
        (GovernanceSigner::Root, vec![0x01]),
        (
            GovernanceSigner::Unknown { code: 2, key: None },
            vec![0x02, 0x00],
        ),
        (unknown_keyed, unknown_keyed_bytes),
    ];
    for (signer, bytes) in vectors {
        assert_eq!(postcard::to_allocvec(&signer).unwrap(), bytes);
        assert_eq!(
            postcard::from_bytes::<GovernanceSigner>(&bytes).unwrap(),
            signer
        );
    }
    // A device code without its key, or an unknown code without its key tag, is malformed.
    assert!(postcard::from_bytes::<GovernanceSigner>(&[0x00; 31]).is_err());
    assert!(postcard::from_bytes::<GovernanceSigner>(&[0x02]).is_err());
    // An unknown signer can never take a known code.
    for code in [0, 1] {
        assert!(postcard::to_allocvec(&GovernanceSigner::Unknown { code, key: None }).is_err());
    }
}

fn with_action(kind: u16, schema: u16) -> GovernanceEnvelope {
    let mut envelope = authorization(1);
    let body = &mut envelope.unsigned.id_body;
    body.action_kind = GovernanceActionKind::from_code(kind).unwrap();
    body.action_schema_version = schema;
    body.action_payload = GovernanceActionPayload::new(vec![0x5a; 5]).unwrap();
    envelope.unsigned.governance_op_id = derive_governance_op_id(body).unwrap();
    envelope
}

/// Wire finding 1: only an unknown kind follows the even/odd rule. A known kind at a schema
/// this build does not read is a newer app's action, never an ignorable link.
#[test]
fn a_known_action_at_an_unknown_schema_needs_a_newer_app() {
    use crate::governance::GovernanceSemantics;
    // DEVICE_ACTIVATED is even, but it is a kind this build knows, so schema 2 is not a link
    // this build may skip: it is an activation whose semantics this build cannot read.
    let envelope = with_action(4, 2);
    assert_eq!(envelope.semantics(), GovernanceSemantics::NeedsNewerApp);
    assert!(matches!(
        encode_canonical_body(&envelope),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(4)))
    ));
}

#[test]
fn governance_actions_follow_the_even_odd_rule() {
    use crate::governance::GovernanceSemantics;
    // An unknown even kind is ignorable: it decodes with its payload opaque, under either known
    // signer.
    for (kind, schema) in [(6, 1), (0x1000, 3)] {
        let mut envelope = with_action(kind, schema);
        for signer in [
            GovernanceSigner::Root,
            GovernanceSigner::Device {
                signing_public_key: Ed25519PublicKey::from_bytes([3; 32]),
            },
        ] {
            envelope.signer = signer;
            let bytes = encode_canonical_body(&envelope).unwrap();
            assert_eq!(
                decode_canonical_body::<GovernanceEnvelope>(&bytes).unwrap(),
                envelope
            );
            assert_eq!(envelope.semantics(), GovernanceSemantics::Ignorable);
        }
    }
    // An odd unknown kind or an odd kind at an unknown schema needs a newer app.
    for (kind, schema) in [(9, 1), (1, 3), (3, 2)] {
        let envelope = with_action(kind, schema);
        assert_eq!(envelope.semantics(), GovernanceSemantics::NeedsNewerApp);
        assert!(matches!(
            encode_canonical_body(&envelope),
            Err(CanonicalWireError::Unknown(UnknownPart::Kind(code))) if code == kind
        ));
    }
    // An unknown signer cannot be verified here, even on an ignorable kind.
    let mut envelope = with_action(6, 1);
    envelope.signer = GovernanceSigner::Unknown { code: 5, key: None };
    assert_eq!(envelope.semantics(), GovernanceSemantics::NeedsNewerApp);
    assert!(matches!(
        encode_canonical_body(&envelope),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(5)))
    ));
    // A known kind keeps its signer rule and is known.
    let known = authorization(2);
    assert_eq!(known.semantics(), GovernanceSemantics::Known);
    assert!(
        known
            .unsigned
            .id_body
            .is_known_action(GovernanceActionKind::AUTHORIZE)
    );
    assert!(
        !with_action(4, 2)
            .unsigned
            .id_body
            .is_known_action(GovernanceActionKind::DEVICE_ACTIVATED)
    );
}
