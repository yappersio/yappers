//! Open and reconcile at most two current owner sources under the original account deadline.
use super::*;
use hub_store::mailbox::control::OwnerReconciliation;
#[expect(
    clippy::too_many_arguments,
    reason = "Keeps one admitted account opportunity and its authenticated transports through source reconciliation."
)]
pub(super) async fn gather(
    store: &Arc<Store>,
    catalog: &Arc<MailboxCatalog>,
    resources: &Arc<AccountResources>,
    endpoint: &IrohEndpoint,
    device: &Arc<DeviceKeyBundle>,
    targets: Vec<materialize::Target>,
    opportunity: &mut FetchOpportunity,
    now_ms: u64,
) -> Result<(AccountMailboxConnections, Vec<reconcile::Route>, bool, bool), AuthorityPublishError> {
    let account = opportunity.account();
    let began = tokio::time::Instant::now();
    let connections = AccountMailboxConnections::with_account_resources(
        account,
        Arc::clone(store),
        Arc::clone(device),
        Arc::clone(catalog),
        resources,
        false,
    );
    let stores = targets.len();
    let mut control_progress = false;
    let mut routes = Vec::new();
    let mut owner_sync = false;
    let gather_end = store_turn_deadline(opportunity.deadline(), 2)?;
    for (index, target) in targets.into_iter().enumerate() {
        let service = target.service;
        let scope = target.ownership.source_id()?;
        if park::blocked(resources, service, scope)?.is_some() {
            continue;
        }
        let until = store_turn_deadline(gather_end, stores.saturating_sub(index))?;
        let now =
            now_ms.saturating_add(u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX));
        let result = timeout_at(until, async {
            let pin = catalog.pin(target.service).ok_or(FetchError::Identity)?;
            let (db, key, service) = (Arc::clone(store), Arc::clone(device), target.service);
            let grants = blocking(resources, opportunity, move || {
                let slot =
                    db.mailbox()
                        .prepare_slot(account, &key, service, pin.service_key(), None)?;
                Ok(Arc::new(slot.own_grant_snapshot(&db, &key)?))
            })
            .await?;
            let mut connection = connections
                .connect_configured_slot(
                    until,
                    opportunity,
                    endpoint,
                    target.service,
                    None,
                    now,
                    &mut OsEntropy,
                )
                .await?;
            let (reconciled, progressed) = connection
                .reconcile_foreground(opportunity, grants, resources, &mut OsEntropy)
                .await?;
            control_progress |= progressed;
            let control_differs = reconciled == OwnerReconciliation::RefreshControl;
            let grants_differ = reconciled == OwnerReconciliation::GrantsDiffer;
            owner_sync |= control_differs || grants_differ;
            if control_differs {
                tracing::debug!(
                    progressed,
                    "the store's roster differs from this device's or its grants could not be \
                     replayed; its records wait"
                );
            } else if grants_differ {
                tracing::debug!(
                    "the store holds a sibling's grant this device does not know; its request \
                     policy and recovery record wait"
                );
            }
            let mut route =
                reconcile::resolve(store, resources, opportunity, connection, target, now).await?;
            // The authority record carries the device list and no grant, so a sibling's unknown
            // grant does not hold it back; its own checks (union before write, compare-and-swap)
            // still do. The recovery record copies the whole grant ledger and would lose that
            // grant. The request policy says nothing of a newer one it replaces, and new
            // discovery keys show only as an unknown read grant. Both wait for the sibling.
            route.write_ready = !control_differs;
            route.support_ready = !control_differs && !grants_differ;
            Ok(route)
        })
        .await;
        match result {
            Ok(Ok(route)) => routes.push(route),
            Ok(Err(AuthorityPublishError::Unreadable)) => owner_sync = true,
            Ok(Err(error)) => {
                park::record(resources, service, scope, &error)?;
                tracing::debug!(?error, "authority source remains pending");
            }
            Err(_) => tracing::debug!("authority source did not answer in time"),
        }
    }
    Ok((connections, routes, control_progress, owner_sync))
}
