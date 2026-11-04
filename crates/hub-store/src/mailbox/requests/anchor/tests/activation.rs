//! Pending certificates and extra genuine activation proofs remain bounded admission evidence.
#![allow(clippy::panic)]
use super::*;
use hub_core::{
    governance::{DeviceActivatedPayload, GovernanceRefs, derive_governance_op_id},
    wire::{GovernanceActionKind, WireVersion},
};
fn activation(
    author: &DeviceKeyBundle,
    authorization: &GovernanceEnvelope,
    marker: u8,
) -> GovernanceEnvelope {
    let mut unsigned = authorization.unsigned.clone();
    unsigned.id_body.action_kind = GovernanceActionKind::DEVICE_ACTIVATED;
    unsigned.id_body.action_schema_version = 1;
    unsigned.id_body.logical_height += 1;
    unsigned.id_body.parents =
        GovernanceRefs::new(vec![authorization.unsigned.governance_op_id]).unwrap();
    unsigned.id_body.action_payload = hub_core::governance::GovernanceActionPayload::new(
        encode_canonical_body(&DeviceActivatedPayload {
            version: WireVersion::new(),
            account_id: authorization.unsigned.id_body.account_id,
            device_id: author.device_id(),
            device_generation: author.generation(),
            authorization_op_id: authorization.unsigned.governance_op_id,
            bootstrap_hash: hub_core::pairing_bootstrap::PairingBootstrapHash::from_bytes(
                [marker; 32],
            ),
            ext: Default::default(),
        })
        .unwrap(),
    )
    .unwrap();
    unsigned.governance_op_id = derive_governance_op_id(&unsigned.id_body).unwrap();
    author.sign_mailbox_activation(unsigned).unwrap()
}
#[test]
fn pending_certification_waits_for_activation_and_four_lower_proofs_never_reject_the_request() {
    let (f, _, mut request) = super::super::super::tests::fixture();
    let author = DeviceKeyBundle::generate(1, &mut Entropy(221)).unwrap();
    let mut pending = authorize(
        &f.peer.root,
        &author,
        hub_core::ids::IrohEndpointId::from_bytes([222; 32]),
        f.peer.authority.governance_heads().to_vec(),
        1,
    )
    .unsigned;
    pending.id_body.action_schema_version = 2;
    pending.governance_op_id = derive_governance_op_id(&pending.id_body).unwrap();
    let pending = f.peer.root.sign_mailbox_governance(pending).unwrap();
    let mut certificate = crate::mailbox::test_support::certificate(
        &f.peer.root,
        &author,
        pending.unsigned.governance_op_id.into_bytes(),
    );
    certificate.pending = true;
    let certificate = f
        .peer
        .root
        .sign_mailbox_device_certificate(certificate)
        .unwrap();
    request.ext.mailbox.as_mut().unwrap().certificate =
        CanonicalBytes::from_value(&certificate).unwrap();
    let mut ticket = request.mailbox().unwrap().reply_ticket.decode().unwrap();
    ticket.issuer_device = author.device_id();
    ticket.issuer_generation = author.generation();
    request.ext.mailbox.as_mut().unwrap().reply_ticket = CanonicalBytes::from_value(
        &author
            .sign_mailbox_ticket(request.sender, request.recipient, ticket)
            .unwrap(),
    )
    .unwrap();
    let mut proofs = (1..=6)
        .map(|marker| activation(&author, &pending, marker))
        .collect::<Vec<_>>();
    proofs.sort_by_key(|op| op.unsigned.governance_op_id);
    let mut sender = f.peer.authority.operations().to_vec();
    sender.push(pending.clone());
    let (current, mut catalog) = latest(request.sender, &sender);
    request.ext.author_manifest_id = Some([223; 32]);
    request = author.sign_mailbox_request(request).unwrap();
    assert!(matches!(
        f.store
            .mailbox()
            .resolve_request_anchor(&request, &sender, &current, &mut catalog)
            .unwrap(),
        RequestAnchorResolution::Buffered
    ));
    let before = DERIVATIONS.with(std::cell::Cell::get);
    for _ in 0..100 {
        assert!(matches!(
            f.store
                .mailbox()
                .resolve_request_anchor(&request, &sender, &current, &mut catalog)
                .unwrap(),
            RequestAnchorResolution::Buffered
        ));
    }
    assert_eq!(DERIVATIONS.with(std::cell::Cell::get), before);
    sender.extend([proofs[4].clone(), proofs[5].clone()]);
    let (current, _) = latest(request.sender, &sender);
    let mut sender_search = RequestAnchorSearch::new(&sender, &current, &certificate).unwrap();
    let anchor = sender_search.canonical(&sender).unwrap().manifest_id;
    request.ext.author_manifest_id = Some(anchor.into_bytes());
    request = author.sign_mailbox_request(request).unwrap();
    let id = hub_core::relationship_publication::derive_relationship_mailbox_request_id(&request)
        .unwrap();
    let mut receiver = sender.clone();
    receiver.push(proofs[3].clone());
    let (current, mut catalog) = latest(request.sender, &receiver);
    assert!(matches!(
        f.store
            .mailbox()
            .resolve_request_anchor(&request, &receiver, &current, &mut catalog)
            .unwrap(),
        RequestAnchorResolution::Ready
    ));
    let reduced = reduce_relationship_request(RelationshipRequestInput {
        owner: request.recipient,
        peer: request.sender,
        request: &request,
        governance: Some(&current),
        manifests: &catalog,
        quarantine: RelationshipLaneQuarantine::default(),
        freeze_openings: std::sync::Arc::from([]),
    });
    assert_eq!(reduced.status(), &RelationshipRequestStatus::Accepted);
    assert_eq!(reduced.accepted().unwrap().event_id, id);
    assert_eq!(
        reduced.accepted().unwrap().provenance.author_manifest_id,
        anchor
    );
    receiver.extend(proofs[..3].iter().cloned());
    let (current, mut catalog) = latest(request.sender, &receiver);
    let directory = tempfile::tempdir().unwrap();
    let uncached = crate::Store::open(Some(directory.path())).unwrap();
    assert!(matches!(
        uncached
            .mailbox()
            .resolve_request_anchor(&request, &receiver, &current, &mut catalog)
            .unwrap(),
        RequestAnchorResolution::Buffered
    ));
    assert!(catalog.manifest(anchor).is_none());
    assert!(
        uncached
            .manifests()
            .get_trusted(request.sender, anchor)
            .unwrap()
            .is_none()
    );
    let mut search = RequestAnchorSearch::new(&receiver, &current, &certificate).unwrap();
    assert!(matches!(
        search.matching(&receiver, anchor),
        Err(RequestAnchorError::MissingManifest)
    ));
    assert_eq!(search.work().reductions(), 4);
    assert!(
        search.work().steps() <= hub_viewbase::manifest_catalog::MAX_MANIFEST_GOVERNANCE_OPERATIONS
    );
}
