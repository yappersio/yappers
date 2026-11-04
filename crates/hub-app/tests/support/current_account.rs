//! Shared account credentials use one control fixture in each test crate.
#[path = "../../src/friend_test_support/account.rs"]
mod account;
#[path = "../../src/friend_test_support/setup.rs"]
pub(super) mod setup;
pub(crate) use account::Account;

/// Exercises the production mailbox request freezer without claiming a network publication.
#[allow(
    dead_code,
    reason = "shared fixture used by mailbox-specific integration targets"
)]
pub(crate) fn mailbox_request(
    sender: &Account,
    recipient: &Account,
    name: &str,
    now: u64,
    marker: u8,
) -> hub_app::AuthoredFriendRequest {
    sender.app.rebuild_account_view(sender.id).unwrap();
    let authored = hub_app::mailbox::requests::author_request(
        sender.app.store(),
        &sender.device,
        hub_app::mailbox::requests::RequestAuthorInput {
            direct_card: None,
            account: sender.id,
            draft: hub_app::mailbox::tickets::RequestDraft {
                request_id: [marker; 16],
                recipient: recipient.id,
                name,
                greeting: "",
                created_at: now,
            },
            work: None,
            growth: None,
            now_ms: now,
        },
        |_| Some(hub_store::mailbox::test_support::owner_service().public_key()),
        &mut hub_store::mailbox::test_support::Entropy(marker.wrapping_add(1)),
    )
    .unwrap();
    hub_app::AuthoredFriendRequest {
        request_id: hub_core::ids::FriendRequestId::from_bytes([marker; 16]),
        request: authored.body,
        node: authored.node,
        intent: authored.intent,
        checkpoint: sender.app.rebuild_account_view(sender.id).unwrap(),
    }
}
