#[path = "support/source.rs"]
mod source_support;

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalWireError, UnknownPart, decode_canonical_body, encode_canonical_body},
    governance::{SignedOpUnsigned, derive_operation_id},
    ids::{AccountId, OperationId},
    relationship_policy::{ContactBlocked, ContactUnblocked, PrivateRelationshipPolicyPayload},
    wire::{PrivateRelationshipPolicyCode, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource, LocallyAuthoredSourceOperation};
use hub_store::{SourceAppendOutcome, Store};
use source_support::LocalSourceAuthor;

// Matches the existing local source fixture's deterministic key entropy. The
// fixture supplies the source envelope; the matching key signs the actual policy.
struct Entropy(u8);
impl EntropySource for Entropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

fn signed_policy(
    author: &LocalSourceAuthor,
    keys: &DeviceKeyBundle,
    seq: u64,
    previous: Option<OperationId>,
    payload: Vec<u8>,
) -> LocallyAuthoredSourceOperation {
    let mut body = author
        .operation(seq, previous, seq as u8)
        .operation()
        .unsigned
        .id_body
        .clone();
    body.payload = BoundedBytes::new(payload).unwrap();
    let signed = keys
        .sign_operation(SignedOpUnsigned {
            version: WireVersion::new(),
            operation_id: derive_operation_id(&body).unwrap(),
            id_body: body,
        })
        .expect("sign the real policy source operation");
    keys.prove_locally_authored(&signed)
        .expect("prove local authorship without bypassing the source boundary")
}

fn envelope(
    kind: PrivateRelationshipPolicyCode,
    body: Vec<u8>,
    parents: Vec<OperationId>,
) -> PrivateRelationshipPolicyPayload {
    PrivateRelationshipPolicyPayload {
        version: WireVersion::new(),
        policy_kind: kind,
        operation_parents: BoundedVec::new(parents).unwrap(),
        relationship_parents: BoundedVec::new(vec![]).unwrap(),
        body: BoundedBytes::new(body).unwrap(),
    }
}

#[test]
fn a_future_private_policy_stays_an_exact_source_chain_link_after_restart() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let author = LocalSourceAuthor::new(4);
    let keys = DeviceKeyBundle::generate(1, &mut Entropy(4)).unwrap();
    assert_eq!(keys.device_id(), author.selector().device_id);
    let peer = AccountId::from_bytes([2; 32]);
    let a = envelope(
        PrivateRelationshipPolicyCode::BLOCK,
        encode_canonical_body(&ContactBlocked {
            version: WireVersion::new(),
            peer_account: peer,
            request_id: None,
        })
        .unwrap(),
        vec![],
    );
    let first = signed_policy(&author, &keys, 1, None, encode_canonical_body(&a).unwrap());
    let first_head = store.local_sources().append(&first, None).unwrap();
    let future_kind: PrivateRelationshipPolicyCode = postcard::from_bytes(&[99]).unwrap();
    let future = envelope(future_kind, vec![99], vec![]);
    // A future writer's policy envelope is well-formed opaque source payload.
    // This build reports its selected kind as Unknown, while signing and local
    // source admission still use their normal canonical and authorship checks.
    let future_bytes = postcard::to_allocvec(&future).unwrap();
    assert!(matches!(
        decode_canonical_body::<PrivateRelationshipPolicyPayload>(&future_bytes),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(99)))
    ));
    let unknown = signed_policy(
        &author,
        &keys,
        2,
        Some(first_head.operation_id),
        future_bytes.clone(),
    );
    let unknown_head = store
        .local_sources()
        .append(&unknown, Some(first_head))
        .unwrap();
    let b = envelope(
        PrivateRelationshipPolicyCode::UNBLOCK,
        encode_canonical_body(&ContactUnblocked {
            version: WireVersion::new(),
            peer_account: peer,
            blocked_operation_id: first_head.operation_id,
        })
        .unwrap(),
        vec![first_head.operation_id],
    );
    let last = signed_policy(
        &author,
        &keys,
        3,
        Some(unknown_head.operation_id),
        encode_canonical_body(&b).unwrap(),
    );
    let last_head = store
        .local_sources()
        .append(&last, Some(unknown_head))
        .unwrap();
    let expected = [
        first.operation().clone(),
        unknown.operation().clone(),
        last.operation().clone(),
    ];
    let expected_bytes: Vec<_> = expected
        .iter()
        .map(|operation| encode_canonical_body(operation).unwrap())
        .collect();
    drop(store);

    let reopened = Store::open(Some(temp.path()))
        .expect("a store containing a future private policy must reopen");
    assert_eq!(
        reopened.local_sources().head(author.selector()).unwrap(),
        Some(last_head)
    );
    let retained = reopened
        .local_sources()
        .load_chain(author.selector())
        .unwrap();
    assert_eq!(retained.as_slice(), expected.as_slice());
    assert_eq!(
        retained
            .iter()
            .map(|operation| encode_canonical_body(operation).unwrap())
            .collect::<Vec<_>>(),
        expected_bytes
    );
    assert_eq!(
        retained[1].unsigned.id_body.payload.as_slice(),
        future_bytes.as_slice()
    );
    assert_eq!(
        retained[1].unsigned.id_body.previous_operation_id,
        Some(first_head.operation_id)
    );
    assert_eq!(
        retained[2].unsigned.id_body.previous_operation_id,
        Some(unknown_head.operation_id)
    );
    assert_eq!(
        decode_canonical_body::<PrivateRelationshipPolicyPayload>(
            retained[0].unsigned.id_body.payload.as_slice()
        )
        .unwrap(),
        a
    );
    assert!(matches!(
        decode_canonical_body::<PrivateRelationshipPolicyPayload>(
            retained[1].unsigned.id_body.payload.as_slice()
        ),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(99)))
    ));
    assert_eq!(
        decode_canonical_body::<PrivateRelationshipPolicyPayload>(
            retained[2].unsigned.id_body.payload.as_slice()
        )
        .unwrap(),
        b
    );
    assert_eq!(
        reopened
            .local_sources()
            .append_idempotent(&unknown, Some(first_head))
            .unwrap(),
        SourceAppendOutcome::AlreadyPresent(unknown_head)
    );
    assert_eq!(
        reopened.local_sources().head(author.selector()).unwrap(),
        Some(last_head)
    );
}
