//! Canonical signed R fixture for live protocol framing, with no packet/receipt binding.
use super::*;
use hub_core::{codec::CanonicalBytes, mailbox::ticket::DeviceCertificate, wire::Ed25519Signature};
#[path = "../../../hub-core/tests/support/mailbox_request.rs"]
mod canonical;

pub(super) fn body(sender: &AccountFixture, receiver: &AccountFixture) -> FriendRequestBody {
    let manifest = sender.proof.manifest.decode().unwrap();
    let mut request = canonical::request(
        sender.root.account_id(),
        receiver.root.account_id(),
        manifest.manifest_id,
    );
    let certificate = sender
        .root
        .sign_mailbox_device_certificate(DeviceCertificate {
            device_id: sender.device.device_id(),
            device_generation: sender.device.generation(),
            signing_key: sender.device.signing_key().public_key().into_bytes(),
            encryption_key: sender.device.encryption_key().public_key().into_bytes(),
            pending: false,
            authorization_id: sender
                .proof
                .governance_operations
                .as_slice()
                .first()
                .unwrap()
                .unsigned
                .governance_op_id
                .into_bytes(),
            root_signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        })
        .unwrap();
    request.ext.mailbox.as_mut().unwrap().certificate =
        CanonicalBytes::from_value(&certificate).unwrap();
    let mut ticket = request.mailbox().unwrap().reply_ticket.decode().unwrap();
    ticket.issuer_device = sender.device.device_id();
    ticket.issuer_generation = sender.device.generation();
    request.ext.mailbox.as_mut().unwrap().reply_ticket = CanonicalBytes::from_value(
        &sender
            .device
            .sign_mailbox_ticket(request.sender, request.recipient, ticket)
            .unwrap(),
    )
    .unwrap();
    request = sender.device.sign_mailbox_request(request).unwrap();
    FriendRequestBody {
        request: CanonicalBytes::from_value(&request).unwrap(),
        ext: Default::default(),
    }
}
