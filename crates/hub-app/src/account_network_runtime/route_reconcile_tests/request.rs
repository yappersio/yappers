//! Signed requested-node fixtures exercise current pair reduction outside the measured route work.
use super::*;
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::CanonicalBytes,
    mailbox::{
        request::{RequestPlain, RequestPlainExtensions},
        ticket::{ContactTicket, StoreTicket},
    },
    wire::Ed25519Signature,
};
use hub_crypto::mailbox::MailboxSecret;
use hub_store::mailbox::test_support::{certificate, owner_publication_image_for};

pub(super) fn signed(peer: &Peer, recipient: AccountId, id: FriendRequestId) -> RequestPlain {
    let certificate = certificate(
        &peer.root,
        &peer.device,
        peer.proof.governance_operations.as_slice()[0]
            .unsigned
            .governance_op_id
            .into_bytes(),
    );
    let image = owner_publication_image_for(&peer.mnemonic, &peer.root, &certificate, 1, 1, 1);
    let mrs = MailboxSecret::from_bytes(image.mrs.into());
    let stores = image
        .rosters
        .as_slice()
        .iter()
        .map(|exact| {
            let roster = exact.decode().unwrap();
            let write = mrs.grant_write_key(roster.store_id, recipient, 1).unwrap();
            CanonicalBytes::from_value(&StoreTicket {
                store_id: roster.store_id,
                grant_id: mrs
                    .grant_id(roster.store_id, roster.allocation, recipient)
                    .unwrap(),
                grant_revision: 1,
                write_seed: *write.export_seed(),
                outer_key: mrs
                    .outer_key(roster.store_id, 1)
                    .unwrap()
                    .public_key()
                    .into_bytes(),
                epoch: 1,
                copy_key: *mrs.copy_key(roster.store_id, recipient).unwrap(),
                retention_seconds: u32::from(roster.plan.decode().unwrap().retention_days) * 86400,
                ext: Default::default(),
            })
            .unwrap()
        })
        .collect();
    let ticket = peer
        .device
        .sign_mailbox_ticket(
            peer.root.account_id(),
            recipient,
            ContactTicket {
                stores: BoundedVec::new(stores).unwrap(),
                issuer_device: peer.device.device_id(),
                issuer_generation: peer.device.generation(),
                signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            },
        )
        .unwrap();
    let mut locator = image.own_authority.decode().unwrap();
    locator.manifest_id = [0; 32];
    locator.revision = 0;
    locator.plaintext_hash = [0; 32];
    let request = peer
        .device
        .sign_mailbox_request(RequestPlain {
            request_id: id.into_bytes(),
            sender: peer.root.account_id(),
            recipient,
            name: BoundedBytes::new(b"Peer".to_vec()).unwrap(),
            greeting: BoundedBytes::new(Vec::new()).unwrap(),
            created_at: 1000,
            signature: Ed25519Signature::from_bytes([0; 64]),
            ext: RequestPlainExtensions {
                mailbox: Some(hub_core::mailbox::request::RequestMailbox {
                    certificate: CanonicalBytes::from_value(&certificate).unwrap(),
                    reply_ticket: CanonicalBytes::from_value(&ticket).unwrap(),
                    sender_bootstrap: image.root_bootstrap,
                    authority: CanonicalBytes::from_value(&locator).unwrap(),
                    ext: Default::default(),
                }),
                author_manifest_id: Some(peer.manifest.manifest_id.into_bytes()),
                ..Default::default()
            },
        })
        .unwrap();
    let reduced =
        hub_viewbase::reduce_relationship_request(hub_viewbase::RelationshipRequestInput {
            owner: recipient,
            peer: peer.root.account_id(),
            request: &request,
            governance: Some(&peer.governance),
            manifests: &peer.catalog,
            freeze_openings: Arc::from([]),
            quarantine: Default::default(),
        });
    assert!(matches!(
        reduced.status(),
        hub_viewbase::RelationshipRequestStatus::Accepted
    ));
    request
}
