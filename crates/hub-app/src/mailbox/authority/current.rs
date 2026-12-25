//! Foreground publication uses exact locally frozen pages on current slot sessions.
//! Every trigger shares account admission; partial progress never claims custody.
use super::AuthorityError;
use crate::mailbox::{
    connections::AccountMailboxConnections,
    fetch::{FetchError, FetchOpportunity},
    resources::{AccountResources, store_turn_deadline},
};
use hub_core::hub_card::HubCard;
use hub_crypto::{DeviceKeyBundle, EntropySource, OsEntropy};
use hub_net::{IrohEndpoint, mailbox_catalog::MailboxCatalog};
use hub_store::{
    DeviceRouteInstallOutcome, Store,
    mailbox::{MailboxError, restore::DurablePublication},
};
use std::sync::Arc;
use tokio::time::timeout_at;
mod candidate;
mod materialize;
mod park;
mod policy;
#[cfg(test)]
pub(crate) use policy::confirm_policy_for_test;
mod reconcile;
mod recovery;
mod routes;
mod source;
mod support;
mod types;
mod union;
mod upload;
pub(crate) use materialize::pages::build as governance_pages;
pub use types::AuthorityPublishError;
pub(crate) use types::{AuthorityPublishReport, PublicationStop};
use upload::turn;

/// Exposes the real local preparation step to product transport fixtures.
/// Tests still record each exact page result; preparation alone proves no publication.
#[cfg(test)]
pub(crate) fn prepare_for_test(
    store: &Store,
    device: &DeviceKeyBundle,
    card: &HubCard,
    now_ms: u64,
) -> Result<Vec<DurablePublication>, AuthorityPublishError> {
    materialize::prepare(store, device, card, now_ms)
}

/// Whether an admitted sibling route is new enough to wake the account sync: the same card
/// read again changes nothing, so it must not wake a pull.
fn route_install_is_new(outcome: DeviceRouteInstallOutcome) -> bool {
    matches!(
        outcome,
        DeviceRouteInstallOutcome::Inserted | DeviceRouteInstallOutcome::Updated
    )
}

/// Admits the signed device route of a sibling whose card the mailbox authority record carries.
/// The card and route are verified again against this device's current complete authority; a
/// stale or foreign card is ignored.
fn adopt_sibling_routes(
    app: &crate::HubApp,
    account: hub_core::ids::AccountId,
    device: &DeviceKeyBundle,
    routes: &[reconcile::Route],
    now_ms: u64,
) -> bool {
    let Ok(authority) = app.current_manifest_authority(account) else {
        return false;
    };
    let Ok(authority) = authority.governance().authority_snapshot() else {
        return false;
    };
    let mut admitted = false;
    for remote in routes.iter().filter_map(|route| route.current.as_ref()) {
        let Some(snapshot) = remote.snapshot.as_ref() else {
            continue;
        };
        let Ok(card) =
            hub_core::codec::decode_canonical_body::<HubCard>(snapshot.start().card.as_slice())
        else {
            continue;
        };
        if card.unsigned.account_id != account
            || (card.unsigned.signer_device_id == device.device_id()
                && card.unsigned.signer_device_generation == device.generation())
        {
            continue;
        }
        let Some(route) = card.unsigned.route.as_ref() else {
            continue;
        };
        match app.store().device_routes().admit(&authority, route, now_ms) {
            Ok(outcome) => admitted |= route_install_is_new(outcome),
            Err(error) => {
                tracing::debug!(
                    ?error,
                    "mailbox authority: a sibling route was not admitted"
                );
            }
        }
    }
    admitted
}

/// Publishes a current manifest snapshot, preserving exact prefix/page bytes on retries.
/// Call only from foreground/setup or the existing bounded publication worker.
pub(crate) async fn publish(
    app: &crate::HubApp,
    catalog: Arc<MailboxCatalog>,
    resources: Arc<AccountResources>,
    endpoint: &IrohEndpoint,
    device: Arc<DeviceKeyBundle>,
    card: HubCard,
    now_ms: u64,
) -> Result<AuthorityPublishReport, AuthorityPublishError> {
    let store = app.shared_store();
    let account = card.unsigned.account_id;
    let began = tokio::time::Instant::now();
    let mut opportunity = resources.fetch.begin_wait().await?;
    let authority = app
        .current_manifest_authority(account)
        .map_err(|_| AuthorityPublishError::Pending)?;
    if app
        .cached_current_authority(account)
        .map_err(|_| AuthorityPublishError::Pending)?
        .is_none()
    {
        app.install_current_authority(&authority)
            .map_err(|_| AuthorityPublishError::AuthorityChanged)?;
    }
    let (db, key, current_card) = (Arc::clone(&store), Arc::clone(&device), card.clone());
    let (stores, targets, local, retained) = blocking(&resources, &opportunity, move || {
        union::synchronize(&db, &authority)?;
        let stores = db
            .mailbox()
            .current_control_image(account)?
            .ok_or(MailboxError::PendingAuthority)?
            .row()
            .own_authority
            .decode()?
            .routes
            .len();
        let targets = materialize::targets(&db, &key, &current_card, now_ms)?;
        for service in db.mailbox().owned_store_headers(account)?.stores {
            if !targets.iter().any(|target| target.service == service) {
                db.mailbox()
                    .retire_publisher_download(account, service, None)?;
            }
            let cleanup = [
                hub_core::mailbox::records::RecordKind::ACCOUNT_AUTHORITY,
                hub_core::mailbox::records::RecordKind::REQUEST_POLICY,
                hub_core::mailbox::records::RecordKind::RECOVERY,
            ]
            .into_iter()
            .map(|kind| {
                db.mailbox().release_publications(
                    account,
                    key.device_id(),
                    key.generation(),
                    service,
                    kind,
                )
            });
            for result in cleanup {
                match result {
                    Ok(_) => {}
                    Err(MailboxError::Canonical(_) | MailboxError::Unsupported(_)) => {
                        tracing::warn!("mailbox publication keeps unsupported cleanup evidence");
                    }
                    Err(error) => return Err(error.into()),
                }
            }
        }
        let local = Arc::new(materialize::fresh(&db, &key, &current_card)?);
        let mut retained = None;
        for target in &targets {
            if let Some(candidate) = &target.existing {
                let snapshot = super::frozen::read(&db, candidate)?;
                if reconcile::equal(&local, &snapshot) {
                    retained = Some(Arc::new(snapshot));
                    break;
                }
            }
        }
        Ok((stores, targets, local, retained))
    })
    .await?;
    resources
        .publication_stops
        .lock()
        .map_err(|_| FetchError::Poisoned)?
        .retain(|service, _| targets.iter().any(|target| target.service == *service));
    let mut report = AuthorityPublishReport {
        stores,
        published: 0,
        recovered: 0,
        pages: 0,
        #[cfg(test)]
        authority_pages: 0,
        control_progress: false,
        authority_changed: false,
        owner_sync_needed: false,
        union_pending: false,
        stopped: Vec::new(),
    };
    let missing_slots = targets.len() < stores;
    let (connections, routes, progressed, owner_sync) = routes::gather(
        &store,
        &catalog,
        &resources,
        endpoint,
        &device,
        targets,
        &mut opportunity,
        now_ms,
    )
    .await?;
    // A device restored empty from the words knows its siblings only by endpoint id. The account
    // authority record names one sibling's verifiable card; admitting its signed route here lets
    // the normal account sync reach the device that still holds the account documents. Whichever
    // device publishes first, the other reads that card before replacing the record. The sync
    // pass may already have run before this route existed, so wake it now.
    if adopt_sibling_routes(app, account, &device, &routes, now_ms) {
        app.wake_account_sync_from_sibling(account);
        app.request_full_route_reconcile(account);
    }
    report.stopped = resources
        .publication_stops
        .lock()
        .map_err(|_| FetchError::Poisoned)?
        .iter()
        .map(|(service, (_, reason))| (*service, *reason))
        .collect();
    report.control_progress = progressed;
    report.owner_sync_needed = owner_sync || missing_slots;
    if report.owner_sync_needed {
        app.wake_account_sync_for_unverified_copy(account);
    }
    let services = routes
        .iter()
        .map(|route| route.target.service)
        .collect::<Vec<_>>();
    for route in &routes {
        let Some(remote) = route
            .current
            .as_ref()
            .and_then(|current| current.snapshot.as_ref())
        else {
            continue;
        };
        let (db, own, incoming) = (Arc::clone(&store), Arc::clone(&local), Arc::clone(remote));
        match blocking(&resources, &opportunity, move || {
            union::merge_remote(&db, &own, &incoming)
        })
        .await
        {
            Ok(false) => continue,
            Ok(true) => {
                report.authority_changed = true;
                app.rebuild_current_account_authority(account)
                    .map_err(|_| AuthorityPublishError::AuthorityChanged)?;
            }
            Err(error) => {
                tracing::debug!(?error, "authority union remains pending");
                report.union_pending = true;
                app.wake_account_sync_for_unverified_copy(account);
            }
        }
        app.notify_account_state_changed(account);
        return Ok(report);
    }
    let snapshot = routes
        .iter()
        .filter_map(|route| route.current.as_ref())
        .filter(|current| current.head_verified)
        .filter_map(|current| {
            let snapshot = current.snapshot.as_ref()?;
            let hash = current.head.decode().ok()?.plaintext_hash;
            Some((hash, snapshot))
        })
        .filter(|(_, snapshot)| reconcile::equal(&local, snapshot))
        .min_by_key(|(hash, _)| *hash)
        .map_or_else(
            || retained.unwrap_or_else(|| Arc::clone(&local)),
            |(_, snapshot)| Arc::clone(snapshot),
        );
    let mut confirmed = Vec::new();
    let mut supporting = Vec::new();
    let remaining = routes.len();
    for (index, route) in routes.into_iter().enumerate() {
        let service = route.target.service;
        let support_ready = route.support_ready;
        let scope = route.target.ownership.source_id()?;
        let now =
            now_ms.saturating_add(u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX));
        let until = store_turn_deadline(opportunity.deadline(), remaining.saturating_sub(index))?;
        match timeout_at(
            until,
            reconcile::publish_route(
                &store,
                &resources,
                &mut opportunity,
                &device,
                route,
                Arc::clone(&snapshot),
                now,
            ),
        )
        .await
        .unwrap_or_else(|_| Err(FetchError::Deadline.into()))
        {
            Ok((Some(publication), pages)) => {
                report.published += 1;
                report.pages += pages;
                #[cfg(test)]
                {
                    report.authority_pages += pages;
                }
                confirmed.push(publication);
                if support_ready {
                    supporting.push((service, now));
                }
            }
            Ok((None, pages)) => {
                report.pages += pages;
                #[cfg(test)]
                {
                    report.authority_pages += pages;
                }
            }
            Err(error) => {
                if let Some(reason) = park::record(&resources, service, scope, &error)? {
                    report.stopped.push((service, reason));
                }
                tracing::debug!(?error, "authority publication remains pending");
            }
        }
    }
    if !confirmed.is_empty() {
        let db = Arc::clone(&store);
        let selected = blocking(&resources, &opportunity, move || {
            db.mailbox()
                .select_authority_publications(account, &confirmed.iter().collect::<Vec<_>>())?;
            Ok(())
        })
        .await;
        if let Err(error) = selected {
            tracing::debug!(?error, "authority selection remains pending");
            report.published = 0;
        }
    }
    let remaining = supporting.len();
    // Rank 35: the account's Space directory rides in each recovery record.
    let spaces = (remaining > 0)
        .then(|| crate::account_restore::spaces::own_directory(app))
        .flatten()
        .map(Arc::new);
    for (index, (service, now)) in supporting.into_iter().enumerate() {
        let until = store_turn_deadline(opportunity.deadline(), remaining.saturating_sub(index))?;
        if let Err(error) = timeout_at(
            until,
            support::publish(
                &store,
                &resources,
                &mut opportunity,
                &connections,
                endpoint,
                &device,
                &catalog,
                service,
                spaces.clone(),
                now,
                &mut report,
            ),
        )
        .await
        .unwrap_or_else(|_| Err(FetchError::Deadline.into()))
        {
            tracing::debug!(?error, "supporting account records remain pending");
        }
    }
    cleanup_downloads(&store, &resources, &opportunity, account, services).await;
    Ok(report)
}

async fn cleanup_downloads(
    store: &Arc<Store>,
    resources: &Arc<AccountResources>,
    opportunity: &FetchOpportunity,
    account: hub_core::ids::AccountId,
    services: Vec<hub_core::mailbox::ids::StoreId>,
) {
    let db = Arc::clone(store);
    if let Err(error) = blocking(resources, opportunity, move || {
        for service in services {
            db.mailbox().release_publisher_download(account, service)?;
        }
        Ok(())
    })
    .await
    {
        tracing::debug!(?error, "authority staging cleanup remains pending");
    }
}

/// Keeps one original account lease and bounded worker permit through cancellation.
pub(super) async fn blocking<T: Send + 'static>(
    resources: &Arc<AccountResources>,
    opportunity: &FetchOpportunity,
    work: impl FnOnce() -> Result<T, AuthorityPublishError> + Send + 'static,
) -> Result<T, AuthorityPublishError> {
    let permit = timeout_at(
        opportunity.deadline(),
        Arc::clone(&resources.setup).acquire_owned(),
    )
    .await
    .map_err(|_| FetchError::Deadline)?
    .map_err(|_| FetchError::Poisoned)?;
    let lease = opportunity.lease();
    timeout_at(
        opportunity.deadline(),
        tokio::task::spawn_blocking(move || {
            let (_permit, _lease) = (permit, lease);
            work()
        }),
    )
    .await
    .map_err(|_| FetchError::Deadline)?
    .map_err(|_| FetchError::Poisoned)?
}

#[cfg(test)]
mod tests;
