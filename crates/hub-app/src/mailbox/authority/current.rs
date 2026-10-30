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
    Store,
    mailbox::{MailboxError, restore::DurablePublication},
};
use std::sync::Arc;
use tokio::time::timeout_at;
mod candidate;
mod materialize;
mod policy;
mod reconcile;
mod recovery;
mod routes;
mod source;
mod types;
mod upload;
pub(crate) use materialize::pages::build as governance_pages;
pub use types::AuthorityPublishError;
pub(crate) use types::AuthorityPublishReport;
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

/// Publishes a current manifest snapshot, preserving exact prefix/page bytes on retries.
/// Call only from foreground/setup or the existing bounded publication worker.
pub(crate) async fn publish(
    store: Arc<Store>,
    catalog: Arc<MailboxCatalog>,
    resources: Arc<AccountResources>,
    endpoint: &IrohEndpoint,
    device: Arc<DeviceKeyBundle>,
    card: HubCard,
    now_ms: u64,
) -> Result<AuthorityPublishReport, AuthorityPublishError> {
    let account = card.unsigned.account_id;
    let began = tokio::time::Instant::now();
    let mut opportunity = resources.fetch.begin()?;
    let (db, key, current_card) = (Arc::clone(&store), Arc::clone(&device), card.clone());
    let (targets, local, retained) = blocking(&resources, &opportunity, move || {
        let targets = materialize::targets(&db, &key, &current_card, now_ms)?;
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
        Ok((targets, local, retained))
    })
    .await?;
    let mut report = AuthorityPublishReport {
        stores: targets.len(),
        published: 0,
        recovered: 0,
        pages: 0,
        #[cfg(test)]
        authority_pages: 0,
        control_progress: false,
        authority_changed: false,
    };
    let (connections, routes, progressed) = routes::gather(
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
    report.control_progress = progressed;
    for route in &routes {
        if let Some(remote) = route
            .current
            .as_ref()
            .and_then(|current| current.snapshot.as_ref())
            && !reconcile::contains(&local, remote)?
        {
            report.authority_changed = true;
        }
    }
    if report.authority_changed {
        return Ok(report);
    }
    let snapshot = routes
        .iter()
        .filter_map(|route| route.current.as_ref())
        .filter_map(|current| {
            current
                .snapshot
                .as_ref()
                .map(|snapshot| (current, snapshot))
        })
        .filter(|(_, snapshot)| reconcile::equal(&local, snapshot))
        .min_by_key(|(current, _)| current.head.decode().ok().map(|head| head.plaintext_hash))
        .map_or_else(
            || retained.unwrap_or_else(|| Arc::clone(&local)),
            |(_, snapshot)| Arc::clone(snapshot),
        );
    let mut confirmed = Vec::new();
    let mut supporting = Vec::new();
    let remaining = routes.len();
    for (index, route) in routes.into_iter().enumerate() {
        let service = route.target.service;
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
                supporting.push((service, now));
            }
            Ok((None, pages)) => {
                report.pages += pages;
                #[cfg(test)]
                {
                    report.authority_pages += pages;
                }
            }
            Err(error) => tracing::debug!(?error, "authority publication remains pending"),
        }
    }
    if confirmed.len() == report.stores {
        let db = Arc::clone(&store);
        blocking(&resources, &opportunity, move || {
            db.mailbox()
                .select_authority_publications(account, &confirmed.iter().collect::<Vec<_>>())?;
            Ok(())
        })
        .await?;
    }
    let remaining = supporting.len();
    for (index, (service, now)) in supporting.into_iter().enumerate() {
        let until = store_turn_deadline(opportunity.deadline(), remaining.saturating_sub(index))?;
        if let Err(error) = timeout_at(
            until,
            publish_support(
                &store,
                &resources,
                &mut opportunity,
                &connections,
                endpoint,
                &device,
                &catalog,
                service,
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
    Ok(report)
}

#[expect(
    clippy::too_many_arguments,
    reason = "Shares the original account opportunity and current transport with policy/recovery publication."
)]
async fn publish_support(
    store: &Arc<Store>,
    resources: &Arc<AccountResources>,
    opportunity: &mut FetchOpportunity,
    connections: &AccountMailboxConnections,
    endpoint: &IrohEndpoint,
    device: &Arc<DeviceKeyBundle>,
    catalog: &MailboxCatalog,
    service: hub_core::mailbox::ids::StoreId,
    now: u64,
    report: &mut AuthorityPublishReport,
) -> Result<(), AuthorityPublishError> {
    let connection = connections
        .connect_configured_slot(opportunity, endpoint, service, None, now, &mut OsEntropy)
        .await?;
    let (enabled, pages) = policy::turn(
        store,
        resources,
        opportunity,
        &connection,
        device,
        service,
        now,
    )
    .await?;
    report.pages += pages;
    if enabled {
        let pin = catalog.pin(service).ok_or(FetchError::Identity)?;
        let (complete, pages) = recovery::turn(
            store,
            resources,
            opportunity,
            &connection,
            device,
            service,
            pin.service_key(),
            now,
        )
        .await?;
        report.recovered += usize::from(complete);
        report.pages += pages;
    }
    Ok(())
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
