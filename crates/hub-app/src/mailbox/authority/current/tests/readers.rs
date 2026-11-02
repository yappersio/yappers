//! Independent readers acquire real store replies and keep their grow-only authority union.
use super::*;
use crate::mailbox::acquisition::{
    AcquisitionCoordinator, AcquisitionFamily, AcquisitionMode, AcquisitionRequest,
    AcquisitionState, PinnedRecordSource,
};

pub(super) async fn acquire(
    reader: &HubApp,
    node: &LocalDeviceNode,
    subject: hub_core::ids::AccountId,
    mut locator: AuthorityLocator,
) -> hub_viewbase::ValidatedMailboxAuthority {
    locator.manifest_id = [0; 32];
    locator.plaintext_hash = [0; 32];
    locator.revision = 0;
    locator.routes = hub_core::bounded::BoundedVec::new(
        locator
            .routes
            .as_slice()
            .iter()
            .map(|route| {
                let mut route = route.decode().unwrap();
                route.record_id = [0; 32];
                CanonicalBytes::from_value(&route).unwrap()
            })
            .collect(),
    )
    .unwrap();
    let route = locator.routes.as_slice()[0].decode().unwrap();
    let introduction = route.store.decode().unwrap();
    let account = node.identity().account_id();
    let resources = reader.mailbox_resources.get(account).unwrap();
    let catalog = reader.mailbox_catalog().unwrap();
    let connections = AccountMailboxConnections::with_account_resources(
        account,
        reader.shared_store(),
        node.shared_signing_device(),
        Arc::clone(&catalog),
        &resources,
        false,
    );
    let now = hub_core::time::unix_now_ms_saturating();
    let mut opportunity = resources.fetch.begin().unwrap();
    let connection = connections
        .connect_configured_slot(
            opportunity.deadline(),
            &mut opportunity,
            node.endpoint(),
            introduction.store_id,
            None,
            now,
            &mut OsEntropy,
        )
        .await
        .unwrap();
    let pin = catalog.pin(introduction.store_id).unwrap().service_key();
    let source =
        PinnedRecordSource::authority(connection.reader().session().clone(), route, pin, now)
            .unwrap();
    let mut attempt = [0; 16];
    OsEntropy.fill(&mut attempt).unwrap();
    let turn = AcquisitionCoordinator::new()
        .opportunity(
            reader.shared_store(),
            AcquisitionRequest {
                account,
                peer: subject,
                attempt,
                resume: None,
                family: AcquisitionFamily::LatestAuthority(locator.clone()),
                mode: AcquisitionMode::ExplicitRetry(attempt),
            },
            &[source],
            now,
            &mut OsEntropy,
        )
        .await
        .unwrap();
    assert!(matches!(turn.state, AcquisitionState::Latest(_)));
    let authority = crate::mailbox::authority::install_latest_staged(
        reader.store(),
        account,
        turn.job,
        &locator,
        |store| catalog.pin(store).map(|pin| pin.service_key()),
    )
    .unwrap();
    reader
        .store()
        .mailbox()
        .finish_acquisition_retry(account, subject, attempt)
        .unwrap();
    authority
}
