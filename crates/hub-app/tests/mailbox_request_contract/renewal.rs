//! A stranger's renewals restart the recipient's pending pair at the latest request on every
//! device: siblings converge on it through real DeviceSync, an older request a sibling still
//! holds or a stale one arriving late never comes back, and acceptance keeps exactly the latest.
#![deny(missing_docs, warnings)]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use hub_core::{
    codec::{CanonicalBytes, decode_canonical_body_preserving_unknown},
    document::RelationshipDocumentIdBody,
    friend::FriendRequestBody,
    ids::AccountId,
    mailbox::request::RequestPlain,
    relationship_publication::RelationshipDocumentRecordKind,
    wire::WireVersion,
};
use hub_crypto::VaultPassword;
use hub_net::EndpointMode;
use hub_store::MIN_RENEWAL_INTERVAL_MS as INTERVAL;

fn renew(alice: &Account, original: &FriendRequestBody, marker: u8, at: u64) -> FriendRequestBody {
    let mut body = original.clone();
    let mut request = body.request.decode().unwrap();
    request.request_id = [marker; 16];
    request.created_at = at;
    body.request =
        CanonicalBytes::from_value(&alice.device.sign_mailbox_request(request).unwrap()).unwrap();
    body
}

/// The request ids, lane event count and heads of `owner`'s document with `peer`.
fn pair(
    app: &hub_app::HubApp,
    owner: AccountId,
    peer: AccountId,
) -> (Vec<u8>, usize, Vec<[u8; 32]>) {
    let descriptor = hub_store::RelationshipDocumentDescriptor::new(RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: owner,
        peer_account: peer,
        generation: 1,
    })
    .unwrap();
    let snapshot = app
        .store()
        .documents()
        .get_relationship(&descriptor)
        .unwrap()
        .unwrap();
    let records = hub_viewbase::RelationshipDocument::load(descriptor.id_body, &snapshot.bytes)
        .unwrap()
        .records()
        .unwrap();
    let requests = records
        .iter()
        .filter(|record| record.record_kind == RelationshipDocumentRecordKind::MAILBOX_REQUEST)
        .map(|record| {
            decode_canonical_body_preserving_unknown::<RequestPlain>(record.value.as_slice())
                .unwrap()
                .0
                .request_id[0]
        })
        .collect();
    (requests, records.len(), snapshot.heads)
}

async fn admit(
    app: &Arc<hub_app::HubApp>,
    device: &hub_crypto::DeviceKeyBundle,
    sender: &Account,
    body: &FriendRequestBody,
    at: u64,
) {
    admission::admit(Arc::clone(app), device, body, &sender.operations, at + 10)
        .await
        .unwrap();
}

async fn bind(sibling: &hub_app::HubApp) -> hub_app::LocalDeviceNode {
    sibling
        .unlock_local_device_platform_user()
        .await
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap()
}

/// One real DeviceSync session from the owner device to the sibling, on a fresh sibling node.
async fn sync(
    owner: &Account,
    sibling: &Arc<hub_app::HubApp>,
    device: &Arc<hub_crypto::DeviceKeyBundle>,
    peer: AccountId,
    password: &VaultPassword,
) {
    let node = bind(sibling).await;
    siblings::sync_relationship(owner, sibling, device, &node, peer, password).await;
    node.shutdown().await;
}

#[tokio::test]
async fn renewals_restart_the_pending_pair_on_every_sibling_and_accept_keeps_the_latest() {
    tokio::time::timeout(std::time::Duration::from_secs(120), async {
        let alice = Account::new(ALICE, 241);
        let bob = Account::new(BOB, 251);
        alice.knows(&bob);
        bob.knows(&alice);
        let base = hub_core::time::unix_now_ms_saturating() - 3 * 60 * 60 * 1000;
        let original = mailbox_request(&alice, &bob, "Alice", base, 1).request;
        admit(&bob.app, &bob.device, &alice, &original, base).await;
        let password = VaultPassword::new("current-first-contact-fixture");
        let (_directory, sibling, device) = paired::join(&bob.app, &password).await;
        assert_eq!(pair(&sibling, bob.id, alice.id).0, vec![1]);

        // Two paced renewals replace the pending request; an early and a stale one are dropped.
        for (marker, at) in [
            (2, base + INTERVAL),
            (3, base + 2 * INTERVAL),
            (4, base + 2 * INTERVAL + 60_000),
            (5, base + 60_000),
        ] {
            let body = renew(&alice, &original, marker, at);
            admit(&bob.app, &bob.device, &alice, &body, at).await;
        }
        let renewed = pair(&bob.app, bob.id, alice.id);
        assert_eq!(renewed.0, vec![3]);
        assert_eq!(renewed.1, 1, "the pending pair holds one record");
        assert_eq!(
            pair(&sibling, bob.id, alice.id).0,
            vec![1],
            "the sibling is stale"
        );

        // The sibling's older request arrives late and is ignored; the sibling converges.
        sync(&bob, &sibling, &device, alice.id, &password).await;
        assert_eq!(pair(&bob.app, bob.id, alice.id), renewed);
        assert_eq!(pair(&sibling, bob.id, alice.id), renewed);

        // A renewal the sibling admits on its own wins on both devices.
        let latest = base + 3 * INTERVAL;
        let body = renew(&alice, &original, 6, latest);
        admit(&sibling, &device, &alice, &body, latest).await;
        sync(&bob, &sibling, &device, alice.id, &password).await;
        let converged = pair(&sibling, bob.id, alice.id);
        assert_eq!(converged.0, vec![6]);
        assert_eq!(pair(&bob.app, bob.id, alice.id), converged);

        // Acceptance after several renewals keeps exactly the latest request.
        let current =
            hub_viewbase::ValidatedMailboxAuthority::validate(alice.id, alice.operations.clone())
                .unwrap();
        let prepared = sibling
            .store()
            .mailbox()
            .prepare_control_authority(bob.id, current)
            .unwrap();
        sibling
            .store()
            .mailbox()
            .install_control_authority(prepared)
            .unwrap();
        let node = bind(&sibling).await;
        let now = hub_core::time::unix_now_ms_saturating();
        let card = node.prepare_local_hub_card(&sibling, now).unwrap();
        node.shutdown().await;
        sibling
            .friend_authoring()
            .accept(
                device.as_ref(),
                sibling.current_manifest_authority(bob.id).unwrap(),
                card.card(),
                alice.id,
                hub_core::ids::FriendRequestId::from_bytes([6; 16]),
                now,
                &mut Entropy(233),
            )
            .unwrap();
        let accepted = pair(&sibling, bob.id, alice.id);
        assert_eq!(accepted.0, vec![6]);
        assert_eq!(accepted.1, 2, "the latest request and its acceptance");
        sync(&bob, &sibling, &device, alice.id, &password).await;
        assert_eq!(bob.state(alice.id), Some(ContactState::ACCEPTED));
        assert_eq!(pair(&bob.app, bob.id, alice.id), accepted);
    })
    .await
    .expect("renewal restarts stay bounded");
}
