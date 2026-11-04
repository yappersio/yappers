//! First admission may insert a historical anchor before the final governance CAS is captured.
use super::*;
use crate::mailbox::test_support::{Entropy, authorize, certificate};
#[test]
fn a_new_historical_anchor_does_not_invalidate_the_governance_commit_prepared_with_it() {
    let (f, _, mut request) = super::super::super::tests::fixture();
    let author = hub_crypto::DeviceKeyBundle::generate(1, &mut Entropy(243)).unwrap();
    let other = hub_crypto::DeviceKeyBundle::generate(1, &mut Entropy(244)).unwrap();
    let mut operations = f.peer.authority.operations().to_vec();
    let authorization = authorize(
        &f.peer.root,
        &author,
        hub_core::ids::IrohEndpointId::from_bytes([243; 32]),
        f.peer.authority.governance_heads().to_vec(),
        1,
    );
    operations.push(authorization.clone());
    operations.push(authorize(
        &f.peer.root,
        &other,
        hub_core::ids::IrohEndpointId::from_bytes([244; 32]),
        vec![authorization.unsigned.governance_op_id],
        2,
    ));
    let certificate = certificate(
        &f.peer.root,
        &author,
        authorization.unsigned.governance_op_id.into_bytes(),
    );
    request.ext.mailbox.as_mut().unwrap().certificate =
        CanonicalBytes::from_value(&certificate).unwrap();
    let complete = validate_complete_governance(f.peer.account(), &operations).unwrap();
    let anchor = hub_viewbase::request_anchor::RequestAnchorSearch::new(
        &operations,
        &complete,
        &certificate,
    )
    .unwrap()
    .canonical(&operations)
    .unwrap()
    .manifest_id;
    assert!(
        f.store
            .manifests()
            .get_trusted(f.peer.account(), anchor)
            .unwrap()
            .is_none()
    );
    request.ext.author_manifest_id = Some(anchor.into_bytes());
    let mut ticket = request.mailbox().unwrap().reply_ticket.decode().unwrap();
    ticket.issuer_device = author.device_id();
    ticket.issuer_generation = author.generation();
    request.ext.mailbox.as_mut().unwrap().reply_ticket = CanonicalBytes::from_value(
        &author
            .sign_mailbox_ticket(request.sender, request.recipient, ticket)
            .unwrap(),
    )
    .unwrap();
    request = author.sign_mailbox_request(request).unwrap();
    let repo = f.store.mailbox();
    let raw = repo
        .prepare_live_request(f.local.account(), &f.local.device, &request, 1100)
        .unwrap();
    repo.stage_live_request(raw, true).unwrap();
    let event = repo
        .live_request_events(f.local.account(), None, 64)
        .unwrap()
        .events
        .remove(0);
    let authority =
        hub_viewbase::ValidatedMailboxAuthority::validate(f.peer.account(), operations).unwrap();
    let verified = repo
        .prepare_live_control(&event, authority, 1100, |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    repo.commit_live_control(verified).unwrap();
    let event = repo
        .control_events(f.local.account(), None, 64)
        .unwrap()
        .events
        .remove(0);
    let (checkpoint, receipt) = projection(&f);
    let prepared = repo
        .prepare_incoming_request(&event, &receipt, &checkpoint, 1200, |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    assert!(
        f.store
            .manifests()
            .get_trusted(f.peer.account(), anchor)
            .unwrap()
            .is_some()
    );
    assert!(matches!(
        repo.commit_incoming_request(prepared).unwrap(),
        IncomingRequestCommit::Published(_)
    ));
    let node = hub_core::relationship_publication::derive_relationship_mailbox_request_id(&request)
        .unwrap();
    assert!(
        f.store
            .relationships()
            .requested_node(f.local.account(), f.peer.account(), node)
            .unwrap()
            .is_some()
    );
}
