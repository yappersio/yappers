//! Approved request-node identity, critical-anchor and record-boundary vectors.
use super::*;
use crate::{
    codec::{
        CanonicalWireError, ExtensionRegion, UnknownPart, decode_canonical_body,
        encode_canonical_body,
    },
    document::RelationshipDocumentIdBody,
    relationship_publication::{
        RelationshipDocumentRecord, RelationshipDocumentRecordKind,
        RelationshipPublicationBuildError, RelationshipPublicationError,
        derive_relationship_mailbox_request_id,
    },
};
#[path = "request_node/live.rs"]
mod live;
#[path = "request_node/maximum.rs"]
mod maximum;

fn request() -> RequestPlain {
    RequestPlain {
        request_id: [3; 16],
        sender: AccountId::from_bytes([1; 32]),
        recipient: AccountId::from_bytes([2; 32]),
        name: BoundedBytes::new(b"Node".to_vec()).unwrap(),
        greeting: BoundedBytes::new(b"Hello".to_vec()).unwrap(),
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
            author_manifest_id: Some([9; 32]),
            ..Default::default()
        },
    }
}
#[test]
fn anchor_is_exactly_thirty_five_bytes_and_absence_stays_inert() {
    let value = request();
    let mut without_anchor = value.ext.clone();
    without_anchor.author_manifest_id = None;
    assert_eq!(value.ext.encoded_len() - without_anchor.encoded_len(), 34);
    assert_eq!(RequestPlain::MAX_BODY_BYTES, 3672);
    assert_eq!(RequestPlain::MAX_EXTENSION_BYTES, 2874);
    let mut missing = value.clone();
    missing.ext.author_manifest_id = None;
    let missing =
        decode_canonical_body::<RequestPlain>(&encode_canonical_body(&missing).unwrap()).unwrap();
    assert!(matches!(
        RelationshipDocumentRecord::mailbox_request(&missing),
        Err(RelationshipPublicationBuildError::MissingMailboxRequestAnchor)
    ));
    let mut critical = value;
    critical.ext.unknown.push(11, vec![7]);
    let raw = postcard::to_allocvec(&critical).unwrap();
    assert!(matches!(
        decode_canonical_body::<RequestPlain>(&raw),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(11)))
    ));
}
/// L11: a renewal names the incarnation it continues (field 9, critical); a root node names
/// none, so it is its own incarnation, and a node naming one without renewing is refused.
#[test]
fn an_incarnation_is_named_by_a_renewal_only() {
    use crate::relationship_publication::relationship_request_incarnation;
    let root = request();
    let root_id = derive_relationship_mailbox_request_id(&root).unwrap();
    assert_eq!(relationship_request_incarnation(&root, root_id), root_id);
    let mut renewal = request();
    renewal.ext.supersedes = Some(root_id.into_bytes());
    renewal.ext.incarnation = Some([5; 32]);
    let bytes = encode_canonical_body(&renewal).unwrap();
    let decoded = decode_canonical_body::<RequestPlain>(&bytes).unwrap();
    let renewal_id = derive_relationship_mailbox_request_id(&decoded).unwrap();
    assert_eq!(
        relationship_request_incarnation(&decoded, renewal_id),
        crate::ids::RelationshipEventId::from_bytes([5; 32]),
        "the claim is taken as signed, whatever node it renews"
    );
    let mut unchained = request();
    unchained.ext.incarnation = Some([5; 32]);
    assert!(encode_canonical_body(&unchained).is_err());
    let mut zero = renewal;
    zero.ext.incarnation = Some([0; 32]);
    assert!(encode_canonical_body(&zero).is_err());
}
#[test]
fn unsigned_request_identity_excludes_only_signature_and_preserves_ext() {
    let original = request();
    let id = derive_relationship_mailbox_request_id(&original).unwrap();
    assert_eq!(
        id.as_bytes(),
        &[
            0x83, 0xbd, 0xa2, 0xbb, 0x69, 0x59, 0x66, 0x70, 0x6b, 0x1c, 0xf4, 0xd1, 0x59, 0x96,
            0x4f, 0xb9, 0xdb, 0x57, 0x90, 0xaf, 0xc0, 0xcf, 0x8b, 0x2c, 0xf8, 0x81, 0xbf, 0x4b,
            0x87, 0x01, 0x79, 0x6f
        ]
    );
    let mut resigned = original.clone();
    resigned.signature = Ed25519Signature::from_bytes([99; 64]);
    assert_eq!(
        derive_relationship_mailbox_request_id(&resigned).unwrap(),
        id
    );
    for mutation in 0..4 {
        let mut changed = original.clone();
        match mutation {
            0 => changed.created_at += 1,
            1 => changed.greeting = BoundedBytes::new(b"Other".to_vec()).unwrap(),
            2 => changed.ext.author_manifest_id = Some([10; 32]),
            _ => changed.ext.unknown.push(2, vec![8]),
        }
        assert_ne!(
            derive_relationship_mailbox_request_id(&changed).unwrap(),
            id
        );
    }
}
#[test]
fn exact_request_record_uses_event_identity_and_checks_its_pair() {
    let value = maximum::request();
    let bytes = encode_canonical_body(&value).unwrap();
    assert!(bytes.len() > 3500 && bytes.len() <= 3672);
    let record = RelationshipDocumentRecord::mailbox_request(&value).unwrap();
    assert_eq!(
        record.record_kind,
        RelationshipDocumentRecordKind::MAILBOX_REQUEST
    );
    assert_eq!(record.record_kind.code(), 3);
    assert_eq!(record.value.as_slice(), bytes);
    let encoded = postcard::to_allocvec(&record).unwrap();
    assert!(encoded.len() <= crate::limits::RELATIONSHIP_DOCUMENT_RECORD_BYTES);
    let mut decoded: RelationshipDocumentRecord = postcard::from_bytes(&encoded).unwrap();
    let pair = RelationshipDocumentIdBody {
        version: crate::wire::WireVersion::new(),
        owner_account: value.sender,
        peer_account: value.recipient,
        generation: 1,
    };
    decoded.validate_for_descriptor(&pair).unwrap();
    let wrong = RelationshipDocumentIdBody {
        peer_account: AccountId::from_bytes([88; 32]),
        ..pair.clone()
    };
    assert!(matches!(
        decoded.validate_for_descriptor(&wrong),
        Err(RelationshipPublicationError::RecordSelectorMismatch)
    ));
    decoded.event_id = Some(crate::ids::RelationshipEventId::from_bytes([77; 32]));
    assert!(matches!(
        decoded.validate_for_descriptor(&pair),
        Err(RelationshipPublicationError::RecordIdMismatch)
    ));
}
