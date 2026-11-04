//! Exact bounds and every future-field path cover long-lived public request state.
#![allow(clippy::unwrap_used)]
use super::*;
mod request_node;
use crate::{
    bounded::BoundedBytes,
    codec::CanonicalBody,
    mailbox::{
        storage_types::client_control::forward_tests::{
            bootstrap, certificate, forward, locator, ticket,
        },
        work::AdmissionKind,
    },
    wire::Ed25519Signature,
};
#[test]
fn all_request_rows_have_exact_structural_maxima_and_preserve_forward_fields() {
    assert_eq!(
        ClientRequestDestination::STRUCTURAL_MAX_BYTES,
        ClientRequestDestination::MAX_BODY_BYTES
    );
    assert_eq!(
        ClientRequestIntent::STRUCTURAL_MAX_BYTES,
        ClientRequestIntent::MAX_BODY_BYTES
    );
    let destination = ClientRequestDestination {
        store: StoreId::from_bytes([1; 16]),
        copy: CanonicalBytes::from_value(&crate::mailbox::operation_tests::copy(1)).unwrap(),
        admission: CanonicalBytes::from_value(&Admission {
            kind: AdmissionKind::INVITATION,
            payload: BoundedBytes::new(vec![2; 32]).unwrap(),
            ext: Default::default(),
        })
        .unwrap(),
        state: RequestDeliveryState::READY,
        retry_at_ms: 1,
        attempts: 0,
        ext: Default::default(),
    };
    forward(destination.clone(), |r| r.attempts += 1);
    let account = AccountId::from_bytes([1; 32]);
    let peer = AccountId::from_bytes([2; 32]);
    let request = RequestPlain {
        request_id: [3; 16],
        sender: account,
        name: BoundedBytes::new(Vec::new()).unwrap(),
        recipient: peer,
        greeting: BoundedBytes::new(Vec::new()).unwrap(),
        created_at: 1,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: crate::mailbox::request::RequestPlainExtensions {
            mailbox: Some(crate::mailbox::request::RequestMailbox {
                certificate: certificate(),
                reply_ticket: ticket(),
                sender_bootstrap: bootstrap(),
                authority: locator(),
                ext: Default::default(),
            }),
            ..Default::default()
        },
    };
    let mut intent = ClientRequestIntent {
        account,
        peer,
        request_id: request.request_id,
        request: CanonicalBytes::from_value(&request).unwrap(),
        seed: [4; 32],
        destinations: BoundedVec::new(vec![CanonicalBytes::from_value(&destination).unwrap()])
            .unwrap(),
        not_after: 10,
        authority_fingerprint: [5; 32],
        phase: RequestIntentPhase::OPEN,
        ext: crate::mailbox::storage_types::client_request::RequestIntentExtensions {
            bootstrap: Some(bootstrap().decode().unwrap()),
            ..Default::default()
        },
    };
    intent.ext.unknown.push(6, vec![9]);
    let bytes = crate::codec::encode_canonical_body(&intent).unwrap();
    let mut decoded = crate::codec::decode_canonical_body::<ClientRequestIntent>(&bytes).unwrap();
    assert!(decoded.ext == intent.ext);
    decoded.phase = RequestIntentPhase::CANCELLED;
    let changed = crate::codec::encode_canonical_body(&decoded).unwrap();
    let changed = crate::codec::decode_canonical_body::<ClientRequestIntent>(&changed).unwrap();
    assert!(changed.ext == intent.ext);
    assert_eq!(changed.phase, RequestIntentPhase::CANCELLED);
    intent.ext.unknown.push(3, vec![7]);
    let critical = crate::codec::encode_canonical_body(&intent).unwrap();
    assert!(matches!(
        crate::codec::decode_canonical_body::<ClientRequestIntent>(&critical),
        Err(crate::codec::CanonicalWireError::Unknown(_))
    ));
    let (retained, unknown) =
        crate::codec::decode_canonical_body_preserving_unknown::<ClientRequestIntent>(&critical)
            .unwrap();
    assert!(unknown.is_some());
    assert_eq!(
        crate::codec::encode_canonical_body(&retained).unwrap(),
        critical
    );
}
