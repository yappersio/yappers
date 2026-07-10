use hub_core::{
    codec::{CanonicalBodyV1, WireBodyV1, encode_canonical_body, encode_v1_frame},
    domains::{AadDomain, SignatureDomain, aad_transcript, signature_preimage},
    governance::{
        derive_document_id, derive_governance_op_id, derive_operation_id, derive_scope_id,
    },
    manifest::derive_manifest_id,
    packet::derive_packet_id,
    wire::{derive_capability_id, derive_encryption_key_id},
};

use super::wire_fixture_graph::FixtureGraph;
pub fn golden_vectors() -> Vec<(&'static str, Vec<u8>)> {
    let graph = FixtureGraph::new();
    let mut vectors = Vec::with_capacity(66);

    body(
        &mut vectors,
        "BODY_DEVICE_AUTHORIZED_PAYLOAD",
        &graph.device_authorized,
    );
    body(&mut vectors, "BODY_DEVICE_MANIFEST", &graph.manifest);
    body(
        &mut vectors,
        "BODY_DEVICE_MANIFEST_CHECKPOINT",
        &graph.checkpoint,
    );
    body(
        &mut vectors,
        "BODY_DEVICE_MANIFEST_CHECKPOINT_UNSIGNED",
        &graph.checkpoint_unsigned,
    );
    body(
        &mut vectors,
        "BODY_DEVICE_REVOKED_PAYLOAD",
        &graph.device_revoked,
    );
    body(&mut vectors, "BODY_DEVICE_SYNC", &graph.device_sync);
    body(&mut vectors, "BODY_DOCUMENT_ID", &graph.document_id_body);
    body(&mut vectors, "BODY_FRIEND_DECISION", &graph.friend_decision);
    body(
        &mut vectors,
        "BODY_FRIEND_DECISION_PAYLOAD",
        &graph.friend_decision_payload,
    );
    body(&mut vectors, "BODY_FRIEND_REQUEST", &graph.friend_request);
    body(
        &mut vectors,
        "BODY_FRIEND_REQUEST_PAYLOAD",
        &graph.friend_request_payload,
    );
    body(
        &mut vectors,
        "BODY_GOVERNANCE_OP_ID",
        &graph.governance_id_body,
    );
    body(&mut vectors, "BODY_HUB_CARD", &graph.hub_card);
    body(
        &mut vectors,
        "BODY_HUB_CARD_UNSIGNED",
        &graph.hub_card_unsigned,
    );
    body(&mut vectors, "BODY_KEY_SLOT_AAD", &graph.key_slot_aad);
    body(&mut vectors, "BODY_MAILBOX_COMMAND", &graph.mailbox_command);
    body(
        &mut vectors,
        "BODY_MANIFEST_GOVERNANCE_PROOF",
        &graph.manifest_proof,
    );
    body(&mut vectors, "BODY_MANIFEST_ID", &graph.manifest_id_body);
    body(&mut vectors, "BODY_OPERATION_ID", &graph.operation_id_body);
    body(&mut vectors, "BODY_PACKET_AAD", &graph.packet_aad);
    body(&mut vectors, "BODY_PACKET_ENVELOPE", &graph.packet);
    body(&mut vectors, "BODY_PACKET_ID", &graph.packet_id_body);
    body(&mut vectors, "BODY_PACKET_SIGNABLE", &graph.packet_signable);
    body(&mut vectors, "BODY_PAIRING", &graph.pairing);
    body(
        &mut vectors,
        "BODY_PAYLOAD_DESCRIPTOR",
        &graph.payload_descriptor,
    );
    body(&mut vectors, "BODY_RECEIPT", &graph.receipt);
    body(
        &mut vectors,
        "BODY_RECEIPT_UNSIGNED",
        &graph.receipt_unsigned,
    );
    body(&mut vectors, "BODY_ROOT_GOVERNANCE", &graph.root_governance);
    body(
        &mut vectors,
        "BODY_ROOT_GOVERNANCE_UNSIGNED",
        &graph.root_governance_unsigned,
    );
    body(&mut vectors, "BODY_SCOPE_ID", &graph.scope_id_body);
    body(&mut vectors, "BODY_SIGNED_OP", &graph.signed_op);
    body(
        &mut vectors,
        "BODY_SIGNED_OP_UNSIGNED",
        &graph.signed_op_unsigned,
    );
    body(
        &mut vectors,
        "BODY_TRANSPORT_BINDING",
        &graph.transport_binding,
    );
    body(
        &mut vectors,
        "BODY_TRANSPORT_BINDING_UNSIGNED",
        &graph.transport_binding_unsigned,
    );

    frame(&mut vectors, "FRAME_DEVICE_MANIFEST", &graph.manifest);
    frame(&mut vectors, "FRAME_DEVICE_SYNC", &graph.device_sync);
    frame(
        &mut vectors,
        "FRAME_FRIEND_DECISION",
        &graph.friend_decision,
    );
    frame(&mut vectors, "FRAME_FRIEND_REQUEST", &graph.friend_request);
    frame(&mut vectors, "FRAME_HUB_CARD", &graph.hub_card);
    frame(
        &mut vectors,
        "FRAME_MAILBOX_COMMAND",
        &graph.mailbox_command,
    );
    frame(&mut vectors, "FRAME_PACKET_ENVELOPE", &graph.packet);
    frame(&mut vectors, "FRAME_PAIRING", &graph.pairing);
    frame(&mut vectors, "FRAME_RECEIPT", &graph.receipt);
    frame(
        &mut vectors,
        "FRAME_ROOT_GOVERNANCE",
        &graph.root_governance,
    );
    frame(&mut vectors, "FRAME_SIGNED_OP", &graph.signed_op);
    frame(
        &mut vectors,
        "FRAME_TRANSPORT_BINDING",
        &graph.transport_binding,
    );

    signature(
        &mut vectors,
        "SIGNATURE_PREIMAGE_DEVICE_MANIFEST",
        SignatureDomain::DeviceManifest,
        &graph.checkpoint_unsigned,
    );
    signature(
        &mut vectors,
        "SIGNATURE_PREIMAGE_DEVICE_OPERATION",
        SignatureDomain::DeviceOperation,
        &graph.signed_op_unsigned,
    );
    signature(
        &mut vectors,
        "SIGNATURE_PREIMAGE_DEVICE_SYNC",
        SignatureDomain::DeviceSync,
        &graph.device_sync,
    );
    signature(
        &mut vectors,
        "SIGNATURE_PREIMAGE_HUB_CARD",
        SignatureDomain::HubCard,
        &graph.hub_card_unsigned,
    );
    signature(
        &mut vectors,
        "SIGNATURE_PREIMAGE_MAILBOX_COMMAND",
        SignatureDomain::MailboxCommand,
        &graph.mailbox_command,
    );
    signature(
        &mut vectors,
        "SIGNATURE_PREIMAGE_PACKET",
        SignatureDomain::Packet,
        &graph.packet_signable,
    );
    signature(
        &mut vectors,
        "SIGNATURE_PREIMAGE_PAIRING_CONTROL",
        SignatureDomain::PairingControl,
        &graph.pairing,
    );
    signature(
        &mut vectors,
        "SIGNATURE_PREIMAGE_RECEIPT",
        SignatureDomain::Receipt,
        &graph.receipt_unsigned,
    );
    signature(
        &mut vectors,
        "SIGNATURE_PREIMAGE_ROOT_GOVERNANCE",
        SignatureDomain::RootGovernance,
        &graph.root_governance_unsigned,
    );
    signature(
        &mut vectors,
        "SIGNATURE_PREIMAGE_TRANSPORT_BINDING",
        SignatureDomain::TransportBinding,
        &graph.transport_binding_unsigned,
    );

    aad(
        &mut vectors,
        "AAD_TRANSCRIPT_HPKE_KEY_SLOT",
        AadDomain::HpkeKeySlot,
        &graph.key_slot_aad,
    );
    aad(
        &mut vectors,
        "AAD_TRANSCRIPT_PACKET_PAYLOAD",
        AadDomain::PacketPayload,
        &graph.packet_aad,
    );

    vectors.extend([
        (
            "IDENTIFIER_CAPABILITY",
            derive_capability_id(&graph.capability_secret)
                .into_bytes()
                .to_vec(),
        ),
        (
            "IDENTIFIER_DOCUMENT",
            derive_document_id(&graph.document_id_body)
                .expect("fixture document id must derive")
                .into_bytes()
                .to_vec(),
        ),
        (
            "IDENTIFIER_ENCRYPTION_KEY",
            derive_encryption_key_id(&graph.encryption_public_key)
                .into_bytes()
                .to_vec(),
        ),
        (
            "IDENTIFIER_GOVERNANCE_OPERATION",
            derive_governance_op_id(&graph.governance_id_body)
                .expect("fixture governance id must derive")
                .into_bytes()
                .to_vec(),
        ),
        (
            "IDENTIFIER_MANIFEST",
            derive_manifest_id(&graph.manifest_id_body)
                .expect("fixture manifest id must derive")
                .into_bytes()
                .to_vec(),
        ),
        (
            "IDENTIFIER_OPERATION",
            derive_operation_id(&graph.operation_id_body)
                .expect("fixture operation id must derive")
                .into_bytes()
                .to_vec(),
        ),
        (
            "IDENTIFIER_PACKET",
            derive_packet_id(&graph.packet_id_body)
                .expect("fixture packet id must derive")
                .into_bytes()
                .to_vec(),
        ),
        (
            "IDENTIFIER_SCOPE",
            derive_scope_id(&graph.scope_id_body)
                .expect("fixture scope id must derive")
                .into_bytes()
                .to_vec(),
        ),
    ]);

    vectors.sort_unstable_by_key(|(name, _)| *name);
    assert_eq!(vectors.len(), 66, "golden fixture vector count changed");
    assert!(
        vectors.windows(2).all(|pair| pair[0].0 != pair[1].0),
        "golden fixture names must be unique"
    );
    vectors
}

fn body<T: CanonicalBodyV1>(
    vectors: &mut Vec<(&'static str, Vec<u8>)>,
    name: &'static str,
    value: &T,
) {
    let bytes = encode_canonical_body(value)
        .unwrap_or_else(|error| panic!("failed to encode {name}: {error}"));
    vectors.push((name, bytes));
}

fn frame<T: WireBodyV1>(vectors: &mut Vec<(&'static str, Vec<u8>)>, name: &'static str, value: &T) {
    let bytes =
        encode_v1_frame(value).unwrap_or_else(|error| panic!("failed to frame {name}: {error}"));
    vectors.push((name, bytes));
}

fn signature<T: CanonicalBodyV1>(
    vectors: &mut Vec<(&'static str, Vec<u8>)>,
    name: &'static str,
    domain: SignatureDomain,
    value: &T,
) {
    let canonical = encode_canonical_body(value)
        .unwrap_or_else(|error| panic!("failed to encode {name}: {error}"));
    let bytes = signature_preimage(domain, &canonical)
        .unwrap_or_else(|error| panic!("failed to build {name}: {error}"));
    vectors.push((name, bytes));
}

fn aad<T: CanonicalBodyV1>(
    vectors: &mut Vec<(&'static str, Vec<u8>)>,
    name: &'static str,
    domain: AadDomain,
    value: &T,
) {
    let canonical = encode_canonical_body(value)
        .unwrap_or_else(|error| panic!("failed to encode {name}: {error}"));
    let bytes = aad_transcript(domain, &canonical)
        .unwrap_or_else(|error| panic!("failed to build {name}: {error}"));
    vectors.push((name, bytes));
}
