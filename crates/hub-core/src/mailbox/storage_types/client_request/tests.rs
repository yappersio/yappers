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
        certificate: certificate(),
        reply_ticket: ticket(),
        sender_bootstrap: bootstrap(),
        authority: locator(),
        greeting: BoundedBytes::new(Vec::new()).unwrap(),
        created_at: 1,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    forward(
        ClientRequestIntent {
            account,
            peer,
            request_id: request.request_id,
            request: CanonicalBytes::from_value(&request).unwrap(),
            bootstrap: bootstrap(),
            seed: [4; 32],
            destinations: BoundedVec::new(vec![CanonicalBytes::from_value(&destination).unwrap()])
                .unwrap(),
            not_after: 10,
            authority_fingerprint: [5; 32],
            phase: RequestIntentPhase::OPEN,
            ext: Default::default(),
        },
        |r| r.phase = RequestIntentPhase::CANCELLED,
    );
}
