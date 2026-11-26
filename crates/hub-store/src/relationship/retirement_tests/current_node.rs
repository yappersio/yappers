//! Real signed request nodes exercise retirement without a request packet or synthetic lane.
use super::*;
use hub_core::{
    codec::CanonicalBytes,
    mailbox::{request::RequestPlain, ticket::DeviceCertificate},
};
#[path = "../../../../hub-core/tests/support/mailbox_request.rs"]
mod canonical;

pub(super) fn request(f: &Fixture, marker: u8) -> RequestPlain {
    let mut request = canonical::request(f.account(), f.peer, f.manifest_id);
    request.request_id = [marker; 16];
    let authorization = f.initial_sender_governance.as_slice().first().unwrap();
    request.ext.mailbox.as_mut().unwrap().certificate = CanonicalBytes::from_value(
        &f.root
            .sign_mailbox_device_certificate(DeviceCertificate {
                device_id: f.device.device_id(),
                device_generation: f.device.generation(),
                signing_key: f.device.signing_key().public_key().into_bytes(),
                encryption_key: f.device.encryption_key().public_key().into_bytes(),
                pending: false,
                authorization_id: authorization.unsigned.governance_op_id.into_bytes(),
                root_signature: hub_core::wire::Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            })
            .unwrap(),
    )
    .unwrap();
    let mut ticket = request.mailbox().unwrap().reply_ticket.decode().unwrap();
    ticket.issuer_device = f.device.device_id();
    ticket.issuer_generation = f.device.generation();
    request.ext.mailbox.as_mut().unwrap().reply_ticket = CanonicalBytes::from_value(
        &f.device
            .sign_mailbox_ticket(f.account(), f.peer, ticket)
            .unwrap(),
    )
    .unwrap();
    f.device.sign_mailbox_request(request).unwrap()
}
pub(super) fn publish(
    store: &Store,
    f: &Fixture,
    request: &RequestPlain,
    refresh: bool,
) -> hub_viewbase::RelationshipRequestReduction {
    let node = hub_viewbase::reduce_relationship_request(hub_viewbase::RelationshipRequestInput {
        owner: f.peer,
        peer: f.account(),
        request,
        governance: Some(&f.governance),
        manifests: &f.catalog,
        freeze_openings: std::sync::Arc::from([]),
    });
    assert!(node.accepted().is_some());
    let write = crate::durable_write(&store.database()).unwrap();
    crate::relationship::request_nodes::publish_in_write(&write, f.peer, request).unwrap();
    crate::relationship::retirement::record_inbound_in_write(
        &write,
        f.peer,
        f.account(),
        FriendRequestId::from_bytes(request.request_id),
        hub_core::relationship_publication::derive_relationship_mailbox_request_id(request)
            .unwrap(),
        refresh,
        crate::relationship::request_nodes::request_source(request),
    )
    .unwrap();
    write.commit().unwrap();
    node
}
