//! Real root-certified R nodes from both directions participate without any lane head.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::mailbox::tickets::{RequestDraft, compose_request, prepare_reply_grants};
use hub_core::mailbox::request::RequestPlain;
use hub_store::mailbox::test_support::{Fixture, owner_image, owner_service};
use hub_viewbase::{
    ManifestCatalog, RelationshipDirectionInput, RelationshipDirectionQuarantine,
    RelationshipLaneQuarantine, RelationshipRequestInput, reduce_relationship_direction,
    reduce_relationship_request, validate_complete_governance,
};

fn request(f: &Fixture, id: u8, time: u64) -> RequestPlain {
    let prepared = f
        .store
        .mailbox()
        .prepare_control_image(f.local.account(), owner_image(f, 1, 1, 1), |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().install_control_image(prepared).unwrap();
    prepare_reply_grants(
        true,
        &f.store,
        f.local.account(),
        f.peer.account(),
        &f.local.device,
        |_| Some(owner_service().public_key()),
    )
    .unwrap();
    compose_request(
        &f.store,
        f.local.account(),
        &f.local.device,
        &f.local.certificate,
        RequestDraft {
            request_id: [id; 16],
            recipient: f.peer.account(),
            name: "Peer",
            greeting: "Hello",
            created_at: time,
        },
        |_| Some(owner_service().public_key()),
    )
    .unwrap()
}
fn direction(
    f: &Fixture,
    owner: AccountId,
    peer: AccountId,
    requests: &[RequestPlain],
) -> RelationshipDirectionReduction {
    let governance =
        validate_complete_governance(f.local.account(), f.local.authority.operations()).unwrap();
    let mut manifests = ManifestCatalog::new();
    manifests
        .seed_from_complete_governance(
            f.local.manifest(),
            f.local.authority.operations(),
            &governance,
        )
        .unwrap();
    let reduced = requests
        .iter()
        .map(|request| {
            assert!(matches!(
                f.store
                    .mailbox()
                    .resolve_request_anchor(
                        request,
                        f.local.authority.operations(),
                        &governance,
                        &mut manifests
                    )
                    .unwrap(),
                hub_store::mailbox::requests::RequestAnchorResolution::Ready
            ));
            reduce_relationship_request(RelationshipRequestInput {
                freeze_openings: std::sync::Arc::from([]),
                owner,
                peer,
                request,
                governance: Some(&governance),
                manifests: &manifests,
                quarantine: RelationshipLaneQuarantine::default(),
            })
        })
        .collect::<Vec<_>>();
    assert!(reduced.iter().all(|request| request.accepted().is_some()));
    reduce_relationship_direction(RelationshipDirectionInput {
        event_account: f.local.account(),
        peer_account: f.peer.account(),
        requests: &reduced,
        lanes: &[],
        quarantine: RelationshipDirectionQuarantine::default(),
    })
    .unwrap()
}
fn fixture() -> (
    RelationshipDirectionReduction,
    RelationshipDirectionReduction,
    BTreeMap<RelationshipEventId, u64>,
    [RelationshipEventId; 3],
) {
    let local = Fixture::with_accounts(11, 22, false);
    let peer = Fixture::with_accounts(22, 11, false);
    let first = request(&local, 231, 1000);
    let incoming = request(&peer, 232, 2000);
    let later = request(&local, 233, 3000);
    let id = |request: &RequestPlain| {
        hub_core::relationship_publication::derive_relationship_mailbox_request_id(request).unwrap()
    };
    let ids = [id(&first), id(&incoming), id(&later)];
    let times = BTreeMap::from([(ids[0], 1000), (ids[1], 2000), (ids[2], 3000)]);
    (
        direction(
            &local,
            local.local.account(),
            peer.local.account(),
            &[first, later],
        ),
        direction(
            &peer,
            local.local.account(),
            peer.local.account(),
            &[incoming],
        ),
        times,
        ids,
    )
}
#[test]
fn both_directions_and_older_requests_remain_available_to_the_bounded_parent_chooser() {
    let (local, peer, times, ids) = fixture();
    assert!(local.heads().is_empty());
    assert!(peer.heads().is_empty());
    let ordered = group(&local, &peer, &times).unwrap();
    assert_eq!(ordered.len(), 2);
    assert!(ordered.contains(&vec![ids[2], ids[0]]));
    assert!(ordered.contains(&vec![ids[1]]));
    assert_eq!(group(&peer, &local, &times).unwrap(), ordered);
}
#[test]
fn missing_signed_metadata_cannot_silently_change_which_request_is_selected() {
    let (local, peer, mut times, ids) = fixture();
    times.remove(&ids[2]);
    assert_eq!(
        group(&local, &peer, &times),
        Err(RequestParentOrderError::Timestamp)
    );
}
#[test]
fn another_pair_cannot_contribute_a_private_policy_parent() {
    let (local, _, times, _) = fixture();
    let other = reduce_relationship_direction(RelationshipDirectionInput {
        event_account: AccountId::from_bytes([234; 32]),
        peer_account: local.event_account(),
        lanes: &[],
        requests: &[],
        quarantine: RelationshipDirectionQuarantine::default(),
    })
    .unwrap();
    assert_eq!(
        group(&local, &other, &times),
        Err(RequestParentOrderError::Directions)
    );
}

#[test]
fn a_malformed_request_certificate_does_not_hide_other_document_nodes() {
    use hub_core::relationship_publication::RelationshipDocumentRecord;
    let f = Fixture::new();
    let request = request(&f, 213, 1000);
    let valid = RelationshipDocumentRecord::mailbox_request(&request).unwrap();
    let mut invalid = valid.clone();
    let certificate = request.mailbox().unwrap().certificate.as_bytes();
    let mut bytes = invalid.value.as_slice().to_vec();
    let at = bytes
        .windows(certificate.len())
        .position(|part| part == certificate)
        .unwrap();
    bytes[at..at + 32].fill(0);
    invalid.value = hub_core::bounded::BoundedBytes::new(bytes).unwrap();
    let pair = hub_core::document::RelationshipDocumentIdBody {
        version: hub_core::wire::WireVersion::new(),
        owner_account: f.local.account(),
        peer_account: f.peer.account(),
        generation: 1,
    };
    assert!(invalid.validate_for_descriptor(&pair).is_err());
    let grouped =
        crate::account_view_publication::group_relationship_records(&pair, &[invalid, valid])
            .unwrap();
    assert_eq!(grouped.requests.len(), 1);
    assert_eq!(grouped.requests[0].request_id, request.request_id);
}
