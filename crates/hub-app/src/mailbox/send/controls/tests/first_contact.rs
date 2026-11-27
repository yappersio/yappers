//! Deterministic copy ordering through the real author, sender, service and inbox.
use super::*;
use hub_core::mailbox::{ids::CopyId, ticket::StoreTicket};
use hub_crypto::{EntropyError, EntropySource, mailbox::copy_id};

pub(super) struct DeliveryEntropy([u8; 16]);
impl EntropySource for DeliveryEntropy {
    fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
        if bytes.len() == self.0.len() {
            bytes.copy_from_slice(&self.0);
            Ok(())
        } else {
            OsEntropy.fill(bytes)
        }
    }
}
fn id(ticket: &StoreTicket, logical: &[u8; 16]) -> CopyId {
    copy_id(
        &ticket.copy_key,
        ticket.store_id,
        logical,
        0,
        InnerKind::PACKET.code(),
    )
    .unwrap()
}
fn select(ticket: &StoreTicket, matches: impl Fn(CopyId) -> bool) -> DeliveryEntropy {
    // Search only test identities, before authoring. No trial packet enters an outbox.
    (1_u128..=4096)
        .map(|n| n.to_be_bytes())
        .find(|logical| matches(id(ticket, logical)))
        .map(DeliveryEntropy)
        .expect("bounded deterministic fixture identity search")
}
pub(super) fn decision_entropy(request: &FriendRequestBody) -> DeliveryEntropy {
    let ticket = request
        .request
        .decode()
        .unwrap()
        .mailbox()
        .unwrap()
        .reply_ticket
        .decode()
        .unwrap()
        .stores
        .as_slice()[0]
        .decode()
        .unwrap();
    select(&ticket, |copy| (120..=136).contains(&copy.as_bytes()[0]))
}

pub(super) async fn send_both_orders(
    app: &Arc<HubApp>,
    node: &crate::LocalDeviceNode,
    decision: &hub_store::OutboxDelivery,
    destination: &hub_net::IrohEndpointAddr,
) {
    let account = node.identity().account_id();
    let peer = decision.envelope.to_account;
    let ticket = app
        .store()
        .mailbox()
        .load_ticket(account, peer)
        .unwrap()
        .unwrap()
        .stores()
        .unwrap()
        .remove(0);
    let decision_id = id(&ticket, decision.envelope.delivery_id.as_bytes());
    assert!((120..=136).contains(&decision_id.as_bytes()[0]));
    for before in [true, false] {
        // A DM's delivery id is bound to its author and id salt (1d7403b9e):
        // the salt, not the outbox's entropy, places the copy before or after
        // the decision's.
        let salt = (1_u128..=4096)
            .map(u128::to_be_bytes)
            .find(|salt| {
                let delivery = hub_core::direct_message::dm_delivery_id(account, salt);
                let copy = id(&ticket, delivery.as_bytes());
                copy != decision_id && (copy < decision_id) == before
            })
            .expect("bounded deterministic fixture salt search");
        let packet = app
            .friend_packet_authoring()
            .enqueue(
                node.shared_signing_device(),
                app.current_manifest_authority(account).unwrap(),
                peer,
                hub_core::wire::ContentType::new(
                    hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.into(),
                )
                .unwrap(),
                &hub_core::direct_message::DirectMessage::encode_text(
                    if before {
                        "before acceptance"
                    } else {
                        "after acceptance"
                    },
                    None,
                    salt,
                )
                .unwrap(),
                hub_core::time::unix_now_ms_saturating(),
                &mut OsEntropy,
            )
            .unwrap();
        assert_eq!(
            (id(&ticket, packet.envelope.delivery_id.as_bytes()) < decision_id),
            before
        );
    }
    let device = node.shared_signing_device();
    let mailbox =
        crate::DeliveryMailboxTarget::new(app, account, peer, Arc::clone(&device)).unwrap();
    let report = app
        .delivery_retry()
        .flush_route_after_recovery(
            node.endpoint(),
            crate::DeliveryRetryTarget {
                destination,
                mailbox: Some(&mailbox),
                local_device: &device,
                local_account: account,
                peer_account: peer,
            },
            hub_core::time::unix_now_ms_saturating(),
            16,
        )
        .await
        .unwrap();
    assert!(report.mailbox_acknowledged >= 2);
}
