//! A new genuine public-request copy still completes after the account's evidence pool was full.
use super::*;
pub(super) async fn request(
    alice: &Arc<HubApp>,
    a: &crate::LocalDeviceNode,
    bob: &Arc<HubApp>,
    b: &crate::LocalDeviceNode,
    control_rows: usize,
) {
    let sender = b.identity().account_id();
    let recipient = a.identity().account_id();
    let invite = alice
        .current_friend_invite(a.signing_device(), "Alice")
        .unwrap();
    crate::import_friend_invite_on_endpoint(bob, b.endpoint(), sender, &invite)
        .await
        .unwrap();
    let now = hub_core::time::unix_now_ms_saturating();
    let authored = bob
        .friend_authoring()
        .request(
            b.signing_device(),
            bob.current_manifest_authority(sender).unwrap(),
            bob.prepared_local_hub_card(now).unwrap().unwrap().card(),
            alice.prepared_local_hub_card(now).unwrap().unwrap().card(),
            FriendDisplayName::new("Bob".into()).unwrap(),
            now,
            &mut OsEntropy,
        )
        .unwrap();
    assert!(
        authored
            .checkpoint
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .any(|contact| contact.peer_account == recipient
                && contact.state == ContactState::ACCEPTED),
        "appending a resync request preserves the existing accepted projection"
    );
    let destination = authored.intent.destinations.as_slice()[0].decode().unwrap();
    let copy =
        hub_core::codec::CanonicalBytes::from_bytes(destination.copy.as_bytes().to_vec()).unwrap();
    assert!(
        alice
            .store()
            .mailbox()
            .try_stage_control(recipient, destination.store, &copy, now)
            .unwrap()
    );
    let inbox = MailboxInbox::new(Arc::clone(alice), recipient, a.shared_signing_device());
    let mut published = 0;
    // A new lower key waits for the existing bounded claim cursor to finish its sweep.
    for _ in 0..control_rows.div_ceil(64) + 2 {
        published += alice
            .complete_incoming_controls(a.endpoint(), recipient, a.shared_signing_device())
            .await
            .unwrap()
            .published;
        if alice
            .store()
            .relationships()
            .requested_node(recipient, sender, authored.node)
            .unwrap()
            .is_some()
        {
            break;
        }
        inbox.fetch(a.endpoint()).await.unwrap();
    }
    assert_eq!(
        published, 1,
        "fresh first-contact work resumes through the real foreground owner"
    );
    assert!(
        alice
            .store()
            .relationships()
            .requested_node(recipient, sender, authored.node)
            .unwrap()
            .is_some()
    );
}
