//! Request records consume the same document event count/byte budget as lane events.
use super::*;
use hub_core::ids::{AccountId, ManifestId};
#[path = "../../../hub-core/tests/support/mailbox_request.rs"]
mod fixture;

#[test]
fn request_nodes_hit_event_count_and_byte_caps_without_charging_duplicates() {
    let owner = AccountId::from_bytes([1; 32]);
    let peer = AccountId::from_bytes([2; 32]);
    let mut request = fixture::request(owner, peer, ManifestId::from_bytes([3; 32]));
    let record = RelationshipDocumentRecord::mailbox_request(&request).unwrap();
    request.request_id = [21; 16];
    let next = RelationshipDocumentRecord::mailbox_request(&request).unwrap();
    for count_limit in [false, true] {
        let descriptor = RelationshipDocumentIdBody {
            version: hub_core::wire::WireVersion::new(),
            owner_account: owner,
            peer_account: peer,
            generation: 1,
        };
        let mut limits = RelationshipDocumentLimits::production();
        if count_limit {
            limits.max_events = 1;
        } else {
            limits.max_event_bytes = record.value.as_slice().len();
        }
        let mut doc = RelationshipDocument::new_with_limits(descriptor, limits).unwrap();
        doc.apply_record(&record).unwrap();
        doc.apply_record(&record).unwrap();
        let before = doc.save().unwrap();
        let error = doc.apply_record(&next).unwrap_err();
        if count_limit {
            assert!(matches!(
                error,
                RelationshipDocumentError::EventCountLimit {
                    actual: 2,
                    limit: 1
                }
            ));
        } else {
            assert!(matches!(
                error,
                RelationshipDocumentError::EventBytesLimit { .. }
            ));
        }
        assert_eq!(doc.save().unwrap(), before);
        assert_eq!(doc.metrics().event_count, 1);
        assert_eq!(doc.metrics().event_bytes, record.value.as_slice().len());
        assert_eq!(doc.metrics().freeze_count, 0);
    }
}
