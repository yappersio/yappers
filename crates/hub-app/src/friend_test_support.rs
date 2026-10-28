//! Product friendship admission fixtures use real signed R and repository gates.
//! No helper creates a request receipt, received ticket or contact acceptance.
#![allow(clippy::unwrap_used)]
use crate::HubApp;
use hub_core::{friend::FriendRequestBody, governance::GovernanceEnvelope};
use hub_crypto::DeviceKeyBundle;
use hub_store::mailbox_next::{requests::IncomingRequestCommit, test_support::owner_service};
use hub_viewbase::ValidatedMailboxAuthority;
mod setup;
pub(crate) use setup::{advance_epoch, install_local, install_peer, install_peer_card};

/// Confirms actual current publication candidates as the fixture's scripted services.
/// It does not mark any contact copy, receipt or friendship as delivered.
pub(crate) fn publish_own_authority(
    app: &HubApp,
    device: &DeviceKeyBundle,
    card: &hub_core::hub_card::HubCard,
    now_ms: u64,
) {
    let publications = crate::mailbox_next::authority::current::prepare_for_test(
        app.store(),
        device,
        card,
        now_ms,
    )
    .unwrap();
    for publication in publications {
        let count = publication.head().decode().unwrap().page_count;
        for index in 0..count {
            app.store()
                .mailbox()
                .record_publication_result(&publication, index, index + 1 == count)
                .unwrap();
        }
    }
}

/// Stages R, verifies its complete sender authority and publishes its node through real gates.
/// Fixture time is explicit. No receipt, received ticket or acceptance is fabricated.
/// An already retained semantic event returns None without claiming a new admission.
pub(crate) fn admit_request(
    app: &HubApp,
    device: &DeviceKeyBundle,
    body: &FriendRequestBody,
    operations: &[GovernanceEnvelope],
    now_ms: u64,
) -> Option<IncomingRequestCommit> {
    let request = body.request.decode().unwrap();
    let local = app.store().local_identity().unwrap().unwrap().account_id();
    let repo = app.store().mailbox();
    let prepared = repo
        .prepare_live_request(local, device, &request, now_ms)
        .unwrap();
    let stage = repo.stage_live_request(prepared, true).unwrap();
    let node = hub_core::relationship_publication::derive_relationship_mailbox_request_id(&request)
        .unwrap();
    let Some(event) = repo.live_request_event(local, node).unwrap() else {
        assert_eq!(
            stage,
            hub_store::mailbox_next::requests::LiveRequestStage::Duplicate
        );
        return None;
    };
    let authority =
        ValidatedMailboxAuthority::validate(request.sender, operations.to_vec()).unwrap();
    let prepared = repo
        .prepare_live_control(&event, authority, now_ms, |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    repo.commit_live_control(prepared).unwrap();
    let _slot = app.reserve_friend_action(local, request.sender).unwrap();
    let (view, receipt) = app.friend_view(local, crate::SettleWait::Wait).unwrap();
    let prepared = repo
        .prepare_incoming_request(&event, &receipt, &view, now_ms, |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    let outcome = repo.commit_incoming_request(prepared).unwrap();
    app.account_view_after_write(local).unwrap();
    Some(outcome)
}
