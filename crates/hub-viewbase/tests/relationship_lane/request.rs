//! Real root/device signatures exercise request nodes through document and pair reduction.
use super::*;
use hub_core::{
    codec::CanonicalBytes,
    document::RelationshipDocumentIdBody,
    mailbox::{request::RequestPlain, ticket::DeviceCertificate},
    relationship_publication::{
        RelationshipDocumentRecord, derive_relationship_mailbox_request_id,
    },
    wire::ContactState,
};
use hub_viewbase::{
    RelationshipDirectionInput, RelationshipDirectionQuarantine, RelationshipDocument,
    RelationshipPairInput, RelationshipRequestInput, RelationshipRequestReduction,
    RelationshipRequestStatus, reduce_relationship_direction, reduce_relationship_pair,
    reduce_relationship_request,
};
#[path = "../../../hub-core/tests/support/mailbox_request.rs"]
mod canonical_fixture;
#[path = "request/pair.rs"]
mod pair;

fn request(f: &Fixture) -> RequestPlain {
    request_from(f, &f.device)
}
fn request_from(f: &Fixture, device: &DeviceKeyBundle) -> RequestPlain {
    let mut r = canonical_fixture::request(f.root.account_id(), f.peer, f.manifest_id);
    let certificate = f
        .root
        .sign_mailbox_device_certificate(DeviceCertificate {
            device_id: device.device_id(),
            device_generation: device.generation(),
            signing_key: device.signing_key().public_key().into_bytes(),
            encryption_key: device.encryption_key().public_key().into_bytes(),
            pending: false,
            authorization_id: governance_id(&f.authorize).into_bytes(),
            root_signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        })
        .unwrap();
    r.ext.mailbox.as_mut().unwrap().certificate = CanonicalBytes::from_value(&certificate).unwrap();
    let mut ticket = r.mailbox().unwrap().reply_ticket.decode().unwrap();
    ticket.issuer_device = device.device_id();
    ticket.issuer_generation = device.generation();
    r.ext.mailbox.as_mut().unwrap().reply_ticket = CanonicalBytes::from_value(
        &device
            .sign_mailbox_ticket(r.sender, r.recipient, ticket)
            .unwrap(),
    )
    .unwrap();
    device.sign_mailbox_request(r).unwrap()
}
fn reduce(
    f: &Fixture,
    request: &RequestPlain,
    governance: Option<&CompleteGovernance>,
    catalog: &ManifestCatalog,
) -> RelationshipRequestReduction {
    reduce_relationship_request(RelationshipRequestInput {
        freeze_openings: std::sync::Arc::from([]),
        owner: f.root.account_id(),
        peer: f.peer,
        request,
        governance,
        manifests: catalog,
        quarantine: RelationshipLaneQuarantine::default(),
    })
}

#[test]
fn mailbox_request_buffers_missing_authority_then_preserves_exact_provenance() {
    let f = Fixture::new();
    let r = request(&f);
    assert!(matches!(
        reduce(&f, &r, None, &f.catalog).status(),
        RelationshipRequestStatus::Buffered(RelationshipLaneBufferReason::GovernanceUnavailable)
    ));
    assert_eq!(
        reduce(&f, &r, Some(&f.governance), &ManifestCatalog::new()).status(),
        &RelationshipRequestStatus::Buffered(RelationshipLaneBufferReason::MissingManifest {
            manifest_id: f.manifest_id
        })
    );
    let reduced = reduce(&f, &r, Some(&f.governance), &f.catalog);
    assert_eq!(reduced.status(), &RelationshipRequestStatus::Accepted);
    let node = reduced.accepted().unwrap();
    assert_eq!(
        node.event_id,
        derive_relationship_mailbox_request_id(&r).unwrap()
    );
    assert_eq!(node.provenance.author_manifest_id, f.manifest_id);
    assert_eq!(
        node.provenance.governance_heads.as_slice(),
        f.governance.reduction().governance_heads
    );
    assert_eq!(node.author_device_id, f.device.device_id());
    assert!(node.causal_parents.is_empty());
    assert!(node.referenced_event_id.is_none());
    let direction = reduce_relationship_direction(RelationshipDirectionInput {
        event_account: r.sender,
        peer_account: r.recipient,
        lanes: &[],
        requests: &[reduced],
        quarantine: RelationshipDirectionQuarantine::default(),
    })
    .unwrap();
    assert!(direction.heads().is_empty());
    assert!(direction.accepted().is_empty());
    let reverse = reduce_relationship_direction(RelationshipDirectionInput {
        event_account: r.recipient,
        peer_account: r.sender,
        lanes: &[],
        requests: &[],
        quarantine: RelationshipDirectionQuarantine::default(),
    })
    .unwrap();
    for flipped in [false, true] {
        let (local, peer) = if flipped {
            (&reverse, &direction)
        } else {
            (&direction, &reverse)
        };
        let pair = reduce_relationship_pair(RelationshipPairInput {
            local_account: local.event_account(),
            peer_account: peer.event_account(),
            local_direction: local,
            peer_direction: peer,
        })
        .unwrap();
        let contact = pair.contact().unwrap();
        assert_eq!(contact.state, ContactState::PENDING);
        assert_eq!(
            contact.requested.as_ref().unwrap().event_id,
            derive_relationship_mailbox_request_id(&r).unwrap()
        );
    }
}

#[test]
fn mailbox_request_rejects_bad_signatures_wrong_pair_missing_anchor_and_unknown_critical() {
    let f = Fixture::new();
    let original = request(&f);
    for mutation in 0..4 {
        let mut r = original.clone();
        match mutation {
            0 => r.signature = tamper(r.signature),
            1 => r.recipient = r.sender,
            2 => r.ext.author_manifest_id = None,
            _ => {
                let mut cert = r.mailbox().unwrap().certificate.decode().unwrap();
                cert.root_signature = tamper(cert.root_signature);
                r.ext.mailbox.as_mut().unwrap().certificate =
                    CanonicalBytes::from_value(&cert).unwrap();
            }
        }
        let reduced = reduce(&f, &r, Some(&f.governance), &f.catalog);
        assert!(matches!(
            reduced.status(),
            RelationshipRequestStatus::Rejected(_)
        ));
        assert!(reduced.accepted().is_none());
    }
    let mut future = original;
    add_future_critical(&mut future);
    assert!(matches!(
        reduce(&f, &future, Some(&f.governance), &f.catalog).status(),
        RelationshipRequestStatus::Unknown(_)
    ));
}

#[test]
fn mailbox_request_rejects_root_certified_device_outside_anchor_and_frozen_author() {
    let f = Fixture::new();
    let stranger = DeviceKeyBundle::generate(
        1,
        &mut ScriptEntropy {
            values: [[81; 32], [82; 32], [83; 32]],
            index: 0,
        },
    )
    .unwrap();
    let r = request_from(&f, &stranger);
    // A certified device absent from governance is buffered, never admitted.
    assert!(matches!(
        reduce(&f, &r, Some(&f.governance), &f.catalog).status(),
        RelationshipRequestStatus::Buffered(_)
    ));
    let authorization = f
        .root
        .authorize_device(
            &stranger,
            IrohEndpointId::from_bytes([84; 32]),
            refs([governance_id(&f.authorize)]),
            1,
        )
        .unwrap();
    let complete =
        validate_complete_governance(f.root.account_id(), &[f.authorize.clone(), authorization])
            .unwrap();
    assert_eq!(
        reduce(&f, &r, Some(&complete), &f.catalog).status(),
        &RelationshipRequestStatus::Rejected(
            RelationshipLaneRejectionReason::UnauthorizedDeviceGeneration
        )
    );
    let r = request(&f);
    let event = f.event(1, None, 1);
    let (frozen, _) = f.code_three_governance(&f.head(&event), 1);
    assert_eq!(
        reduce(&f, &r, Some(&frozen), &f.catalog).status(),
        &RelationshipRequestStatus::Rejected(RelationshipLaneRejectionReason::FreezeExcluded)
    );
}

#[test]
fn mailbox_request_document_round_trip_sync_and_event_accounting() {
    let f = Fixture::new();
    let r = request(&f);
    let descriptor = RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: r.sender,
        peer_account: r.recipient,
        generation: 1,
    };
    let record = RelationshipDocumentRecord::mailbox_request(&r).unwrap();
    let mut doc = RelationshipDocument::new(descriptor.clone()).unwrap();
    doc.apply_record(&record).unwrap();
    doc.apply_record(&record).unwrap();
    assert_eq!(doc.metrics().event_count, 1);
    assert_eq!(doc.metrics().event_bytes, record.value.as_slice().len());
    let saved = doc.save().unwrap();
    let mut loaded = RelationshipDocument::load(descriptor.clone(), &saved.bytes).unwrap();
    assert_eq!(loaded.records().unwrap(), vec![record.clone()]);
    let mut sibling = RelationshipDocument::new(descriptor).unwrap();
    let mut left = automerge::sync::State::new();
    let mut right = automerge::sync::State::new();
    for _ in 0..8 {
        let mut progressed = false;
        if let Some(message) = loaded.generate_sync_message(&mut left) {
            sibling.receive_sync_message(&mut right, message).unwrap();
            progressed = true;
        }
        if let Some(message) = sibling.generate_sync_message(&mut right) {
            loaded.receive_sync_message(&mut left, message).unwrap();
            progressed = true;
        }
        if !progressed {
            break;
        }
    }
    assert_eq!(sibling.records().unwrap(), vec![record]);
}

#[test]
fn mailbox_request_future_critical_record_is_retained_without_consent() {
    let f = Fixture::new();
    let mut r = request(&f);
    add_future_critical(&mut r);
    let record = RelationshipDocumentRecord::mailbox_request(&r).unwrap();
    let descriptor = RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: r.sender,
        peer_account: r.recipient,
        generation: 1,
    };
    let mut doc = RelationshipDocument::new(descriptor.clone()).unwrap();
    doc.apply_record(&record).unwrap();
    let saved = doc.save().unwrap();
    assert_eq!(
        RelationshipDocument::load(descriptor, &saved.bytes)
            .unwrap()
            .records()
            .unwrap(),
        vec![record]
    );
    assert!(matches!(
        reduce(&f, &r, Some(&f.governance), &f.catalog).status(),
        RelationshipRequestStatus::Unknown(_)
    ));
}

fn add_future_critical(request: &mut RequestPlain) {
    request.ext.unknown = postcard::from_bytes::<hub_core::codec::OpaqueExtensions>(&[3, 7, 1, 7])
        .unwrap()
        .unknown;
}

#[test]
fn mailbox_request_future_certificate_region_is_opaque_durable_evidence() {
    let f = Fixture::new();
    let mut r = request(&f);
    let mut certificate = r.mailbox().unwrap().certificate.decode().unwrap();
    certificate.ext = postcard::from_bytes(&[3, 3, 1, 7]).unwrap();
    r.ext.mailbox.as_mut().unwrap().certificate =
        CanonicalBytes::from_bytes_preserving_unknown(encode_canonical_body(&certificate).unwrap())
            .unwrap();
    let record = RelationshipDocumentRecord::mailbox_request(&r).unwrap();
    let descriptor = RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: r.sender,
        peer_account: r.recipient,
        generation: 1,
    };
    let mut doc = RelationshipDocument::new(descriptor.clone()).unwrap();
    doc.apply_record(&record).unwrap();
    let snapshot = doc.save().unwrap();
    assert_eq!(
        RelationshipDocument::load(descriptor, &snapshot.bytes)
            .unwrap()
            .records()
            .unwrap(),
        vec![record]
    );
    assert!(matches!(
        reduce(&f, &r, Some(&f.governance), &f.catalog).status(),
        RelationshipRequestStatus::Unknown(_)
    ));
}
