//! D1-06: correcting a fast clock preserves the ability to edit a visible DM.
//! Public current request, decision and packet authoring APIs; no sockets or services.
use hub_core::{friend::FriendDisplayName, wire::ContentType};
use hub_crypto::OsEntropy;
use std::sync::Arc;
#[path = "support/request_admission.rs"]
mod admission;
#[path = "support/current_account.rs"]
#[allow(
    dead_code,
    reason = "shared fixture also serves discovery and consent tests"
)]
mod current_account;
use current_account::Account;
const ALICE: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const BOB: &str = "legal winner thank year wave sausage worth useful legal winner thank yellow";

async fn accept_peer(local: &Account, peer: &Account, now: u64) {
    local.knows(peer);
    peer.knows(local);
    let requested = peer
        .app
        .friend_authoring()
        .request(
            peer.device.as_ref(),
            peer.app.current_manifest_authority(peer.id).unwrap(),
            &peer.card,
            &local.card,
            FriendDisplayName::new("Friend".to_owned()).unwrap(),
            now,
            &mut OsEntropy,
        )
        .unwrap();
    admission::admit(
        Arc::clone(&local.app),
        &local.device,
        &requested.request,
        &peer.operations,
        now,
    )
    .await
    .unwrap();
    local
        .app
        .friend_authoring()
        .accept(
            local.device.as_ref(),
            local.app.current_manifest_authority(local.id).unwrap(),
            &local.card,
            peer.id,
            requested.request_id,
            now + 1,
            &mut OsEntropy,
        )
        .unwrap();
}

#[tokio::test]
async fn a_visible_edit_can_be_replaced_after_correcting_a_fast_clock() {
    let local = Account::new(ALICE, 71);
    let peer = Account::new(BOB, 81);
    let now = hub_core::time::unix_now_ms().unwrap();
    accept_peer(&local, &peer, now).await;
    let account = local.id;
    let friend = peer.id;
    let original = local
        .app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&local.device),
            local.app.current_manifest_authority(account).unwrap(),
            friend,
            ContentType::new(hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned())
                .unwrap(),
            &hub_core::direct_message::DirectMessage::encode_text(
                "original",
                None,
                hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
            )
            .unwrap(),
            now + 2,
            &mut OsEntropy,
        )
        .unwrap();
    let target = original.envelope.delivery_id;
    let first = local
        .app
        .message_history()
        .edit_draft(&local.device, account, friend, target, "first edit")
        .unwrap();
    local
        .app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&local.device),
            local.app.current_manifest_authority(account).unwrap(),
            friend,
            first.content_type,
            &first.payload,
            now + 120_000,
            &mut OsEntropy,
        )
        .unwrap();
    assert_eq!(
        local
            .app
            .store()
            .message_archive()
            .edit(account, target)
            .unwrap()
            .unwrap()
            .edited_at_ms(),
        now + 120_000
    );
    // NTP or the user corrected the clock. This is a deliberate edit of the already-visible winner.
    let second = local
        .app
        .message_history()
        .edit_draft(&local.device, account, friend, target, "corrected edit")
        .unwrap();
    let result = local.app.friend_packet_authoring().enqueue(
        Arc::clone(&local.device),
        local.app.current_manifest_authority(account).unwrap(),
        friend,
        second.content_type,
        &second.payload,
        now + 1_000,
        &mut OsEntropy,
    );
    assert!(
        result.is_ok(),
        "a new local edit should follow its observed edit even after clock correction: {result:?}"
    );
}
