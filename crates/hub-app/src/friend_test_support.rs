//! Product friendship admission fixtures use real signed R and repository gates.
//! No helper creates a request receipt, received ticket or contact acceptance.
#![allow(clippy::unwrap_used)]
use crate::HubApp;
use hub_core::{friend::FriendRequestBody, governance::GovernanceEnvelope};
use hub_crypto::DeviceKeyBundle;
use hub_store::mailbox::{requests::IncomingRequestCommit, test_support::owner_service};
use hub_viewbase::ValidatedMailboxAuthority;
#[cfg(test)]
pub(crate) mod account;
mod setup;
pub use setup::{
    advance_epoch, configure, install_local, install_peer, install_peer_authority,
    install_peer_card,
};

/// Installs real owner controls using a fresh fixture account's OS-protected root and device.
#[cfg(windows)]
pub fn install_windows(app: &HubApp) {
    let root = app.unlock_local_root_windows().unwrap();
    let mnemonic = hub_crypto::AccountMnemonic::import(&root.backup_words()).unwrap();
    let device = app.unlock_local_device_windows().unwrap();
    let authority = app
        .current_manifest_authority(device.identity().account_id())
        .unwrap();
    install_local(
        app,
        &mnemonic,
        device.signing_device(),
        authority.operations(),
    );
}

/// Copies only public signed discovery from an already configured fixture peer.
/// This grants no friendship and requires that peer's actual current control image.
pub fn know_peer(app: &HubApp, peer: &HubApp) {
    use hub_core::codec::CanonicalBytes;
    let local = app.store().local_identity().unwrap().unwrap().account_id();
    let account = peer.store().local_identity().unwrap().unwrap().account_id();
    let authority = peer.current_manifest_authority(account).unwrap();
    setup::install_peer_authority(app, account, authority.operations());
    let card = match peer.store().hub_cards().local_route_card(account) {
        Ok(card) => card,
        Err(hub_store::HubCardStoreError::AuthorityMismatch) => None,
        Err(error) => panic!("read current fixture card: {error}"),
    };
    if let Some(card) = card
        && card.unsigned.manifest_id == authority.manifest().manifest_id
    {
        setup::install_peer_card(app, &card, authority.operations());
    }
    let catalog = peer.mailbox_catalog().unwrap();
    let discovery =
        crate::mailbox::codes::own_discovery(peer.store(), account, "Test peer", |store| {
            catalog.pin(store).map(|pin| pin.service_key())
        })
        .unwrap();
    app.store()
        .mailbox()
        .cache_request_discovery(
            local,
            &CanonicalBytes::from_value(&discovery).unwrap(),
            |_| Some(owner_service().public_key()),
        )
        .unwrap();
}

/// Confirms actual current publication candidates as the fixture's scripted services.
/// It does not mark any contact copy, receipt or friendship as delivered.
#[cfg(test)]
pub fn publish_own_authority(
    store: &hub_store::Store,
    device: &DeviceKeyBundle,
    card: &hub_core::hub_card::HubCard,
    now_ms: u64,
) {
    let publications =
        crate::mailbox::authority::current::prepare_for_test(store, device, card, now_ms).unwrap();
    for publication in &publications {
        if publication.published() {
            continue;
        }
        let count = publication.head().decode().unwrap().page_count;
        for index in 0..count {
            store
                .mailbox()
                .record_publication_result(publication, index, index + 1 == count)
                .unwrap();
        }
    }
    store
        .mailbox()
        .select_authority_publications(
            card.unsigned.account_id,
            &publications.iter().collect::<Vec<_>>(),
        )
        .unwrap();
}

/// Confirms both components needed for a shareable invite through scripted service results.
#[cfg(test)]
pub fn publish_own_discovery(
    store: &hub_store::Store,
    device: &DeviceKeyBundle,
    card: &hub_core::hub_card::HubCard,
    now_ms: u64,
) {
    publish_own_authority(store, device, card, now_ms);
    let image = store
        .mailbox()
        .current_control_image(card.unsigned.account_id)
        .unwrap()
        .unwrap();
    for exact in image
        .row()
        .own_authority
        .decode()
        .unwrap()
        .routes
        .as_slice()
    {
        let service = exact.decode().unwrap().store.decode().unwrap().store_id;
        crate::mailbox::authority::current::confirm_policy_for_test(
            store,
            device,
            card.unsigned.account_id,
            service,
            now_ms,
        )
        .unwrap();
    }
}

/// Stages R, verifies its complete sender authority and publishes its node through real gates.
/// Fixture time is explicit. No receipt, received ticket or acceptance is fabricated.
/// An already retained semantic event returns None without claiming a new admission.
pub fn admit_request(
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
            hub_store::mailbox::requests::LiveRequestStage::Duplicate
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
    let (view, receipt) = app.friend_view(local, crate::SettleWait::Wait).unwrap();
    let _slot = app.reserve_friend_action(local, request.sender).unwrap();
    let prepared = repo
        .prepare_incoming_request(&event, &receipt, &view, now_ms, |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    let outcome = repo.commit_incoming_request(prepared).unwrap();
    app.account_view_after_write(local).unwrap();
    Some(outcome)
}
